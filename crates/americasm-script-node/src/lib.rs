//! Server resources written in JavaScript or TypeScript, run by a real Node.js (`runtime = "node"`).
//!
//! One Node process hosts every such resource. It is started on the first load and talks to
//! the server over stdin and stdout, one JSON message per line (see `js/bootstrap.js`):
//!
//! - the server sends loads, events, export calls, commands, ticks and a mirror of the state
//!   scripts read (players, identifiers, convars, state bags);
//! - Node sends back writes (events out, state bags, convars, commands, kicks) and logs, which
//!   the server applies through [`ScriptHostApi`], plus blocking requests for exports of
//!   resources in other languages.
//!
//! Scripts get npm packages through `require`, Node's own modules and async code. TypeScript
//! files (`.ts`) are compiled by Node's built-in type stripping, so Node 22.13 or newer is
//! needed. A handler that does not return within the call timeout stops the Node process; its
//! resources must then be started again.

#![forbid(unsafe_code)]

mod process;
mod wire;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use americasm_resources::ResourceBundle;
use americasm_proto::{EventTarget, PlayerId};
use americasm_scripting::{
    ResourceMetrics, ScriptError, ScriptEvent, ScriptHostApi, ScriptRuntime, ScriptValue,
};

use process::{NodeProcess, Recv};
use wire::{In, Out};

/// Calls an export of a resource in another runtime: `(caller, resource, export, args)`.
pub type ExportBridge<'a> =
    dyn FnMut(&str, &str, &str, Vec<ScriptValue>) -> Result<ScriptValue, ScriptError> + 'a;

/// Where Node is and how long the server waits for it.
#[derive(Clone, Debug)]
pub struct NodeConfig {
    /// The Node executable; `AMERICASM_NODE` or `node` from `PATH` by default.
    pub node: PathBuf,
    /// Longest wait for an event, export call, command or tick.
    pub call_timeout: Duration,
    /// Longest wait for a resource's scripts to run at start.
    pub load_timeout: Duration,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            node: std::env::var_os("AMERICASM_NODE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("node")),
            call_timeout: Duration::from_secs(5),
            load_timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Default)]
struct Loaded {
    handlers: BTreeSet<String>,
    ticking: bool,
    metrics: ResourceMetrics,
}

/// The `runtime = "node"` script runtime (server side).
pub struct NodeScriptRuntime {
    config: NodeConfig,
    proc: Option<NodeProcess>,
    loaded: BTreeMap<String, Loaded>,
    commands: BTreeMap<String, String>,
    federated: std::sync::Mutex<BTreeMap<PlayerId, Vec<String>>>,
    next_id: i64,
    last_state: Option<String>,
}

/// A chat or console command for [`NodeScriptRuntime::dispatch_command_with_bridge`].
pub struct NodeCommand<'a> {
    pub source: PlayerId,
    pub is_admin: bool,
    pub command: &'a str,
    pub args: &'a [String],
    pub raw: &'a str,
}

/// What a finished call answered.
struct Done(In);

impl NodeScriptRuntime {
    pub fn new(config: NodeConfig) -> Self {
        Self {
            config,
            proc: None,
            loaded: BTreeMap::new(),
            commands: BTreeMap::new(),
            federated: std::sync::Mutex::new(BTreeMap::new()),
            next_id: 1,
            last_state: None,
        }
    }

    /// The running Node's version (`v22.13.0`), once a resource has started it.
    pub fn node_version(&self) -> Option<&str> {
        self.proc.as_ref().map(|p| p.version.as_str())
    }

    pub fn is_loaded(&self, resource: &str) -> bool {
        self.loaded.contains_key(resource)
    }

    /// Whether any Node resource handles `name`, so callers can skip work nobody listens to.
    pub fn has_event_handler(&self, name: &str) -> bool {
        self.loaded.values().any(|r| r.handlers.contains(name))
    }

    /// Whether a Node resource registered `/command`.
    pub fn has_command(&self, command: &str) -> bool {
        self.commands
            .contains_key(&command.trim().to_ascii_lowercase())
    }

    /// Verified extra identifiers (`discord:`, `steam:`, ...) listed after the primary one.
    pub fn sync_player_federated_identities(&self, ids: BTreeMap<PlayerId, Vec<String>>) {
        *self
            .federated
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = ids;
    }

    fn fail(&mut self, resource: &str, message: impl Into<String>) -> ScriptError {
        ScriptError::Runtime {
            resource: resource.to_owned(),
            message: message.into(),
        }
    }

    /// Stops Node after it hung or died; every Node resource is gone with it.
    fn lose_process(&mut self, host: &dyn ScriptHostApi, why: &str) {
        if let Some(mut p) = self.proc.take() {
            p.kill();
        }
        for name in std::mem::take(&mut self.loaded).into_keys() {
            host.log(&name, &format!("Node.js stopped ({why}); start the resource again"));
        }
        self.commands.clear();
        self.last_state = None;
    }

    fn ensure_process(&mut self, resource: &str) -> Result<(), ScriptError> {
        if self.proc.is_none() {
            let proc = NodeProcess::spawn(&self.config.node, Duration::from_secs(15))
                .map_err(|e| self.fail(resource, e))?;
            tracing::info!(node = %proc.version, "Node.js started for server resources");
            self.proc = Some(proc);
        }
        Ok(())
    }

    fn send(&mut self, resource: &str, line: &str, host: &dyn ScriptHostApi) -> Result<(), ScriptError> {
        let Some(proc) = self.proc.as_mut() else {
            return Err(ScriptError::ResourceNotLoaded(resource.to_owned()));
        };
        if let Err(e) = proc.send(line) {
            self.lose_process(host, &e);
            return Err(self.fail(resource, e));
        }
        Ok(())
    }

    /// Sends a call and waits for its answer, applying what Node sends meanwhile.
    fn call(
        &mut self,
        resource: &str,
        out: Out,
        id: i64,
        timeout: Duration,
        host: &dyn ScriptHostApi,
        bridge: &mut Option<&mut ExportBridge<'_>>,
    ) -> Result<Done, ScriptError> {
        self.send(resource, &out.line(), host)?;
        let deadline = Instant::now() + timeout;
        loop {
            let got = match self.proc.as_mut() {
                Some(p) => p.recv_until(deadline),
                None => Recv::Closed,
            };
            match got {
                Recv::Line(text) => {
                    if let Some(done) = self.on_line(&text, Some(id), host, bridge)? {
                        return Ok(done);
                    }
                }
                Recv::Timeout => {
                    let why = format!(
                        "'{resource}' did not answer within {} ms",
                        timeout.as_millis()
                    );
                    self.lose_process(host, &why);
                    return Err(ScriptError::WatchdogTimeout {
                        resource: resource.to_owned(),
                        elapsed_us: u64::try_from(timeout.as_micros()).unwrap_or(u64::MAX),
                        budget_us: u64::try_from(timeout.as_micros()).unwrap_or(u64::MAX),
                    });
                }
                Recv::Closed => {
                    self.lose_process(host, "the process exited");
                    return Err(self.fail(resource, "Node.js exited"));
                }
            }
        }
    }

    /// Applies everything Node already sent, without waiting.
    fn drain(
        &mut self,
        host: &dyn ScriptHostApi,
        bridge: &mut Option<&mut ExportBridge<'_>>,
    ) -> Result<(), ScriptError> {
        loop {
            let got = match self.proc.as_mut() {
                Some(p) => p.try_recv(),
                None => return Ok(()),
            };
            match got {
                None => return Ok(()),
                Some(Recv::Line(text)) => {
                    self.on_line(&text, None, host, bridge)?;
                }
                Some(Recv::Closed) | Some(Recv::Timeout) => {
                    self.lose_process(host, "the process exited");
                    return Ok(());
                }
            }
        }
    }

    fn on_line(
        &mut self,
        text: &str,
        waiting: Option<i64>,
        host: &dyn ScriptHostApi,
        bridge: &mut Option<&mut ExportBridge<'_>>,
    ) -> Result<Option<Done>, ScriptError> {
        let mut msg = match In::parse(text) {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(target: "node", "bad message from Node.js: {e}");
                return Ok(None);
            }
        };
        match msg.kind() {
            "done" => {
                if waiting.is_some() && msg.int("id") == waiting {
                    return Ok(Some(Done(msg)));
                }
                tracing::warn!(target: "node", "unexpected answer from Node.js: {text}");
            }
            "log" => {
                let res = msg.str("res").unwrap_or("node").to_owned();
                let level = msg.str("level").unwrap_or("info");
                let body = msg.str("msg").unwrap_or("");
                if level == "info" {
                    host.log(&res, body);
                } else {
                    host.log(&res, &format!("[{level}] {body}"));
                }
            }
            "op" => self.apply_op(&mut msg, host),
            "req" => self.serve_request(&mut msg, host, bridge)?,
            "oversize" => {
                tracing::warn!(target: "node", "a message to Node.js was too large and was dropped");
            }
            _ => {}
        }
        Ok(None)
    }

    fn apply_op(&mut self, msg: &mut In, host: &dyn ScriptHostApi) {
        let res = msg.str("res").unwrap_or("").to_owned();
        if !self.loaded.contains_key(&res) {
            return;
        }
        let result = match msg.str("op").unwrap_or("") {
            "handler" => {
                if let (Some(name), Some(r)) = (msg.str("name"), self.loaded.get_mut(&res)) {
                    r.handlers.insert(name.to_owned());
                }
                Ok(())
            }
            "ticking" => {
                let on = msg.flag("on");
                if let Some(r) = self.loaded.get_mut(&res) {
                    r.ticking = on;
                }
                Ok(())
            }
            "emit" => {
                let name = msg.str("name").unwrap_or("").to_owned();
                let args = msg.take_args("args");
                host.trigger_local_event(&res, &name, args)
            }
            "emitNet" => {
                let name = msg.str("name").unwrap_or("").to_owned();
                let target = match msg.int("target") {
                    Some(n) if n >= 0 => u16::try_from(n)
                        .map(|p| EventTarget::Player(PlayerId(p)))
                        .unwrap_or(EventTarget::Broadcast),
                    _ => EventTarget::Broadcast,
                };
                let args = msg.take_args("args");
                host.trigger_client_event(&res, &name, target, args)
            }
            "command" => {
                let name = msg.str("name").unwrap_or("").to_owned();
                let restricted = msg.flag("restricted");
                self.commands.insert(name.clone(), res.clone());
                host.register_command(&res, &name, restricted)
            }
            "bag" => {
                let target = msg.str("target").and_then(wire::parse_bag_name);
                let key = msg.str("key").unwrap_or("").to_owned();
                let replicated = msg.flag("replicated");
                match (target, msg.take("value").to_bag_value()) {
                    (Some(t), Ok(v)) => host.set_state_bag(&res, t, &key, v, replicated),
                    (None, _) => Err(ScriptError::InvalidPayload("unknown state bag".to_owned())),
                    (_, Err(e)) => Err(e),
                }
            }
            "convar" => {
                let name = msg.str("name").unwrap_or("").to_owned();
                let value = msg.str("value").unwrap_or("").to_owned();
                host.set_convar(&res, &name, &value, msg.flag("replicated"))
            }
            "drop" => {
                let reason = msg.str("reason").unwrap_or("").to_owned();
                match msg.int("target").and_then(|n| u16::try_from(n).ok()) {
                    Some(p) => host.drop_player(&res, PlayerId(p), &reason).map(|_| ()),
                    None => Ok(()),
                }
            }
            _ => Ok(()),
        };
        if let Err(e) = result {
            host.log(&res, &format!("[error] {e}"));
        }
    }

    fn serve_request(
        &mut self,
        msg: &mut In,
        host: &dyn ScriptHostApi,
        bridge: &mut Option<&mut ExportBridge<'_>>,
    ) -> Result<(), ScriptError> {
        let re = msg.int("re").unwrap_or(0);
        let caller = msg.str("res").unwrap_or("").to_owned();
        let reply = match msg.str("op") {
            Some("export") => {
                let target = msg.str("target").unwrap_or("").to_owned();
                let name = msg.str("name").unwrap_or("").to_owned();
                let args = msg.take_args("args");
                match bridge.as_mut() {
                    Some(call) => call(&caller, &target, &name, args),
                    None => Err(ScriptError::ExportNotFound {
                        resource: target,
                        export: name,
                    }),
                }
            }
            _ => Err(ScriptError::InvalidPayload("unknown request".to_owned())),
        };
        let out = Out::new("reply").num("re", re);
        let line = match reply {
            Ok(value) => match out.flag("ok", true).value("value", &value) {
                Ok(o) => o.line(),
                Err(e) => Out::new("reply")
                    .num("re", re)
                    .flag("ok", false)
                    .str("err", &e.to_string())
                    .line(),
            },
            Err(e) => out.flag("ok", false).str("err", &e.to_string()).line(),
        };
        self.send(&caller, &line, host)
    }

    /// Sends what scripts read (players, convars, state bags) when it changed.
    fn push_state(&mut self, host: &dyn ScriptHostApi) -> Result<(), ScriptError> {
        if self.proc.is_none() || self.loaded.is_empty() {
            return Ok(());
        }
        let mut players: Vec<(PlayerId, String)> = host.player_identifiers_snapshot();
        players.sort_by_key(|(p, _)| p.0);
        let federated = self
            .federated
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut players_json = String::from("[");
        for (i, (pid, primary)) in players.iter().enumerate() {
            if i > 0 {
                players_json.push(',');
            }
            players_json.push_str(&format!("{{\"id\":{},\"identifiers\":[", pid.0));
            let mut ids: Vec<&str> = Vec::new();
            if !primary.is_empty() {
                ids.push(primary);
            }
            for extra in federated.get(pid).into_iter().flatten() {
                if !extra.is_empty() && !ids.contains(&extra.as_str()) {
                    ids.push(extra);
                }
            }
            for (j, id) in ids.iter().enumerate() {
                if j > 0 {
                    players_json.push(',');
                }
                wire::push_str(&mut players_json, id);
            }
            players_json.push_str("]}");
        }
        players_json.push(']');

        let mut convars_json = String::from("[");
        for (i, (name, value, _)) in host.convars_snapshot().iter().enumerate() {
            if i > 0 {
                convars_json.push(',');
            }
            convars_json.push('[');
            wire::push_str(&mut convars_json, name);
            convars_json.push(',');
            wire::push_str(&mut convars_json, value);
            convars_json.push(']');
        }
        convars_json.push(']');

        let mut bags_json = String::from("[");
        let mut first = true;
        for (target, key, value, _) in host.synced_state_bags_snapshot().unwrap_or_default() {
            let Ok(v) = ScriptValue::from_bag_value(value).to_json() else {
                continue;
            };
            if !first {
                bags_json.push(',');
            }
            first = false;
            bags_json.push('[');
            wire::push_str(&mut bags_json, &wire::bag_name(target));
            bags_json.push(',');
            wire::push_str(&mut bags_json, &key);
            bags_json.push(',');
            bags_json.push_str(&v);
            bags_json.push(']');
        }
        bags_json.push(']');

        let line = Out::new("state")
            .raw("players", &players_json)
            .raw("convars", &convars_json)
            .raw("bags", &bags_json)
            .line();
        if self.last_state.as_deref() == Some(line.as_str()) {
            return Ok(());
        }
        self.send("node", &line, host)?;
        self.last_state = Some(line);
        Ok(())
    }

    fn take_id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn load_resource_with_bridge(
        &mut self,
        res: &ResourceBundle,
        host: &dyn ScriptHostApi,
        mut bridge: Option<&mut ExportBridge<'_>>,
    ) -> Result<(), ScriptError> {
        let name = res.name().to_owned();
        if let Some(esm) = res
            .manifest
            .scripts
            .shared
            .iter()
            .chain(res.manifest.scripts.server.iter())
            .find(|f| f.to_ascii_lowercase().ends_with(".mjs"))
        {
            return Err(self.fail(
                &name,
                format!(
                    "'{esm}' is an ES module: resource scripts run as CommonJS so each resource gets its own globals; rename it to .js and use require(), or bundle it"
                ),
            ));
        }
        let files: Vec<&str> = res
            .manifest
            .scripts
            .shared
            .iter()
            .chain(res.manifest.scripts.server.iter())
            .map(String::as_str)
            .filter(|f| is_node_script(f))
            .collect();
        for f in &files {
            // Read through the bundle so only declared, hashed files run.
            res.read_verified_file(f)?;
        }
        self.ensure_process(&name)?;
        // Register first so writes made while the scripts run are applied.
        self.loaded.insert(name.clone(), Loaded::default());
        self.last_state = None;
        if let Err(e) = self.push_state(host) {
            self.loaded.remove(&name);
            return Err(e);
        }
        let dir = res
            .root_dir
            .canonicalize()
            .unwrap_or_else(|_| res.root_dir.clone());
        let id = self.take_id();
        let out = Out::new("load")
            .num("id", id)
            .str("res", &name)
            .str("dir", &strip_verbatim(&dir.to_string_lossy()))
            .strs("files", files.iter().copied());
        let timeout = self.config.load_timeout;
        let done = match self.call(&name, out, id, timeout, host, &mut bridge) {
            Ok(d) => d,
            Err(e) => {
                self.forget(&name);
                return Err(e);
            }
        };
        if !done.0.flag("ok") {
            let why = done.0.str("err").unwrap_or("failed to start").to_owned();
            self.forget(&name);
            return Err(self.fail(&name, why));
        }
        Ok(())
    }

    fn forget(&mut self, name: &str) {
        self.loaded.remove(name);
        self.commands.retain(|_, owner| owner != name);
    }

    fn event_line(&mut self, ev: &ScriptEvent, from: Option<&str>) -> Result<(Out, i64), ScriptError> {
        let id = self.take_id();
        // Like Lua: an event with a sender came from a client and only reaches net handlers.
        let net = ev.source.is_some();
        let src = match ev.source {
            Some(p) => Some(i64::from(p.0)),
            None if matches!(ev.name.as_str(), "playerJoining" | "playerDropped") => {
                match ev.args.first() {
                    Some(ScriptValue::Int(n)) => Some(*n),
                    _ => None,
                }
            }
            None => None,
        };
        let mut out = Out::new("event")
            .num("id", id)
            .str("name", &ev.name)
            .flag("net", net);
        out = match src {
            Some(s) => out.num("src", s),
            None => out.str("src", ""),
        };
        out = match from {
            Some(f) => out.str("from", f),
            None => out.null("from"),
        };
        let out = out.value("args", &ScriptValue::Array(ev.args.clone()))?;
        Ok((out, id))
    }

    pub fn dispatch_event_with_bridge(
        &mut self,
        ev: &ScriptEvent,
        host: &dyn ScriptHostApi,
        mut bridge: Option<&mut ExportBridge<'_>>,
    ) -> Result<bool, ScriptError> {
        if self.proc.is_none() {
            return Ok(false);
        }
        self.drain(host, &mut bridge)?;
        if !self.has_event_handler(&ev.name) {
            return Ok(false);
        }
        self.push_state(host)?;
        let (out, id) = self.event_line(ev, None)?;
        let timeout = self.config.call_timeout;
        let done = self.call("node", out, id, timeout, host, &mut bridge)?;
        Ok(done.0.flag("cancel"))
    }

    pub fn call_export_with_bridge(
        &mut self,
        caller: Option<&str>,
        resource: &str,
        export: &str,
        args: Vec<ScriptValue>,
        host: &dyn ScriptHostApi,
        mut bridge: Option<&mut ExportBridge<'_>>,
    ) -> Result<ScriptValue, ScriptError> {
        if !self.loaded.contains_key(resource) {
            return Err(ScriptError::ResourceNotLoaded(resource.to_owned()));
        }
        self.push_state(host)?;
        let id = self.take_id();
        let mut out = Out::new("call")
            .num("id", id)
            .str("res", resource)
            .str("name", export);
        out = match caller {
            Some(c) => out.str("from", c),
            None => out.null("from"),
        };
        let out = out.value("args", &ScriptValue::Array(args))?;
        let timeout = self.config.call_timeout;
        let mut done = self.call(resource, out, id, timeout, host, &mut bridge)?;
        if done.0.flag("ok") {
            return Ok(done.0.take("value"));
        }
        if done.0.flag("missing") {
            return Err(ScriptError::ExportNotFound {
                resource: resource.to_owned(),
                export: export.to_owned(),
            });
        }
        let why = done.0.str("err").unwrap_or("export failed").to_owned();
        Err(self.fail(resource, why))
    }

    /// Runs `/command` if a Node resource registered it. `Ok(false)` when none did.
    pub fn dispatch_command_with_bridge(
        &mut self,
        cmd: NodeCommand<'_>,
        host: &dyn ScriptHostApi,
        mut bridge: Option<&mut ExportBridge<'_>>,
    ) -> Result<bool, ScriptError> {
        let NodeCommand {
            source,
            is_admin,
            command,
            args,
            raw,
        } = cmd;
        let key = command.trim().to_ascii_lowercase();
        let Some(owner) = self.commands.get(&key).cloned() else {
            return Ok(false);
        };
        let allowed = source == PlayerId::SERVER
            || is_admin
            || host.is_player_ace_allowed(source, &format!("command.{key}"));
        self.push_state(host)?;
        let id = self.take_id();
        let out = Out::new("cmd")
            .num("id", id)
            .str("name", &key)
            .num("src", i64::from(source.0))
            .flag("allowed", allowed)
            .strs("args", args.iter().map(String::as_str))
            .str("raw", raw);
        let timeout = self.config.call_timeout;
        let done = self.call(&owner, out, id, timeout, host, &mut bridge)?;
        if let Some(res) = done.0.str("denied") {
            return Err(ScriptError::PermissionDenied(format!(
                "command '/{key}' in resource '{res}' requires administrator or ACE 'command.{key}' privilege"
            )));
        }
        Ok(done.0.flag("handled"))
    }

    pub fn tick_with_bridge(
        &mut self,
        dt_ms: u32,
        host: &dyn ScriptHostApi,
        mut bridge: Option<&mut ExportBridge<'_>>,
    ) -> Result<(), ScriptError> {
        let _ = dt_ms;
        if self.proc.is_none() {
            return Ok(());
        }
        let start = Instant::now();
        self.drain(host, &mut bridge)?;
        self.push_state(host)?;
        if self.loaded.values().any(|r| r.ticking) {
            self.send("node", &Out::new("tick").line(), host)?;
        }
        let us = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
        for r in self.loaded.values_mut() {
            r.metrics.last_tick_us = us;
            r.metrics.tick_ema_us = r.metrics.tick_ema_us * 0.9 + us as f64 * 0.1;
        }
        Ok(())
    }
}

/// Files Node runs: JavaScript and TypeScript (`.d.ts` declarations are skipped).
pub fn is_node_script(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    if l.ends_with(".d.ts") {
        return false;
    }
    [".js", ".cjs", ".ts", ".cts"].iter().any(|ext| l.ends_with(ext))
}

/// `\\?\C:\x` from `canonicalize` on Windows confuses some npm packages; Node wants `C:\x`.
fn strip_verbatim(path: &str) -> String {
    path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
}

impl ScriptRuntime for NodeScriptRuntime {
    fn language(&self) -> &'static str {
        "node"
    }

    fn load_resource(&mut self, res: &ResourceBundle, host: &dyn ScriptHostApi) -> Result<(), ScriptError> {
        self.load_resource_with_bridge(res, host, None)
    }

    fn unload_resource(&mut self, name: &str) -> Result<(), ScriptError> {
        if !self.loaded.contains_key(name) {
            return Ok(());
        }
        let id = self.take_id();
        let line = Out::new("unload").num("id", id).str("res", name).line();
        // Unloading has no host to apply late writes to; answers are read and dropped.
        if let Some(p) = self.proc.as_mut()
            && p.send(&line).is_ok()
        {
            let deadline = Instant::now() + self.config.call_timeout;
            while let Recv::Line(text) = p.recv_until(deadline) {
                if let Ok(msg) = In::parse(&text)
                    && msg.kind() == "done"
                    && msg.int("id") == Some(id)
                {
                    break;
                }
            }
        }
        self.forget(name);
        if self.loaded.is_empty()
            && let Some(mut p) = self.proc.take()
        {
            p.kill();
            self.last_state = None;
        }
        Ok(())
    }

    fn dispatch_event(&mut self, ev: &ScriptEvent, host: &dyn ScriptHostApi) -> Result<(), ScriptError> {
        self.dispatch_event_with_bridge(ev, host, None).map(|_| ())
    }

    fn dispatch_event_cancellable(
        &mut self,
        ev: &ScriptEvent,
        host: &dyn ScriptHostApi,
    ) -> Result<bool, ScriptError> {
        self.dispatch_event_with_bridge(ev, host, None)
    }

    fn call_export(
        &mut self,
        resource: &str,
        export: &str,
        args: Vec<ScriptValue>,
        host: &dyn ScriptHostApi,
    ) -> Result<ScriptValue, ScriptError> {
        self.call_export_with_bridge(None, resource, export, args, host, None)
    }

    fn tick(&mut self, dt_ms: u32, host: &dyn ScriptHostApi) -> Result<(), ScriptError> {
        self.tick_with_bridge(dt_ms, host, None)
    }

    fn metrics(&self, resource: &str) -> Option<ResourceMetrics> {
        self.loaded.get(resource).map(|r| r.metrics.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_runs_javascript_and_typescript_but_not_declarations() {
        assert!(is_node_script("server/main.js"));
        assert!(is_node_script("server/Main.TS"));
        assert!(is_node_script("server/a.cjs"));
        assert!(!is_node_script("types/index.d.ts"));
        assert!(!is_node_script("server/main.lua"));
        assert!(!is_node_script("server/module.mjs"));
    }

    #[test]
    fn windows_verbatim_prefix_is_dropped() {
        assert_eq!(strip_verbatim(r"\\?\D:\res\x"), r"D:\res\x");
        assert_eq!(strip_verbatim("/srv/res/x"), "/srv/res/x");
    }
}

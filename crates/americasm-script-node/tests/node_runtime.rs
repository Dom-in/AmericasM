//! Runs real resources in Node.js. Skipped (with a note) when Node is not installed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use americasm_proto::{BagTarget, BagValue, EventTarget, PlayerId};
use americasm_resources::ResourceBundle;
use americasm_script_node::{NodeCommand, NodeConfig, NodeScriptRuntime};
use americasm_scripting::{
    InMemoryHostApi, OutboundEvent, ScriptError, ScriptEvent, ScriptHostApi, ScriptRuntime,
    ScriptValue,
};

fn node_available() -> bool {
    let node = NodeConfig::default().node;
    let ok = std::process::Command::new(&node)
        .arg("-e")
        .arg("process.exit(typeof require('node:module').stripTypeScriptTypes === 'function' ? 0 : 1)")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        eprintln!("skipped: Node.js 22.13 or newer not found ({})", node.display());
    }
    ok
}

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "am_node_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_resource(root: &Path, name: &str, files: &[(&str, &str)], server: &[&str]) -> ResourceBundle {
    let dir = root.join(name);
    for (path, text) in files {
        let full = dir.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }
    let list: Vec<String> = server.iter().map(|s| format!("\"{s}\"")).collect();
    let extra: Vec<String> = files
        .iter()
        .filter(|(p, _)| !server.contains(p))
        .map(|(p, _)| format!("\"{p}\""))
        .collect();
    fs::write(
        dir.join("resource.toml"),
        format!(
            "[resource]\nname = \"{name}\"\nversion = \"1.0.0\"\nruntime = \"node\"\n[scripts]\nserver = [{}]\n[files]\nserver = [{}]\n",
            list.join(", "),
            extra.join(", ")
        ),
    )
    .unwrap();
    ResourceBundle::load_from_dir(&dir).unwrap()
}

fn runtime() -> NodeScriptRuntime {
    NodeScriptRuntime::new(NodeConfig {
        call_timeout: Duration::from_secs(3),
        ..NodeConfig::default()
    })
}

fn local_events(host: &InMemoryHostApi) -> Vec<(String, Vec<ScriptValue>)> {
    host.drain_outbound_events()
        .into_iter()
        .filter_map(|e| match e {
            OutboundEvent::Local { name, args, .. } => Some((name, args)),
            _ => None,
        })
        .collect()
}

/// Ticks until Node's async work lands (timers, promises).
fn settle(rt: &mut NodeScriptRuntime, host: &InMemoryHostApi, mut until: impl FnMut(&InMemoryHostApi) -> bool) {
    for _ in 0..100 {
        rt.tick(50, host).unwrap();
        if until(host) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("Node did not finish in time");
}

#[test]
fn javascript_resource_handles_events_exports_state_and_commands() {
    if !node_available() {
        return;
    }
    let root = temp_root("js");
    let bundle = write_resource(
        &root,
        "jsres",
        &[
            (
                "server/main.js",
                r#"
const helper = require('./lib/helper.js');
const os = require('node:os');
onNet('jsres:hello', (who) => {
    emit('jsres:seen', source, who, helper.shout(who));
});
on('jsres:local', () => { emit('jsres:local:seen', source); });
AddEventHandler('jsres:cancel', () => { CancelEvent(); });
exports('add', (a, b) => a + b);
exports('viaLua', (x) => exports.luares.double(x));
RegisterCommand('ping', (src, args) => { emit('jsres:pong', src, args); }, false);
RegisterCommand('secret', () => {}, true);
GlobalState.jsReady = { ok: true, cores: os.cpus().length > 0 };
Player(3).state.set('job', 'cop', true);
emit('jsres:convar', GetConvar('am_test', 'missing'), GetConvarInt('am_count', 0));
emit('jsres:players', GetPlayers(), GetPlayerIdentifiers(3));
setTimeout(() => emit('jsres:later', GetCurrentResourceName()), 10);
(async () => { await Wait(5); emit('jsres:async'); })();
"#,
            ),
            (
                "server/lib/helper.js",
                "module.exports = { shout: (s) => String(s).toUpperCase() };\n",
            ),
        ],
        &["server/main.js"],
    );
    let host = InMemoryHostApi::new();
    host.set_convar_value("am_test", "on", false).unwrap();
    host.set_convar_value("am_count", "7", false).unwrap();
    host.set_player_identifiers(BTreeMap::from([(PlayerId(3), "cta:abc".to_owned())]));
    let mut rt = runtime();
    rt.load_resource(&bundle, &host).unwrap();
    assert!(rt.node_version().unwrap().starts_with('v'));

    let events = local_events(&host);
    assert!(events.contains(&(
        "jsres:convar".to_owned(),
        vec![ScriptValue::Str("on".into()), ScriptValue::Int(7)]
    )));
    assert!(events.contains(&(
        "jsres:players".to_owned(),
        vec![
            ScriptValue::Array(vec![ScriptValue::Str("3".into())]),
            ScriptValue::Array(vec![ScriptValue::Str("cta:abc".into())]),
        ]
    )));
    assert_eq!(
        host.get_state_bag(BagTarget::Player(PlayerId(3)), "job"),
        Some(BagValue::Str("cop".into()))
    );
    assert!(host.get_state_bag(BagTarget::Global, "jsReady").is_some());

    // A client-sent event reaches onNet handlers, with `source` set; plain `on` handlers do
    // not hear it.
    rt.dispatch_event(
        &ScriptEvent {
            name: "jsres:hello".into(),
            source: Some(PlayerId(3)),
            args: vec![ScriptValue::Str("bob".into())],
        },
        &host,
    )
    .unwrap();
    rt.dispatch_event(
        &ScriptEvent {
            name: "jsres:local".into(),
            source: Some(PlayerId(3)),
            args: vec![],
        },
        &host,
    )
    .unwrap();
    let events = local_events(&host);
    assert!(events.contains(&(
        "jsres:seen".to_owned(),
        vec![
            ScriptValue::Int(3),
            ScriptValue::Str("bob".into()),
            ScriptValue::Str("BOB".into())
        ]
    )));
    assert!(!events.iter().any(|(n, _)| n == "jsres:local:seen"));
    assert!(
        rt.dispatch_event_cancellable(
            &ScriptEvent {
                name: "jsres:cancel".into(),
                source: None,
                args: vec![],
            },
            &host,
        )
        .unwrap()
    );

    // Exports, including one that calls into a resource in another language.
    assert_eq!(
        rt.call_export("jsres", "add", vec![ScriptValue::Int(2), ScriptValue::Int(3)], &host)
            .unwrap(),
        ScriptValue::Int(5)
    );
    let mut lua_double = |_caller: &str, res: &str, name: &str, args: Vec<ScriptValue>| {
        assert_eq!((res, name), ("luares", "double"));
        match args.first() {
            Some(ScriptValue::Int(n)) => Ok(ScriptValue::Int(n * 2)),
            _ => Err(ScriptError::InvalidPayload("x".into())),
        }
    };
    assert_eq!(
        rt.call_export_with_bridge(
            Some("other"),
            "jsres",
            "viaLua",
            vec![ScriptValue::Int(21)],
            &host,
            Some(&mut lua_double),
        )
        .unwrap(),
        ScriptValue::Int(42)
    );
    assert!(matches!(
        rt.call_export("jsres", "nope", vec![], &host),
        Err(ScriptError::ExportNotFound { .. })
    ));

    // Commands: open ones run, restricted ones need permission.
    assert!(
        rt.dispatch_command_with_bridge(
            NodeCommand {
                source: PlayerId(3),
                is_admin: false,
                command: "PING",
                args: &["a".into()],
                raw: "ping a",
            },
            &host,
            None
        )
        .unwrap()
    );
    assert!(matches!(
        rt.dispatch_command_with_bridge(
            NodeCommand {
                source: PlayerId(3),
                is_admin: false,
                command: "secret",
                args: &[],
                raw: "secret",
            },
            &host,
            None
        ),
        Err(ScriptError::PermissionDenied(_))
    ));
    assert!(
        !rt.dispatch_command_with_bridge(
            NodeCommand {
                source: PlayerId(3),
                is_admin: true,
                command: "other",
                args: &[],
                raw: "other",
            },
            &host,
            None
        )
        .unwrap()
    );
    assert!(local_events(&host).contains(&(
        "jsres:pong".to_owned(),
        vec![
            ScriptValue::Int(3),
            ScriptValue::Array(vec![ScriptValue::Str("a".into())])
        ]
    )));

    // Timers and promises run on Node's own loop; their writes land on the next tick.
    let mut later = Vec::new();
    settle(&mut rt, &host, |h| {
        later.extend(local_events(h));
        later.iter().any(|(n, _)| n == "jsres:later") && later.iter().any(|(n, _)| n == "jsres:async")
    });

    rt.unload_resource("jsres").unwrap();
    assert!(rt.node_version().is_none(), "Node stops with its last resource");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn typescript_resource_is_compiled_and_net_events_go_to_clients() {
    if !node_available() {
        return;
    }
    let root = temp_root("ts");
    let bundle = write_resource(
        &root,
        "tsres",
        &[(
            "server/main.ts",
            r#"
interface Greeting { to: number; text: string }
type Color = 'red' | 'blue';
const greet = (g: Greeting, c: Color = 'blue'): void => {
    emitNet('tsres:greet', g.to, g.text, c);
};
onNet('tsres:ask', () => greet({ to: source as unknown as number, text: 'hi' }));
emitNet('tsres:all', -1, 1.5);
"#,
        )],
        &["server/main.ts"],
    );
    let host = InMemoryHostApi::new();
    let mut rt = runtime();
    rt.load_resource(&bundle, &host).unwrap();
    rt.dispatch_event(
        &ScriptEvent {
            name: "tsres:ask".into(),
            source: Some(PlayerId(5)),
            args: vec![],
        },
        &host,
    )
    .unwrap();
    let sent: Vec<(String, EventTarget, Vec<ScriptValue>)> = host
        .drain_outbound_events()
        .into_iter()
        .filter_map(|e| match e {
            OutboundEvent::Client {
                name, target, args, ..
            } => Some((name, target, args)),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        vec![
            (
                "tsres:all".to_owned(),
                EventTarget::Broadcast,
                vec![ScriptValue::Float(1.5)]
            ),
            (
                "tsres:greet".to_owned(),
                EventTarget::Player(PlayerId(5)),
                vec![ScriptValue::Str("hi".into()), ScriptValue::Str("blue".into())]
            ),
        ]
    );
    rt.unload_resource("tsres").unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn typescript_that_needs_a_compiler_uses_the_resources_typescript_package() {
    if !node_available() {
        return;
    }
    let root = temp_root("tsc");
    let source = "enum Color { Red, Blue }\nemit('tsc:color', Color.Blue);\n";
    // Without the package, Node either compiles the enum itself (older Node) or says what to add.
    let bare = write_resource(&root, "bare", &[("server/main.ts", source)], &["server/main.ts"]);
    let host = InMemoryHostApi::new();
    let mut rt = runtime();
    match rt.load_resource(&bare, &host) {
        Ok(()) => rt.unload_resource("bare").unwrap(),
        Err(e) => assert!(e.to_string().contains("npm i -D typescript"), "{e}"),
    }

    // A stand-in for the real package: it proves the resource's own compiler is used.
    let fake_tsc = r#"
module.exports = {
    ModuleKind: { CommonJS: 1 },
    ScriptTarget: { ES2022: 9 },
    transpileModule: (code, opts) => ({
        outputText: "emit('tsc:compiled', " + JSON.stringify(opts.fileName.endsWith('main.ts')) + ", " + opts.compilerOptions.module + ");",
    }),
};
"#;
    let with_tsc = write_resource(
        &root,
        "withtsc",
        &[
            ("server/main.ts", source),
            ("node_modules/typescript/index.js", fake_tsc),
        ],
        &["server/main.ts"],
    );
    rt.load_resource(&with_tsc, &host).unwrap();
    assert_eq!(
        local_events(&host),
        vec![(
            "tsc:compiled".to_owned(),
            vec![ScriptValue::Bool(true), ScriptValue::Int(1)]
        )]
    );
    rt.unload_resource("withtsc").unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_script_error_fails_the_load_and_a_hung_handler_stops_node() {
    if !node_available() {
        return;
    }
    let root = temp_root("bad");
    let broken = write_resource(
        &root,
        "broken",
        &[("server/main.js", "throw new Error('boom at start');\n")],
        &["server/main.js"],
    );
    let host = InMemoryHostApi::new();
    let mut rt = runtime();
    let err = rt.load_resource(&broken, &host).unwrap_err().to_string();
    assert!(err.contains("boom at start"), "{err}");
    assert!(!rt.is_loaded("broken"));

    let hang = write_resource(
        &root,
        "hang",
        &[("server/main.js", "on('hang:now', () => { for (;;) {} });\n")],
        &["server/main.js"],
    );
    rt.load_resource(&hang, &host).unwrap();
    let err = rt
        .dispatch_event(
            &ScriptEvent {
                name: "hang:now".into(),
                source: None,
                args: vec![],
            },
            &host,
        )
        .unwrap_err();
    assert!(matches!(err, ScriptError::WatchdogTimeout { .. }), "{err}");
    assert!(!rt.is_loaded("hang"));
    assert!(host.drain_logs().iter().any(|(res, msg)| res == "hang" && msg.contains("start the resource again")));

    // The next start gets a fresh Node.
    let fresh = write_resource(
        &root,
        "fresh",
        &[("server/main.js", "exports('ok', () => true);\n")],
        &["server/main.js"],
    );
    rt.load_resource(&fresh, &host).unwrap();
    assert_eq!(
        rt.call_export("fresh", "ok", vec![], &host).unwrap(),
        ScriptValue::Bool(true)
    );
    rt.unload_resource("fresh").unwrap();
    let _ = fs::remove_dir_all(root);
}

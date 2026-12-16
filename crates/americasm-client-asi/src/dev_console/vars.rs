//! Console variables: `set` (this session), `seta` (saved to `console.cfg`) and the read-only
//! values a server replicates (`setr` on the server, `__convar:<name>` in global state).
//!
//! A variable has up to two values: the player's own and the server's. The server's wins and
//! cannot be changed from the console; when the server stops sending it (disconnect), the
//! player's own value applies again.

use std::collections::BTreeMap;

/// Most variables one store holds (built-ins included).
pub const MAX_VARS: usize = 256;
/// Longest variable name.
pub const MAX_VAR_NAME_LEN: usize = 64;
/// Longest variable value, in characters.
pub const MAX_VAR_VALUE_CHARS: usize = 256;

/// What kind of value a built-in variable takes.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum VarKind {
    Bool,
    Int { min: i64, max: i64 },
    Text,
}

/// A variable the client itself reads.
#[derive(Copy, Clone, Debug)]
pub struct VarSpec {
    pub name: &'static str,
    pub default: &'static str,
    pub kind: VarKind,
    /// Turning it on needs developer mode.
    pub dev_only: bool,
    pub help: &'static str,
}

pub const VAR_DRAW_FPS: &str = "cl_drawfps";
pub const VAR_DRAW_PERF: &str = "cl_drawperf";
pub const VAR_NETGRAPH: &str = "netgraph";
pub const VAR_RESMON: &str = "resmon";
pub const VAR_NET_EVENT_LOG: &str = "netEventLog";
pub const VAR_NET_OBJ_VIEWER: &str = "netobjviewer";
pub const VAR_STR_DBG: &str = "strdbg";
pub const VAR_NET_STATS_FILE: &str = "net_statsFile";
/// Server-replicated switch for developer mode (`setr sv_devMode true` in the server config).
pub const VAR_DEV_MODE: &str = "sv_devMode";

/// The built-in variables, in the order `cmdlist` shows them.
pub const BUILTIN_VARS: &[VarSpec] = &[
    VarSpec {
        name: VAR_DRAW_FPS,
        default: "false",
        kind: VarKind::Bool,
        dev_only: false,
        help: "Show the frame rate on the right of the screen",
    },
    VarSpec {
        name: VAR_DRAW_PERF,
        default: "false",
        kind: VarKind::Bool,
        dev_only: false,
        help: "Show FPS, frame time, ping, packet loss and client CPU use",
    },
    VarSpec {
        name: VAR_NETGRAPH,
        default: "false",
        kind: VarKind::Bool,
        dev_only: false,
        help: "Show ping, loss, and packets and bytes in/out per second",
    },
    VarSpec {
        name: VAR_RESMON,
        default: "false",
        kind: VarKind::Bool,
        dev_only: true,
        help: "Show script CPU time and memory per client resource",
    },
    VarSpec {
        name: VAR_NET_EVENT_LOG,
        default: "false",
        kind: VarKind::Bool,
        dev_only: true,
        help: "Log script network events (direction, name, size) to the console",
    },
    VarSpec {
        name: VAR_NET_OBJ_VIEWER,
        default: "false",
        kind: VarKind::Bool,
        dev_only: true,
        help: "Show the synced network objects (players, vehicles, NPCs)",
    },
    VarSpec {
        name: VAR_STR_DBG,
        default: "false",
        kind: VarKind::Bool,
        dev_only: true,
        help: "Show what resource streaming has mounted and registered",
    },
    VarSpec {
        name: VAR_NET_STATS_FILE,
        default: "",
        kind: VarKind::Text,
        dev_only: false,
        help: "Write network stats once a second to this CSV in the multiplayer data folder",
    },
];

/// The built-in spec of `name` (case-insensitive).
pub fn builtin_var(name: &str) -> Option<&'static VarSpec> {
    BUILTIN_VARS
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
}

/// Reads a console boolean: `true/false`, `1/0`, `on/off`, `yes/no`.
pub fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" | "show" => Some(true),
        "false" | "0" | "off" | "no" | "hide" => Some(false),
        _ => None,
    }
}

/// Why a `set` was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VarError {
    InvalidName,
    InvalidValue(String),
    /// The server set this one.
    ReadOnly,
    /// `sv_` variables come only from the server.
    ServerOnly,
    Full,
}

impl VarError {
    pub fn message(&self, name: &str) -> String {
        match self {
            Self::InvalidName => format!(
                "'{name}' is not a valid variable name (1-{MAX_VAR_NAME_LEN} of A-Z a-z 0-9 _ . : -)"
            ),
            Self::InvalidValue(why) => format!("{name}: {why}"),
            Self::ReadOnly => format!("{name} is set by the server and is read-only"),
            Self::ServerOnly => format!("{name}: sv_ variables can only be set by the server"),
            Self::Full => format!("too many variables (max {MAX_VARS})"),
        }
    }
}

/// Where a variable's current value comes from.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum VarOrigin {
    Default,
    Session,
    Saved,
    Server,
}

impl VarOrigin {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Session => "set",
            Self::Saved => "seta",
            Self::Server => "server",
        }
    }
}

/// One row of [`VarStore::list`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VarView {
    pub name: String,
    pub value: String,
    pub origin: VarOrigin,
    pub help: &'static str,
}

#[derive(Clone, Debug, Default)]
struct Var {
    name: String,
    local: Option<String>,
    server: Option<String>,
    archived: bool,
}

/// The variables of one console.
#[derive(Clone, Debug, Default)]
pub struct VarStore {
    vars: BTreeMap<String, Var>,
    revision: u64,
}

pub fn is_valid_var_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_VAR_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

fn check_value(spec: Option<&VarSpec>, value: &str) -> Result<String, VarError> {
    if value.chars().count() > MAX_VAR_VALUE_CHARS {
        return Err(VarError::InvalidValue(format!(
            "value is longer than {MAX_VAR_VALUE_CHARS} characters"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(VarError::InvalidValue(
            "value has control characters".to_owned(),
        ));
    }
    let Some(spec) = spec else {
        return Ok(value.to_owned());
    };
    match spec.kind {
        VarKind::Bool => parse_bool(value)
            .map(|b| b.to_string())
            .ok_or_else(|| VarError::InvalidValue("expects true or false".to_owned())),
        VarKind::Int { min, max } => match value.trim().parse::<i64>() {
            Ok(n) if (min..=max).contains(&n) => Ok(n.to_string()),
            _ => Err(VarError::InvalidValue(format!(
                "expects a whole number from {min} to {max}"
            ))),
        },
        VarKind::Text => Ok(value.trim().to_owned()),
    }
}

impl VarStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Changes whenever any value changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn key(name: &str) -> String {
        name.to_ascii_lowercase()
    }

    /// The value in effect: the server's, else the player's, else the built-in default.
    pub fn get(&self, name: &str) -> Option<String> {
        if let Some(v) = self.vars.get(&Self::key(name))
            && let Some(val) = v.server.as_ref().or(v.local.as_ref())
        {
            return Some(val.clone());
        }
        builtin_var(name).map(|s| s.default.to_owned())
    }

    pub fn get_bool(&self, name: &str) -> bool {
        self.get(name).and_then(|v| parse_bool(&v)).unwrap_or(false)
    }

    /// `true` while the server holds this variable.
    pub fn is_replicated(&self, name: &str) -> bool {
        self.vars
            .get(&Self::key(name))
            .is_some_and(|v| v.server.is_some())
    }

    pub fn is_archived(&self, name: &str) -> bool {
        self.vars.get(&Self::key(name)).is_some_and(|v| v.archived)
    }

    /// `set` (`archive == false`) or `seta` (`archive == true`). Returns the stored value.
    pub fn set(&mut self, name: &str, value: &str, archive: bool) -> Result<String, VarError> {
        if !is_valid_var_name(name) {
            return Err(VarError::InvalidName);
        }
        if name.len() > 3 && name[..3].eq_ignore_ascii_case("sv_") {
            return Err(VarError::ServerOnly);
        }
        let key = Self::key(name);
        if self.vars.get(&key).is_some_and(|v| v.server.is_some()) {
            return Err(VarError::ReadOnly);
        }
        let spec = builtin_var(name);
        let value = check_value(spec, value)?;
        if !self.vars.contains_key(&key) && self.vars.len() >= MAX_VARS {
            return Err(VarError::Full);
        }
        let display = spec.map_or_else(|| name.to_owned(), |s| s.name.to_owned());
        let var = self.vars.entry(key).or_insert_with(|| Var {
            name: display,
            ..Var::default()
        });
        var.local = Some(value.clone());
        var.archived |= archive;
        self.revision += 1;
        Ok(value)
    }

    /// Replaces the server's values with `entries`; returns the names whose value changed.
    /// The built-in client variables (overlays, `net_statsFile`) stay the player's own: a
    /// server cannot force them, so those entries are ignored.
    pub fn sync_replicated(&mut self, entries: &[(String, String)]) -> Vec<String> {
        let mut changed = Vec::new();
        let mut incoming: BTreeMap<String, (&str, &str)> = BTreeMap::new();
        for (name, value) in entries {
            if is_valid_var_name(name) && builtin_var(name).is_none() {
                let value = if value.chars().count() > MAX_VAR_VALUE_CHARS {
                    &value[..value
                        .char_indices()
                        .nth(MAX_VAR_VALUE_CHARS)
                        .map_or(value.len(), |(i, _)| i)]
                } else {
                    value.as_str()
                };
                incoming.insert(Self::key(name), (name.as_str(), value));
            }
        }
        for (key, var) in &mut self.vars {
            if var.server.is_some() && !incoming.contains_key(key) {
                var.server = None;
                changed.push(var.name.clone());
            }
        }
        for (key, (name, value)) in incoming {
            if !self.vars.contains_key(&key) && self.vars.len() >= MAX_VARS {
                continue;
            }
            let var = self.vars.entry(key).or_insert_with(|| Var {
                name: builtin_var(name).map_or_else(|| name.to_owned(), |s| s.name.to_owned()),
                ..Var::default()
            });
            if var.server.as_deref() != Some(value) {
                var.server = Some(value.to_owned());
                changed.push(var.name.clone());
            }
        }
        // Server-only entries that are gone and never had a local value are forgotten.
        self.vars
            .retain(|_, v| v.server.is_some() || v.local.is_some() || v.archived);
        if !changed.is_empty() {
            self.revision += 1;
        }
        changed
    }

    /// Every variable with a value or a built-in default, sorted by name.
    pub fn list(&self) -> Vec<VarView> {
        let mut out: BTreeMap<String, VarView> = BTreeMap::new();
        for spec in BUILTIN_VARS {
            out.insert(
                Self::key(spec.name),
                VarView {
                    name: spec.name.to_owned(),
                    value: spec.default.to_owned(),
                    origin: VarOrigin::Default,
                    help: spec.help,
                },
            );
        }
        for (key, var) in &self.vars {
            let (value, origin) = if let Some(s) = &var.server {
                (s.clone(), VarOrigin::Server)
            } else if let Some(l) = &var.local {
                let origin = if var.archived {
                    VarOrigin::Saved
                } else {
                    VarOrigin::Session
                };
                (l.clone(), origin)
            } else {
                continue;
            };
            out.insert(
                key.clone(),
                VarView {
                    name: var.name.clone(),
                    value,
                    origin,
                    help: builtin_var(&var.name).map_or("", |s| s.help),
                },
            );
        }
        out.into_values().collect()
    }

    /// `seta` lines for `console.cfg`: the player's own saved values.
    pub fn archived_entries(&self) -> Vec<(String, String)> {
        self.vars
            .values()
            .filter(|v| v.archived)
            .filter_map(|v| v.local.as_ref().map(|l| (v.name.clone(), l.clone())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_defaults_and_bool_normalising() {
        let mut vars = VarStore::new();
        assert_eq!(vars.get(VAR_DRAW_FPS).as_deref(), Some("false"));
        assert!(!vars.get_bool(VAR_DRAW_FPS));
        assert_eq!(vars.set("CL_DRAWFPS", "on", false).unwrap(), "true");
        assert!(vars.get_bool(VAR_DRAW_FPS));
        assert!(matches!(
            vars.set(VAR_DRAW_FPS, "maybe", false),
            Err(VarError::InvalidValue(_))
        ));
        assert_eq!(vars.get("unknown_var"), None);
    }

    #[test]
    fn set_and_seta_differ_only_in_saving() {
        let mut vars = VarStore::new();
        vars.set("my_var", "one", false).unwrap();
        vars.set("saved_var", "two words", true).unwrap();
        assert_eq!(vars.get("my_var").as_deref(), Some("one"));
        assert!(!vars.is_archived("my_var"));
        assert!(vars.is_archived("saved_var"));
        assert_eq!(
            vars.archived_entries(),
            vec![("saved_var".to_owned(), "two words".to_owned())]
        );
        let row = vars
            .list()
            .into_iter()
            .find(|v| v.name == "saved_var")
            .unwrap();
        assert_eq!(row.origin, VarOrigin::Saved);
    }

    #[test]
    fn rejects_bad_names_values_and_sv_prefix() {
        let mut vars = VarStore::new();
        assert_eq!(vars.set("bad name", "x", false), Err(VarError::InvalidName));
        assert_eq!(vars.set("", "x", false), Err(VarError::InvalidName));
        assert_eq!(
            vars.set("sv_devMode", "true", false),
            Err(VarError::ServerOnly)
        );
        assert!(matches!(
            vars.set("x", "a\u{7}b", false),
            Err(VarError::InvalidValue(_))
        ));
        let long = "x".repeat(MAX_VAR_VALUE_CHARS + 1);
        assert!(matches!(
            vars.set("x", &long, false),
            Err(VarError::InvalidValue(_))
        ));
    }

    #[test]
    fn server_values_win_are_read_only_and_go_away_on_disconnect() {
        let mut vars = VarStore::new();
        vars.set("ui_brand", "#111111", true).unwrap();
        let changed = vars.sync_replicated(&[
            ("ui_brand".to_owned(), "#C0392B".to_owned()),
            ("sv_devMode".to_owned(), "true".to_owned()),
        ]);
        assert_eq!(changed.len(), 2);
        assert_eq!(vars.get("ui_brand").as_deref(), Some("#C0392B"));
        assert!(vars.get_bool(VAR_DEV_MODE));
        assert!(vars.is_replicated("UI_BRAND"));
        assert_eq!(
            vars.set("ui_brand", "#000000", false),
            Err(VarError::ReadOnly)
        );
        // Same list again: nothing changes.
        assert!(
            vars.sync_replicated(&[
                ("ui_brand".to_owned(), "#C0392B".to_owned()),
                ("sv_devMode".to_owned(), "true".to_owned()),
            ])
            .is_empty()
        );
        // Disconnect: the player's own value applies again, the server-only one is gone.
        vars.sync_replicated(&[]);
        assert_eq!(vars.get("ui_brand").as_deref(), Some("#111111"));
        assert!(!vars.get_bool(VAR_DEV_MODE));
        assert!(!vars.list().iter().any(|v| v.name == "sv_devMode"));
    }

    #[test]
    fn server_cannot_force_builtin_client_vars() {
        let mut vars = VarStore::new();
        vars.set(VAR_DRAW_FPS, "true", true).unwrap();
        let changed = vars.sync_replicated(&[
            (VAR_NET_STATS_FILE.to_owned(), "NUL.csv".to_owned()),
            ("NETGRAPH".to_owned(), "true".to_owned()),
            (VAR_DRAW_FPS.to_owned(), "false".to_owned()),
            (VAR_DRAW_PERF.to_owned(), "true".to_owned()),
            (VAR_RESMON.to_owned(), "true".to_owned()),
            (VAR_DEV_MODE.to_owned(), "true".to_owned()),
        ]);
        assert_eq!(changed, vec![VAR_DEV_MODE.to_owned()]);
        assert!(vars.get_bool(VAR_DEV_MODE));
        assert_eq!(vars.get(VAR_NET_STATS_FILE).as_deref(), Some(""));
        assert!(!vars.get_bool(VAR_NETGRAPH));
        assert!(!vars.get_bool(VAR_DRAW_PERF));
        assert!(!vars.get_bool(VAR_RESMON));
        // The player's own saved value stays in effect and editable.
        assert!(vars.get_bool(VAR_DRAW_FPS));
        assert!(!vars.is_replicated(VAR_DRAW_FPS));
        assert!(vars.set(VAR_NETGRAPH, "true", false).is_ok());
    }

    #[test]
    fn list_has_builtins_sorted_with_origins() {
        let mut vars = VarStore::new();
        vars.sync_replicated(&[("zz_server".to_owned(), "1".to_owned())]);
        vars.set("aa_local", "2", false).unwrap();
        let list = vars.list();
        let names: Vec<&str> = list.iter().map(|v| v.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_by_key(|n| n.to_ascii_lowercase());
        assert_eq!(names, sorted);
        assert!(names.contains(&VAR_DRAW_FPS));
        assert_eq!(
            list.iter().find(|v| v.name == "zz_server").unwrap().origin,
            VarOrigin::Server
        );
        assert_eq!(
            list.iter().find(|v| v.name == "aa_local").unwrap().origin,
            VarOrigin::Session
        );
    }
}

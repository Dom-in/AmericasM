//! `--report` of the resource import command: how ready imported Lua resources are to run here.
//!
//! For each resource it lists the global functions its client, server and shared scripts call
//! (`PascalCase` names and `Table.Name` calls on `PascalCase` tables such as `Utils.Wait`),
//! drops the ones the resource defines itself, and checks the rest against the functions a real
//! client or server Lua VM offers: the runtime's own globals plus, when its folder is found,
//! compat layer (`COMPAT_RESOURCE`) converted resources import. The score is the share of
//! distinct called names that exist on the side they are called from.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use americasm_resources::fxmanifest::convert_fxmanifest_dir;
use americasm_resources::{ResourceBundle, ResourceManifest};
use americasm_script_lua::LuaScriptRuntime;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_scripting::{InMemoryHostApi, ScriptRuntime, ScriptSide, ScriptValue};

/// Name of the compat layer resource folder.
pub const COMPAT_RESOURCE: &str = "americasm-compat-fivem";
const PROBE_RESOURCE: &str = "americasm-compat-probe";
/// Largest script read for the scan.
const MAX_SCRIPT_BYTES: u64 = 4 * 1024 * 1024;

/// Global functions a Lua VM offers on each side.
#[derive(Clone, Debug, Default)]
pub struct KnownGlobals {
    pub client: BTreeSet<String>,
    pub server: BTreeSet<String>,
    /// Whether the compat layer was loaded into the probe.
    pub with_compat: bool,
    /// Extra folders holding the resources `@resource/file` imports point at (the compat
    /// layer's resources folder); a resource's own parent folder is always searched.
    pub import_roots: Vec<PathBuf>,
}

/// One called name the runtime does not offer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MissingCall {
    pub name: String,
    /// `client`, `server` or `client+server`.
    pub side: &'static str,
    /// Calls across the resource's scripts.
    pub calls: u32,
}

/// Readiness of one resource.
#[derive(Clone, Debug)]
pub struct ResourceCompat {
    pub name: String,
    pub dir: PathBuf,
    /// Distinct called names found, per side they are called from.
    pub called: usize,
    /// Of those, how many exist on that side.
    pub known: usize,
    /// Missing names, most called first.
    pub missing: Vec<MissingCall>,
    /// Scripts listed in the manifest that could not be read.
    pub unreadable: Vec<String>,
    /// Set when the resource could not be analysed at all.
    pub error: Option<String>,
}

impl ResourceCompat {
    /// Share of called names that exist, `0..=100` (100 when nothing is called).
    pub fn score(&self) -> u32 {
        if self.called == 0 {
            return 100;
        }
        u32::try_from(self.known * 100 / self.called).unwrap_or(100)
    }
}

/// Lua source with comments and string contents blanked (kept the same length), so a scan
/// only sees code.
fn strip_lua(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for c in &mut out[from..to.min(b.len())] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    // `[[`, `[=[`... long bracket at `i`: returns the level.
    let long_open = |i: usize| -> Option<usize> {
        if b.get(i) != Some(&b'[') {
            return None;
        }
        let mut j = i + 1;
        while b.get(j) == Some(&b'=') {
            j += 1;
        }
        (b.get(j) == Some(&b'[')).then_some(j - i - 1)
    };
    let long_end = |from: usize, level: usize| -> usize {
        let close = format!("]{}]", "=".repeat(level));
        src[from..]
            .find(&close)
            .map_or(b.len(), |p| from + p + close.len())
    };
    while i < b.len() {
        if b[i] == b'-' && b.get(i + 1) == Some(&b'-') {
            let end = if let Some(level) = long_open(i + 2) {
                long_end(i + 2, level)
            } else {
                src[i..].find('\n').map_or(b.len(), |p| i + p)
            };
            blank(&mut out, i, end);
            i = end;
        } else if let Some(level) = long_open(i) {
            let end = long_end(i, level);
            blank(&mut out, i, end);
            i = end;
        } else if b[i] == b'"' || b[i] == b'\'' {
            let q = b[i];
            let mut j = i + 1;
            while j < b.len() && b[j] != q && b[j] != b'\n' {
                if b[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            let end = (j + 1).min(b.len());
            blank(&mut out, i + 1, end.saturating_sub(1).max(i + 1));
            i = end;
        } else {
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The `PascalCase` global calls in `src` (`Name(`, `Name "x"`, `Name {..}`, `Tbl.Name(`) with
/// their counts, and the names `src` defines itself (functions and assigned globals).
pub fn scan_lua(src: &str) -> (BTreeMap<String, u32>, BTreeSet<String>) {
    let code = strip_lua(src);
    let b = code.as_bytes();
    let mut calls = BTreeMap::new();
    let mut defined = BTreeSet::new();
    let mut i = 0;
    while i < b.len() {
        if !is_ident_start(b[i]) || (i > 0 && is_ident(b[i - 1])) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_ident(b[i]) {
            i += 1;
        }
        // A dotted path `A.B` (no `:` method calls).
        let mut end = i;
        while end + 1 < b.len() && b[end] == b'.' && is_ident_start(b[end + 1]) {
            end += 1;
            while end < b.len() && is_ident(b[end]) {
                end += 1;
            }
        }
        let path = &code[start..end];
        let prev = code[..start].trim_end();
        let after_field = prev.ends_with('.') || prev.ends_with(':');
        let mut k = end;
        while k < b.len() && b[k].is_ascii_whitespace() && b[k] != b'\n' {
            k += 1;
        }
        let next = b.get(k).copied();
        let head = path.split('.').next().unwrap_or("");
        if !after_field && head.as_bytes()[0].is_ascii_uppercase() {
            let assigned = next == Some(b'=') && b.get(k + 1) != Some(&b'=') && !path.contains('.');
            if prev.ends_with("function") || assigned {
                defined.insert(path.to_owned());
            } else if matches!(next, Some(b'(' | b'"' | b'\'' | b'{'))
                && path.split('.').count() <= 2
            {
                *calls.entry(path.to_owned()).or_insert(0) += 1;
            }
        }
        i = end.max(start + 1);
    }
    (calls, defined)
}

/// Writes the probe resource (the compat layer's scripts, when `compat_dir` is given, plus a
/// script exporting the VM's global functions) into `dir`.
fn write_probe(dir: &Path, compat_dir: Option<&Path>) -> Result<(), String> {
    let io = |e: std::io::Error| format!("probe: {e}");
    fs::create_dir_all(dir).map_err(io)?;
    let mut shared = Vec::new();
    let mut server = Vec::new();
    let mut client = Vec::new();
    if let Some(c) = compat_dir {
        for (side, files, list) in [
            ("shared", &["compat.lua"][..], &mut shared),
            ("server", &["compat.lua", "install.lua"][..], &mut server),
            ("client", &["compat.lua", "install.lua"][..], &mut client),
        ] {
            fs::create_dir_all(dir.join(side)).map_err(io)?;
            for f in files {
                fs::copy(c.join(side).join(f), dir.join(side).join(f)).map_err(io)?;
                list.push(format!("\"{side}/{f}\""));
            }
        }
    }
    fs::write(
        dir.join("probe.lua"),
        r#"exports("ProbeNames", function()
    local out = {}
    for k, v in pairs(_G) do
        if type(k) == "string" then
            if type(v) == "function" then
                out[#out + 1] = k
            elseif type(v) == "table" and k ~= "_G" and k:match("^%u") then
                for k2, v2 in pairs(v) do
                    if type(k2) == "string" and type(v2) == "function" then
                        out[#out + 1] = k .. "." .. k2
                    end
                end
            end
        end
    end
    return table.concat(out, "\n")
end)
"#,
    )
    .map_err(io)?;
    // Listed once (shared): it reads the globals when called, after every script has run.
    shared.push("\"probe.lua\"".to_owned());
    let export = r#"{ name = "ProbeNames", params = [], returns = "string", description = "Global function names." }"#;
    let toml = format!(
        "[resource]\napi_version = 2\nname = \"{PROBE_RESOURCE}\"\nversion = \"0.1.0\"\nauthor = \"americasm-cli\"\ndescription = \"Lists the VM's global functions.\"\ndependencies = []\n\n[scripts]\nshared = [{}]\nserver = [{}]\nclient = [{}]\n\n[exports]\nserver = [{export}]\nclient = [{export}]\n",
        shared.join(", "),
        server.join(", "),
        client.join(", "),
    );
    fs::write(dir.join("resource.toml"), toml).map_err(io)
}

fn probe_side(bundle: &ResourceBundle, side: ScriptSide) -> Result<BTreeSet<String>, String> {
    let host = InMemoryHostApi::new();
    host.register_resource_capabilities(
        bundle.name(),
        bundle.manifest.resource.api_version,
        bundle.manifest.capabilities,
    );
    let mut rt = LuaScriptRuntime::new(
        side,
        LuaSandboxConfig {
            hard_budget_us: 2_000_000,
            ..LuaSandboxConfig::default()
        },
    );
    rt.load_resource(bundle, &host)
        .map_err(|e| format!("probe load: {e}"))?;
    match rt
        .call_export(PROBE_RESOURCE, "ProbeNames", vec![], &host)
        .map_err(|e| format!("probe call: {e}"))?
    {
        ScriptValue::Str(s) => Ok(s.lines().map(str::to_owned).collect()),
        other => Err(format!("probe returned {other:?}")),
    }
}

/// The global functions client and server Lua VMs offer, probed from real runtimes, with the
/// compat layer loaded when `compat_dir` is given.
pub fn probe_known_globals(compat_dir: Option<&Path>) -> Result<KnownGlobals, String> {
    let dir = std::env::temp_dir().join(format!("{PROBE_RESOURCE}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let result = write_probe(&dir, compat_dir).and_then(|()| {
        let bundle = ResourceBundle::load_from_dir(&dir).map_err(|e| format!("probe: {e}"))?;
        Ok(KnownGlobals {
            client: probe_side(&bundle, ScriptSide::Client)?,
            server: probe_side(&bundle, ScriptSide::Server)?,
            with_compat: compat_dir.is_some(),
            import_roots: compat_dir
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .into_iter()
                .collect(),
        })
    });
    let _ = fs::remove_dir_all(&dir);
    result
}

/// Finds the compat layer folder: `explicit`, else the compat layer folder next to or above
/// `near` (a resources folder holds it), else in the current directory's `resources/`.
pub fn find_compat_dir(explicit: Option<&Path>, near: &Path) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return p.join("resource.toml").is_file().then(|| p.to_path_buf());
    }
    let mut cur = Some(near);
    while let Some(d) = cur {
        for cand in [
            d.join(COMPAT_RESOURCE),
            d.join("resources").join(COMPAT_RESOURCE),
        ] {
            if cand.join("resource.toml").is_file() {
                return Some(cand);
            }
        }
        cur = d.parent();
    }
    None
}

fn manifest_of(dir: &Path, name: &str) -> Result<ResourceManifest, String> {
    let toml = dir.join("resource.toml");
    if toml.is_file() {
        ResourceManifest::load(&toml).map_err(|e| e.to_string())
    } else {
        convert_fxmanifest_dir(dir, name)
            .map(|c| c.manifest)
            .map_err(|e| e.to_string())
    }
}

/// Analyses one resource folder against `known`.
pub fn analyse_resource(dir: &Path, known: &KnownGlobals) -> ResourceCompat {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut out = ResourceCompat {
        name: name.clone(),
        dir: dir.to_path_buf(),
        called: 0,
        known: 0,
        missing: Vec::new(),
        unreadable: Vec::new(),
        error: None,
    };
    let manifest = match manifest_of(dir, &name) {
        Ok(m) => m,
        Err(e) => {
            out.error = Some(e);
            return out;
        }
    };
    // name -> (calls, from client, from server)
    let mut called: BTreeMap<String, (u32, bool, bool)> = BTreeMap::new();
    let mut defined = BTreeSet::new();
    let sides = [
        (&manifest.scripts.shared, true, true),
        (&manifest.scripts.client, true, false),
        (&manifest.scripts.server, false, true),
    ];
    for (files, on_client, on_server) in sides {
        for rel in files {
            if rel.starts_with('@') || !rel.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            let path = dir.join(rel);
            let text = fs::metadata(&path)
                .ok()
                .filter(|m| m.is_file() && m.len() <= MAX_SCRIPT_BYTES)
                .and_then(|_| fs::read(&path).ok())
                .map(|b| String::from_utf8_lossy(&b).into_owned());
            let Some(text) = text else {
                out.unreadable.push(rel.clone());
                continue;
            };
            let (calls, defs) = scan_lua(&text);
            defined.extend(defs);
            for (n, c) in calls {
                let e = called.entry(n).or_insert((0, false, false));
                e.0 += c;
                e.1 |= on_client;
                e.2 |= on_server;
            }
        }
    }
    // `@resource/file` imports (americasm-mysql's `MySQL`...) define names too.
    let roots: Vec<PathBuf> = dir
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .chain(known.import_roots.iter().cloned())
        .collect();
    for imp in manifest
        .imports
        .shared
        .iter()
        .chain(&manifest.imports.client)
        .chain(&manifest.imports.server)
    {
        let Some((res, rel)) = imp.strip_prefix('@').and_then(|s| s.split_once('/')) else {
            continue;
        };
        if res == COMPAT_RESOURCE || rel.contains("..") {
            continue;
        }
        if let Some(text) = roots
            .iter()
            .find_map(|r| fs::read_to_string(r.join(res).join(rel)).ok())
        {
            defined.extend(scan_lua(&text).1);
        }
    }
    for (n, (calls, on_client, on_server)) in called {
        let head = n.split('.').next().unwrap_or("");
        if defined.contains(&n) || defined.contains(head) {
            continue;
        }
        let miss_client = on_client && !known.client.contains(&n);
        let miss_server = on_server && !known.server.contains(&n);
        out.called += 1;
        if !(miss_client || miss_server) {
            out.known += 1;
            continue;
        }
        out.missing.push(MissingCall {
            name: n,
            side: match (miss_client, miss_server) {
                (true, true) => "client+server",
                (true, false) => "client",
                _ => "server",
            },
            calls,
        });
    }
    out.missing
        .sort_by(|a, b| b.calls.cmp(&a.calls).then_with(|| a.name.cmp(&b.name)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_finds_global_calls_and_skips_comments_strings_methods_and_own_functions() {
        let src = r#"
-- GetPlayerPed(-1) in a comment
--[[ TriggerEvent('x') in a block comment ]]
local function helper() return GetEntityCoords(PlayerPedId()) end
function MyThing(a) return a end
Config = {}
CreateThread(function()
    while true do
        Utils.Wait(0)
        DrawText3D(1, 2, 3, "SetEntityHealth(ped, 0) in a string")
        local s = ("x"):Format(1)
        obj:Method(2)
        MyThing(1)
        print(json.encode({}))
        TriggerServerEvent 'a:b'
    end
end)
"#;
        let (calls, defined) = scan_lua(src);
        let names: Vec<&str> = calls.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "CreateThread",
                "DrawText3D",
                "GetEntityCoords",
                "MyThing",
                "PlayerPedId",
                "TriggerServerEvent",
                "Utils.Wait"
            ]
        );
        assert!(defined.contains("MyThing") && defined.contains("Config"));
        assert!(!calls.contains_key("SetEntityHealth"));
        assert!(!calls.contains_key("Format") && !calls.contains_key("Method"));
    }

    #[test]
    fn long_strings_and_escaped_quotes_are_blanked() {
        let src = "local a = [==[ GetX() ]==] local b = \"q\\\" GetY()\" GetZ()";
        let (calls, _) = scan_lua(src);
        assert_eq!(calls.keys().collect::<Vec<_>>(), ["GetZ"]);
    }

    fn compat_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../resources")
            .join(COMPAT_RESOURCE)
    }

    #[test]
    fn probe_lists_runtime_and_compat_globals_per_side() {
        let known = probe_known_globals(Some(&compat_dir())).expect("probe");
        assert!(known.with_compat);
        for side in [&known.client, &known.server] {
            assert!(side.contains("TriggerEvent"), "runtime global");
            assert!(side.iter().any(|n| n.contains('.')), "table functions");
        }
        assert!(known.client.contains("TriggerServerEvent"));
        assert!(
            known.client.contains("PlayerPedId"),
            "compat global on the client"
        );
        assert!(!known.client.contains("ProbeNames"));
    }

    #[test]
    fn a_resource_is_scored_against_the_side_it_runs_on() {
        let dir = std::env::temp_dir().join(format!("amcli-compat-report-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("client")).unwrap();
        fs::write(
            dir.join("fxmanifest.lua"),
            "fx_version 'cerulean'\ngame 'gta5'\nclient_script 'client/main.lua'\n",
        )
        .unwrap();
        fs::write(
            dir.join("client/main.lua"),
            "CreateThread(function() local p = PlayerPedId() SetPedToRagdoll(p, 1, 1, 0) SetPedToRagdoll(p, 1, 1, 0) end)\n",
        )
        .unwrap();
        let known = KnownGlobals {
            client: ["CreateThread", "PlayerPedId"].map(str::to_owned).into(),
            server: BTreeSet::new(),
            with_compat: true,
            import_roots: Vec::new(),
        };
        let r = analyse_resource(&dir, &known);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(r.error, None);
        assert_eq!((r.called, r.known), (3, 2));
        assert_eq!(r.score(), 66);
        assert_eq!(
            r.missing,
            [MissingCall {
                name: "SetPedToRagdoll".to_owned(),
                side: "client",
                calls: 2
            }]
        );
    }
}

//! Node.js resources next to Lua ones in the server's resource manager. Skipped (with a note)
//! when Node.js 22.13 or newer is not installed.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use americasm_proto::{EventTarget, PlayerId};
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_scripting::{OutboundEvent, ScriptValue, encode_script_args};
use americasm_server::ResourceManager;

fn node_available() -> bool {
    let node = std::env::var_os("AMERICASM_NODE").unwrap_or_else(|| "node".into());
    let ok = std::process::Command::new(&node)
        .arg("-e")
        .arg("process.exit(typeof require('node:module').stripTypeScriptTypes === 'function' ? 0 : 1)")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        eprintln!("skipped: Node.js 22.13 or newer not found");
    }
    ok
}

fn temp_root() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "americasm_node_resources_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, rel: &str, text: &str) {
    let full = root.join(rel);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
}

fn client_events(flush_events: Vec<OutboundEvent>) -> Vec<(String, EventTarget, Vec<ScriptValue>)> {
    flush_events
        .into_iter()
        .filter_map(|e| match e {
            OutboundEvent::Client {
                name, target, args, ..
            } => Some((name, target, args)),
            _ => None,
        })
        .collect()
}

#[test]
fn node_resource_runs_beside_lua_and_answers_clients_commands_and_events() {
    if !node_available() {
        return;
    }
    let root = temp_root();
    write(
        &root,
        "lua_core/resource.toml",
        "[resource]\napi_version = 2\nname = \"lua_core\"\nversion = \"1.0.0\"\n[scripts]\nserver = [\"main.lua\"]\n",
    );
    write(
        &root,
        "lua_core/main.lua",
        r#"
exports('triple', function(x) return x * 3 end)
exports('whoCalled', function() return tostring(GetInvokingResource()) end)
AddEventHandler('node:hello', function(n) TriggerClientEvent('lua:heard', -1, n) end)
"#,
    );
    write(
        &root,
        "node_app/resource.toml",
        "[resource]\napi_version = 2\nname = \"node_app\"\nversion = \"1.0.0\"\nruntime = \"node\"\n[scripts]\nserver = [\"server/main.ts\"]\n",
    );
    write(
        &root,
        "node_app/server/main.ts",
        r#"
const path: typeof import('node:path') = require('node:path');
let started = false;
on('onResourceStart', (name: string) => { if (name === GetCurrentResourceName()) started = true; });
exports('viaLua', (x: number): number => exports.lua_core.triple(x) + 1);
exports('asker', (): string => exports.lua_core.whoCalled());
exports('started', (): boolean => started);
onNet('app:buy', (item: string) => {
    emitNet('app:bought', source, item, path.basename('/shop/' + item));
});
RegisterCommand('wave', (src: number, args: string[]) => {
    emitNet('app:waved', src, args.join(' '));
}, false);
emit('node:hello', 7);
"#,
    );

    let mut rm = ResourceManager::new(&root, LuaSandboxConfig::default());
    let (found, errs) = rm.refresh();
    assert_eq!(found, 2, "{errs:?}");
    rm.start("lua_core").unwrap();
    rm.start("node_app").unwrap();

    assert_eq!(
        rm.call_export("node_app", "started", vec![]).unwrap(),
        ScriptValue::Bool(true),
        "onResourceStart reached the Node resource"
    );
    assert_eq!(
        rm.call_export("node_app", "viaLua", vec![ScriptValue::Int(4)])
            .unwrap(),
        ScriptValue::Int(13)
    );
    assert_eq!(
        rm.call_export("node_app", "asker", vec![]).unwrap(),
        ScriptValue::Str("node_app".into()),
        "Lua sees the Node resource as the caller"
    );

    // A client's net event and chat command.
    let payload = encode_script_args(&[ScriptValue::Str("bread".into())]).unwrap();
    rm.dispatch_client_net_event(PlayerId(2), "app:buy", &payload)
        .unwrap();
    assert!(
        rm.dispatch_command_checked(PlayerId(2), false, "wave", &["hi".into(), "all".into()], "wave hi all")
            .unwrap()
    );

    // The local event Node sent at start reaches Lua when the flush delivers local events.
    let sent = client_events(rm.drain_flush().outbound_events);
    assert!(sent.contains(&(
        "app:bought".to_owned(),
        EventTarget::Player(PlayerId(2)),
        vec![ScriptValue::Str("bread".into()), ScriptValue::Str("bread".into())]
    )));
    assert!(sent.contains(&(
        "app:waved".to_owned(),
        EventTarget::Player(PlayerId(2)),
        vec![ScriptValue::Str("hi all".into())]
    )));
    let later = client_events(rm.drain_flush().outbound_events);
    assert!(
        sent.iter()
            .chain(later.iter())
            .any(|(n, _, a)| n == "lua:heard" && a == &vec![ScriptValue::Int(7)]),
        "{sent:?} {later:?}"
    );

    rm.stop("node_app").unwrap();
    assert!(rm.call_export("node_app", "viaLua", vec![ScriptValue::Int(1)]).is_err());
    let _ = fs::remove_dir_all(&root);
}

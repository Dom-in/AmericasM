//! Restarting a Node.js resource runs its code fresh, and Node resources stay apart from each
//! other. Needs `node` 22 or newer on the PATH (or `AMERICASM_NODE`); without it the tests are
//! skipped, unless `AMERICASM_NODE_TESTS` is set, when they fail.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use americasm_resources::ResourceBundle;
use americasm_script_lua::LuaScriptRuntime;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_script_node::NodeLoader;
use americasm_scripting::{InMemoryHostApi, ScriptEvent, ScriptRuntime, ScriptSide, ScriptValue};

fn node() -> Option<PathBuf> {
    let node =
        americasm_script_node::node_command(&std::env::var("AMERICASM_NODE").unwrap_or_default());
    if americasm_script_node::check_node(&node).is_err() {
        assert!(
            std::env::var_os("AMERICASM_NODE_TESTS").is_none(),
            "Node.js 22+ is missing"
        );
        eprintln!("skipped: no Node.js 22+");
        return None;
    }
    Some(node)
}

fn write(dir: &Path, files: &[(&str, &str)]) {
    for (rel, text) in files {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
}

fn make_resource(dir: &Path, name: &str, files: &[(&str, &str)]) -> ResourceBundle {
    write(dir, files);
    fs::write(
        dir.join("resource.toml"),
        format!(
            "[resource]\nname = \"{name}\"\nversion = \"1.0.0\"\n[scripts]\nserver = [\"server/main.js\"]\n"
        ),
    )
    .unwrap();
    ResourceBundle::load_from_dir(dir).unwrap()
}

fn js_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn event(rt: &mut LuaScriptRuntime, host: &InMemoryHostApi, name: &str) -> Result<(), String> {
    rt.dispatch_event(
        &ScriptEvent {
            name: name.to_owned(),
            source: None,
            args: vec![],
        },
        host,
    )
    .map_err(|e| e.to_string())
}

fn drain(host: &InMemoryHostApi) -> String {
    host.drain_logs()
        .into_iter()
        .map(|(_, l)| l)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Ticks the runtime for `ms` so calls Node made on its own (timers) are served.
fn run_for(rt: &mut LuaScriptRuntime, host: &InMemoryHostApi, ms: u64) -> String {
    let mut out = String::new();
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        rt.tick(16, host).unwrap();
        out.push_str(&drain(host));
        out.push('\n');
        std::thread::sleep(Duration::from_millis(10));
    }
    out
}

fn file_len(p: &Path) -> u64 {
    fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

#[test]
fn restarting_a_node_resource_runs_its_code_fresh() {
    let Some(node) = node() else { return };
    let root = std::env::temp_dir().join(format!("americasm_node_reload_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let dir = root.join("hot");
    let beat = root.join("beat.txt");
    let main_v1 = format!(
        r#"
const fs = require('fs');
const {{ v }} = require('./lib/v.cjs');
globalThis.loads = (globalThis.loads || 0) + 1;
on('hot:ping', () => console.log(`ping v${{v}} loads ${{globalThis.loads}}`));
on('hot:old', () => console.log('old handler ran'));
exports('ver', () => v);
exports('oldOnly', () => 'old export');
setInterval(() => fs.appendFileSync('{beat}', 'x'), 5);
setTick(() => {{}});
"#,
        beat = js_path(&beat)
    );
    let bundle = make_resource(
        &dir,
        "hot",
        &[
            ("server/main.js", &main_v1),
            ("lib/v.cjs", "exports.v = 1;"),
        ],
    );
    let host = InMemoryHostApi::new();
    let mut rt = LuaScriptRuntime::new(ScriptSide::Server, LuaSandboxConfig::default());
    rt.set_node_loader(Some(Arc::new(NodeLoader { node })));
    rt.load_resource(&bundle, &host)
        .unwrap_or_else(|e| panic!("load: {e}\n{}", drain(&host)));
    event(&mut rt, &host, "hot:ping").unwrap();
    event(&mut rt, &host, "hot:old").unwrap();
    let first = drain(&host);
    assert!(first.contains("ping v1 loads 1"), "{first}");
    assert!(first.contains("old handler ran"), "{first}");
    std::thread::sleep(Duration::from_millis(60));
    assert!(file_len(&beat) > 0, "the interval never ran");

    // Restart (what `restart`, `ensure` and hot reload do): stop, then load the edited files.
    rt.unload_resource_with_host("hot", &host).unwrap();
    let after_stop = file_len(&beat);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        file_len(&beat),
        after_stop,
        "the old interval kept running after the resource stopped"
    );
    write(
        &dir,
        &[
            (
                "server/main.js",
                "const { v } = require('./lib/v.cjs');\n\
                 globalThis.loads = (globalThis.loads || 0) + 1;\n\
                 on('hot:ping', () => console.log(`ping v${v} loads ${globalThis.loads}`));\n\
                 exports('ver', () => v);\n",
            ),
            ("lib/v.cjs", "exports.v = 2;"),
        ],
    );
    let bundle = ResourceBundle::load_from_dir(&dir).unwrap();
    rt.load_resource(&bundle, &host)
        .unwrap_or_else(|e| panic!("reload: {e}\n{}", drain(&host)));
    event(&mut rt, &host, "hot:ping").unwrap();
    event(&mut rt, &host, "hot:old").unwrap();
    let ticks = run_for(&mut rt, &host, 100);
    let second = drain(&host) + &ticks;
    assert!(
        second.contains("ping v2 loads 1"),
        "the edited script or module (or the old globals) came back:\n{second}"
    );
    assert!(
        !second.contains("old handler ran"),
        "a handler of the old code survived:\n{second}"
    );
    assert_eq!(
        rt.call_export("hot", "ver", vec![], &host).unwrap(),
        ScriptValue::Int(2)
    );
    assert!(
        rt.call_export("hot", "oldOnly", vec![], &host).is_err(),
        "an export of the old code survived"
    );
    assert_eq!(file_len(&beat), after_stop, "the old interval came back");
    rt.unload_resource_with_host("hot", &host).unwrap();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn node_resources_share_no_globals_modules_or_failures() {
    let Some(node) = node() else { return };
    let root = std::env::temp_dir().join(format!("americasm_node_apart_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    // One module file both resources load by the same absolute path.
    let shared = root.join("shared").join("count.cjs");
    write(&root, &[("shared/count.cjs", "exports.n = 0;")]);
    let shared = js_path(&shared);
    let a = make_resource(
        &root.join("a"),
        "a",
        &[(
            "server/main.js",
            &format!(
                "globalThis.secret = 'from a';\n\
                 var aTop = 1;\n\
                 require('{shared}').n += 5;\n\
                 Object.prototype.polluted = 'yes';\n\
                 setTimeout(() => {{ throw new Error('a timer threw'); }}, 5);\n\
                 setTick(() => {{ throw new Error('a tick threw'); }});\n\
                 on('a:die', () => process.exit(3));\n"
            ),
        )],
    );
    let b = make_resource(
        &root.join("b"),
        "b",
        &[(
            "server/main.js",
            &format!(
                "on('b:look', () => console.log(\
                   `b sees ${{typeof secret}} ${{typeof aTop}} ${{require('{shared}').n}} ${{({{}}).polluted}}`));\n\
                 let beats = 0;\n\
                 setInterval(() => {{ beats++; }}, 5);\n\
                 exports('beats', () => beats);\n"
            ),
        )],
    );
    let host = InMemoryHostApi::new();
    let mut rt = LuaScriptRuntime::new(ScriptSide::Server, LuaSandboxConfig::default());
    rt.set_node_loader(Some(Arc::new(NodeLoader { node })));
    rt.load_resource(&a, &host)
        .unwrap_or_else(|e| panic!("load a: {e}\n{}", drain(&host)));
    rt.load_resource(&b, &host)
        .unwrap_or_else(|e| panic!("load b: {e}\n{}", drain(&host)));
    let ticks = run_for(&mut rt, &host, 120);
    assert!(ticks.contains("a timer threw"), "{ticks}");

    event(&mut rt, &host, "b:look").unwrap();
    let seen = drain(&host);
    assert!(
        seen.contains("b sees undefined undefined 0 undefined"),
        "b saw a's globals, module state or prototype changes:\n{seen}"
    );

    // a's script ends its process: the server notices at once (it does not sit out the call
    // timeout on every event, stalling every resource), and b keeps running and answering.
    let t0 = Instant::now();
    let died = event(&mut rt, &host, "a:die").unwrap_err();
    let took = t0.elapsed();
    assert!(
        took < Duration::from_secs(3),
        "the server waited {took:?} on a process that exited"
    );
    assert!(died.contains("exited (code 3)"), "{died}");
    let t0 = Instant::now();
    assert!(event(&mut rt, &host, "a:die").is_err());
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "a later call waited on the dead process"
    );
    let _ = run_for(&mut rt, &host, 60);
    let before = rt.call_export("b", "beats", vec![], &host).unwrap();
    let _ = run_for(&mut rt, &host, 60);
    let after = rt.call_export("b", "beats", vec![], &host).unwrap();
    match (before, after) {
        (ScriptValue::Int(x), ScriptValue::Int(y)) => assert!(y > x, "b stopped: {x} -> {y}"),
        other => panic!("{other:?}"),
    }
    event(&mut rt, &host, "b:look").unwrap();
    assert!(
        drain(&host).contains("b sees"),
        "b stopped answering events"
    );

    // A script that exits while it loads fails the load at once (not after the load timeout).
    let c = make_resource(
        &root.join("c"),
        "c",
        &[("server/main.js", "process.exit(0);")],
    );
    let t0 = Instant::now();
    let failed = rt.load_resource(&c, &host).unwrap_err().to_string();
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    assert!(failed.contains("exited (code 0)"), "{failed}");
    event(&mut rt, &host, "b:look").unwrap();
    assert!(
        drain(&host).contains("b sees"),
        "b stopped answering events"
    );
    rt.unload_resource_with_host("a", &host).unwrap();
    rt.unload_resource_with_host("b", &host).unwrap();
    let _ = fs::remove_dir_all(&root);
}

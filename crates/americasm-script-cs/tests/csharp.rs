//! Runs the C# fixture (dotnet/tests/Fixture) as a server resource. Needs .NET 8 and the two
//! builds:
//!
//! ```text
//! dotnet build dotnet/AmericasM.Runtime -c Release -o target/dotnet
//! dotnet build dotnet/tests/Fixture -c Release -o target/dotnet-fixture
//! ```
//!
//! Without them the test is skipped, unless `AMERICASM_CS_TESTS` is set, when it fails.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use americasm_proto::PlayerId;
use americasm_resources::ResourceBundle;
use americasm_script_cs::CsLoader;
use americasm_script_lua::LuaScriptRuntime;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_scripting::{
    InMemoryHostApi, OutboundEvent, ScriptEvent, ScriptRuntime, ScriptSide, ScriptValue,
};

fn target() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
}

fn make_resource(dir: &Path, name: &str, server: &[&str], lua: &str) -> ResourceBundle {
    fs::create_dir_all(dir.join("server")).unwrap();
    let list = server
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(", ");
    fs::write(
        dir.join("resource.toml"),
        format!(
            "[resource]\nname = \"{name}\"\nversion = \"1.0.0\"\n[scripts]\nserver = [{list}]\n"
        ),
    )
    .unwrap();
    fs::write(dir.join("server/main.lua"), lua).unwrap();
    ResourceBundle::load_from_dir(dir).unwrap()
}

fn logs(host: &InMemoryHostApi, out: &mut Vec<String>) {
    out.extend(host.drain_logs().into_iter().map(|(_, line)| line));
}

#[test]
fn csharp_scripts_run_over_the_lua_api() {
    let runtime = target().join("dotnet");
    let fixture = target().join("dotnet-fixture").join("Fixture.dll");
    if !fixture.is_file()
        || !runtime
            .join(americasm_script_cs::RUNTIME_ASSEMBLY)
            .is_file()
    {
        assert!(
            std::env::var_os("AMERICASM_CS_TESTS").is_none(),
            "the C# builds are missing"
        );
        eprintln!("skipped: build the C# runtime and fixture first");
        return;
    }
    let root = std::env::temp_dir().join(format!("americasm_cs_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let bank = make_resource(
        &root.join("bank"),
        "bank",
        &["server/main.lua"],
        "exports('balance', function(p) return p * 10 end)\n\
         exports('shop', function() return exports.cs:twice(21) end)",
    );
    let cs_dir = root.join("cs");
    fs::create_dir_all(cs_dir.join("bin")).unwrap();
    fs::copy(&fixture, cs_dir.join("bin/Fixture.dll")).unwrap();
    // A library it references, loaded from beside it.
    fs::copy(
        fixture.with_file_name("FixtureLib.dll"),
        cs_dir.join("bin/FixtureLib.dll"),
    )
    .unwrap();
    let cs = make_resource(
        &cs_dir,
        "cs",
        &["server/main.lua", "bin/Fixture.dll"],
        "function MakeTimes(k) return function(x) return x * k end end\n\
         function Empty() return {} end",
    );

    let host = InMemoryHostApi::new();
    let config = LuaSandboxConfig {
        hard_budget_us: 200_000,
        ..LuaSandboxConfig::default()
    };

    // Without a loader a resource with assemblies does not start.
    let mut plain = LuaScriptRuntime::new(ScriptSide::Server, config);
    let refused = plain.load_resource(&cs, &host).unwrap_err().to_string();
    assert!(refused.contains("compiled assemblies"), "{refused}");

    let mut rt = LuaScriptRuntime::new(ScriptSide::Server, config);
    rt.set_assembly_loader(Some(Arc::new(CsLoader { dir: runtime })));
    rt.load_resource(&bank, &host).unwrap();
    rt.load_resource(&cs, &host).unwrap();
    let mut out = Vec::new();
    logs(&host, &mut out);

    let vec = ScriptValue::Map(
        [("x", 1.5), ("y", 2.0), ("z", 3.0)]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), ScriptValue::Float(v)))
            .collect(),
    );
    for (name, source, args) in [
        (
            "cs:hello",
            Some(PlayerId(7)),
            vec![ScriptValue::Str("Lucia".into()), ScriptValue::Int(1)],
        ),
        ("cs:vec", None, vec![vec]),
        ("cs:fn", None, vec![]),
        ("cs:empty", None, vec![]),
        ("cs:exports", None, vec![]),
        ("cs:throw", None, vec![]),
    ] {
        rt.dispatch_event(
            &ScriptEvent {
                name: name.to_owned(),
                source,
                args,
            },
            &host,
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        logs(&host, &mut out);
    }
    assert!(
        rt.dispatch_command(
            PlayerId(3),
            "cscmd",
            &["a".to_owned(), "b".to_owned()],
            "cscmd a b",
            &host
        )
        .unwrap()
    );
    logs(&host, &mut out);

    // A Lua resource calls the C# export.
    let twice = rt.call_export("bank", "shop", vec![], &host).unwrap();
    assert_eq!(twice, ScriptValue::Int(42));

    // Ticks: the C# tick runs, awaits a delay, then sends an event.
    let mut events = Vec::new();
    for _ in 0..5 {
        rt.tick(60, &host).unwrap();
        logs(&host, &mut out);
        events.extend(host.drain_outbound_events());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let all = out.join("\n");
    for want in [
        "hi Lucia 2 from 7",
        "vec 1.5 2 3 cs",
        "lua says 42",
        "empty 0 0",
        "bank 40 50",
        "cs:throw: InvalidOperationException: boom",
        "cmd 3 2 cscmd a b",
        "after delay",
        "lib greets cs",
    ] {
        assert!(all.contains(want), "no {want:?} in:\n{all}");
    }
    // The C# tick's TriggerEvent, its vector as a table with x, y and z.
    let ticked = events
        .iter()
        .find_map(|e| match e {
            OutboundEvent::Local { name, args, .. } if name == "cs:ticked" => Some(args),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no event from the tick in {events:?}"));
    assert_eq!(ticked[0], ScriptValue::Int(1));
    assert!(
        matches!(&ticked[1], ScriptValue::Map(m) if m.len() == 3),
        "{ticked:?}"
    );

    // Stopping the resource unloads its C#.
    rt.unload_resource("cs").unwrap();
    assert!(rt.call_export("bank", "shop", vec![], &host).is_err());
    let _ = fs::remove_dir_all(&root);
}

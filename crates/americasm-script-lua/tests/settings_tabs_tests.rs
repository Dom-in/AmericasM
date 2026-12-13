//! `AddSettingsTab` and friends: client resources' tabs on the game's settings screen.

use std::fs;
use std::path::PathBuf;

use americasm_resources::ResourceBundle;
use americasm_script_lua::LuaScriptRuntime;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_scripting::settings_tabs::{RowKind, TabOp};
use americasm_scripting::{InMemoryHostApi, ScriptRuntime, ScriptSide, ScriptValue};

fn config() -> LuaSandboxConfig {
    LuaSandboxConfig {
        warn_budget_us: 200_000,
        hard_budget_us: 2_000_000,
        ..LuaSandboxConfig::default()
    }
}

fn client_resource(name: &str, lua: &str) -> (PathBuf, ResourceBundle) {
    let dir = std::env::temp_dir().join(format!(
        "americasm_settings_tabs_{name}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(dir.join("client")).unwrap();
    fs::write(
        dir.join("resource.toml"),
        format!(
            "[resource]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[scripts]\nclient = [\"client/main.lua\"]\n"
        ),
    )
    .unwrap();
    fs::write(dir.join("client/main.lua"), lua).unwrap();
    let bundle = ResourceBundle::load_from_dir(&dir).unwrap();
    (dir, bundle)
}

const HUD_TAB: &str = r#"
AddSettingsTab("main", "HUD", {
    { title = "Display", rows = {
        { id = "speed", type = "switch", label = "Speedometer", value = true },
        { id = "units", type = "list", label = "Units", options = { "km/h", "mph" }, value = "mph" },
        { id = "size", type = "slider", label = "Size", min = 1, max = 10, value = 5 },
        { id = "reset", type = "button", label = "Reset" },
    } },
})
AddEventHandler("americasm:settingChanged", function(tab, row, value)
    print("changed " .. tab .. " " .. row .. " " .. tostring(value))
end)
RegisterNetEvent("test:read", function()
    print("read " .. tostring(GetSettingsValue("main", "speed")) .. " "
        .. tostring(GetSettingsValue("main", "units")) .. " "
        .. tostring(GetSettingsValue("main", "size")) .. " "
        .. tostring(GetSettingsValue("main", "reset")))
end)
"#;

fn logs(host: &InMemoryHostApi) -> Vec<String> {
    host.drain_logs().into_iter().map(|(_, m)| m).collect()
}

#[test]
fn a_resource_adds_a_tab_and_hears_only_its_own_changes() {
    let (_d1, hud) = client_resource("hud", HUD_TAB);
    let (_d2, other) = client_resource("other", HUD_TAB);
    let host = InMemoryHostApi::new();
    let mut rt = LuaScriptRuntime::new(ScriptSide::Client, config());
    rt.load_resource(&hud, &host).unwrap();
    rt.load_resource(&other, &host).unwrap();

    let ops = host.drain_settings_tab_ops();
    assert_eq!(ops.len(), 2);
    let (res, TabOp::Set(tab)) = &ops[0] else {
        panic!("a tab first: {ops:?}");
    };
    assert_eq!(res, "hud");
    assert_eq!((tab.id.as_str(), tab.label.as_str()), ("main", "HUD"));
    let v = |id: &str| tab.row(id).unwrap().value;
    assert_eq!(
        (v("speed"), v("units"), v("size"), v("reset")),
        (1, 1, 5, 0)
    );
    assert_eq!(
        tab.row("units").unwrap().kind,
        RowKind::List(vec!["km/h".into(), "mph".into()])
    );
    let _ = logs(&host);

    // The player's change reaches the owning resource only.
    let got = rt
        .settings_changed("hud", "main", "size", Some(8), &host)
        .unwrap();
    assert_eq!(got, Some(ScriptValue::Int(8)));
    assert_eq!(logs(&host), vec!["changed main size 8".to_owned()]);
    let got = rt
        .settings_changed("hud", "main", "speed", Some(0), &host)
        .unwrap();
    assert_eq!(got, Some(ScriptValue::Bool(false)));
    let got = rt
        .settings_changed("hud", "main", "reset", None, &host)
        .unwrap();
    assert_eq!(got, Some(ScriptValue::Bool(true)));
    assert_eq!(logs(&host).len(), 2);
    // Out of range, the same value, a button with a value, an unknown tab: nothing.
    for (tab, row, value) in [
        ("main", "size", Some(11)),
        ("main", "size", Some(8)),
        ("main", "reset", Some(1)),
        ("nope", "size", Some(2)),
    ] {
        assert_eq!(
            rt.settings_changed("hud", tab, row, value, &host).unwrap(),
            None
        );
    }
    assert!(logs(&host).is_empty());

    // The script reads what the player picked; the other resource's tab is its own.
    rt.dispatch_event(
        &americasm_scripting::ScriptEvent {
            name: "test:read".to_owned(),
            source: Some(americasm_proto::PlayerId::SERVER),
            args: vec![],
        },
        &host,
    )
    .unwrap();
    let mut read = logs(&host);
    read.sort();
    assert_eq!(read, vec!["read false 2 8 nil", "read true 2 5 nil"]);
}

#[test]
fn a_script_sets_and_removes_its_tab() {
    let (_d, hud) = client_resource(
        "hud2",
        &format!(
            "{HUD_TAB}\nSetSettingsValue(\"main\", \"units\", 1)\nSetSettingsValue(\"main\", \"units\", \"km/h\")\nSetSettingsValue(\"main\", \"speed\", false)\nRemoveSettingsTab(\"main\")\nRemoveSettingsTab(\"main\")\nprint(tostring(GetSettingsValue(\"main\", \"units\")))\n"
        ),
    );
    let host = InMemoryHostApi::new();
    let mut rt = LuaScriptRuntime::new(ScriptSide::Client, config());
    rt.load_resource(&hud, &host).unwrap();
    let ops: Vec<TabOp> = host
        .drain_settings_tab_ops()
        .into_iter()
        .map(|(_, op)| op)
        .collect();
    assert!(matches!(ops[0], TabOp::Set(_)));
    assert_eq!(
        ops[1..],
        [
            TabOp::Value {
                tab: "main".into(),
                row: "units".into(),
                value: 0
            },
            TabOp::Value {
                tab: "main".into(),
                row: "speed".into(),
                value: 0
            },
            TabOp::Remove { tab: "main".into() },
        ]
    );
    assert_eq!(logs(&host), vec!["nil".to_owned()]);
    // A tab that is gone hears nothing.
    assert_eq!(
        rt.settings_changed("hud2", "main", "units", Some(1), &host)
            .unwrap(),
        None
    );
}

#[test]
fn bad_tabs_are_refused_and_tabs_go_with_their_resource() {
    let bad = [
        r#"AddSettingsTab("has space", "T", { { rows = { { id = "a", type = "button" } } } })"#,
        r#"AddSettingsTab("t", "", { { rows = { { id = "a", type = "button" } } } })"#,
        r#"AddSettingsTab("t", "T", {})"#,
        r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "dial" } } } })"#,
        r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "button" }, { id = "a", type = "button" } } } })"#,
        r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "list", options = {} } } } })"#,
        r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "slider", min = 5, max = 5 } } } })"#,
        r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "slider", max = 5, value = 6 } } } })"#,
        r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "switch", value = 1 } } } })"#,
    ];
    let lua: String = bad
        .iter()
        .map(|b| format!("print(tostring(pcall(function() {b} end)))\n"))
        .chain(std::iter::once(
            "for i = 1, 5 do print(tostring(pcall(function() AddSettingsTab(\"t\" .. i, \"T\", { { rows = { { id = \"a\", type = \"button\" } } } }) end))) end\n"
                .to_owned(),
        ))
        .collect();
    let (_d, res) = client_resource("bad", &lua);
    let host = InMemoryHostApi::new();
    let mut rt = LuaScriptRuntime::new(ScriptSide::Client, config());
    rt.load_resource(&res, &host).unwrap();
    let got = logs(&host);
    assert_eq!(got.len(), bad.len() + 5);
    assert!(got[..bad.len()].iter().all(|l| l == "false"), "{got:?}");
    // At most four tabs a resource.
    assert_eq!(got[bad.len()..], ["true", "true", "true", "true", "false"]);
    assert_eq!(host.drain_settings_tab_ops().len(), 4);
    rt.unload_resource_with_host("bad", &host).unwrap();
    assert_eq!(
        rt.settings_changed("bad", "t1", "a", None, &host).unwrap(),
        None
    );
}

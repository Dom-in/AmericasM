//! Client `GetScreenEffects`, `StopScreenEffect` and `SetGameDeathScreenEnabled`.

use std::fs;
use std::sync::{Arc, Mutex};

use americasm_proto::{BagTarget, BagValue, PlayerId};
use americasm_resources::ResourceBundle;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_script_lua::{LuaScriptRuntime, ScreenEffectHost, ScreenEffectInfo};
use americasm_scripting::{InMemoryHostApi, ScriptEvent, ScriptHostApi, ScriptRuntime, ScriptSide};

/// A host with two effects; it records the stops and the death-look switch.
#[derive(Default)]
struct FakeEffects {
    stops: Mutex<Vec<(u32, Option<u32>)>>,
    wanted: Mutex<Option<bool>>,
}

impl ScreenEffectHost for FakeEffects {
    fn running(&self) -> Option<Vec<ScreenEffectInfo>> {
        Some(vec![
            ScreenEffectInfo {
                hash: 0x2772_8287,
                group: 0,
                strength: 0.5,
                stopping: false,
            },
            ScreenEffectInfo {
                hash: 0x3608_7935,
                group: 0xc,
                strength: 1.0,
                stopping: true,
            },
        ])
    }

    fn stop(&self, hash: u32, group: Option<u32>) -> usize {
        self.stops.lock().unwrap().push((hash, group));
        1
    }

    fn set_death_look_wanted(&self, wanted: bool) {
        *self.wanted.lock().unwrap() = Some(wanted);
    }
}

#[test]
fn screen_effects_are_listed_and_stopped_through_the_host() {
    let dir = std::env::temp_dir().join(format!(
        "cta_lua_screen_fx_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let res_dir = dir.join("fx");
    fs::create_dir_all(res_dir.join("client")).unwrap();
    fs::write(
        res_dir.join("resource.toml"),
        "[resource]\nname = \"fx\"\nversion = \"1.0.0\"\n\n[scripts]\nclient = [\"client/main.lua\"]\n",
    )
    .unwrap();
    fs::write(
        res_dir.join("client/main.lua"),
        r#"
RegisterNetEvent("test:fx", function()
    local list = GetScreenEffects()
    GlobalState.fx_nil = list == nil
    if list then
        GlobalState.fx_n = #list
        GlobalState.fx_hash = list[1].hash
        GlobalState.fx_group = list[2].group
        GlobalState.fx_strength = list[1].strength
        GlobalState.fx_stopping = list[2].stopping
    end
    GlobalState.fx_stopped = StopScreenEffect(0x27728287)
    GlobalState.fx_stopped_g = StopScreenEffect("0x36087935", 12)
    GlobalState.fx_bad = StopScreenEffect(0x1111, -1)
    StopScreenEffect("Player_HealthLowCritical")
    SetGameDeathScreenEnabled(true)
end)
"#,
    )
    .unwrap();

    let bundle = ResourceBundle::load_from_dir(&res_dir).unwrap();
    let host = InMemoryHostApi::new();
    let mut rt = LuaScriptRuntime::new(
        ScriptSide::Client,
        LuaSandboxConfig {
            hard_budget_us: 200_000,
            ..LuaSandboxConfig::default()
        },
    );
    rt.load_resource(&bundle, &host).unwrap();
    let run = |rt: &mut LuaScriptRuntime| {
        rt.dispatch_event(
            &ScriptEvent {
                name: "test:fx".to_owned(),
                source: Some(PlayerId::SERVER),
                args: vec![],
            },
            &host,
        )
        .unwrap();
    };
    let bag = |key: &str| host.get_state_bag(BagTarget::Global, key);

    // No host (server side, or patterns missing): nil and nothing stopped.
    run(&mut rt);
    assert_eq!(bag("fx_nil"), Some(BagValue::Bool(true)));
    assert_eq!(bag("fx_stopped"), Some(BagValue::Int(0)));

    let fx = Arc::new(FakeEffects::default());
    rt.set_screen_effect_host(Some(fx.clone()));
    run(&mut rt);
    assert_eq!(bag("fx_nil"), Some(BagValue::Bool(false)));
    assert_eq!(bag("fx_n"), Some(BagValue::Int(2)));
    assert_eq!(bag("fx_hash"), Some(BagValue::Int(0x2772_8287)));
    assert_eq!(bag("fx_group"), Some(BagValue::Int(0xc)));
    assert_eq!(bag("fx_strength"), Some(BagValue::Float(0.5)));
    assert_eq!(bag("fx_stopping"), Some(BagValue::Bool(true)));
    assert_eq!(bag("fx_stopped"), Some(BagValue::Int(1)));
    assert_eq!(bag("fx_stopped_g"), Some(BagValue::Int(1)));
    assert_eq!(bag("fx_bad"), Some(BagValue::Int(0)));
    assert_eq!(
        *fx.stops.lock().unwrap(),
        [
            (0x2772_8287, None),
            (0x3608_7935, Some(12)),
            (0x27b8_6be7, None)
        ]
    );
    assert_eq!(*fx.wanted.lock().unwrap(), Some(true));

    let _ = fs::remove_dir_all(&dir);
}

//! Per-frame drawing through a loaded client resource: the `americasm-draw-demo` resource's
//! `/drawdemo` command, with the player's position stubbed.

use std::fs;
use std::sync::Arc;

use americasm_proto::PlayerId;
use americasm_resources::ResourceBundle;
use americasm_script_lua::LuaScriptRuntime;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_scripting::draw::{DrawHost, DrawItem};
use americasm_scripting::{InMemoryHostApi, ScriptRuntime, ScriptSide};

/// Points with `y > 0` are in front of the camera; `x` and `z` map straight onto the screen.
struct FakeScreen;
impl DrawHost for FakeScreen {
    fn world_to_screen(&self, w: [f32; 3]) -> Option<(f32, f32)> {
        (w[1] > 0.0).then_some((w[0], w[2]))
    }
    fn screen_resolution(&self) -> (u32, u32) {
        (2560, 1440)
    }
}

const STUBS: &str = r#"
function GetPlayerCoords() return 0.5, 5.0, -0.7 end
function GetLocalPlayerServerId() return 7 end
"#;

#[test]
fn drawdemo_draws_hud_text_boxes_and_3d_text_each_tick() {
    let dir = std::env::temp_dir().join(format!(
        "americasm_lua_draw_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let res_dir = dir.join("draw");
    fs::create_dir_all(res_dir.join("client")).unwrap();
    fs::write(
        res_dir.join("resource.toml"),
        "[resource]\nname = \"draw\"\nversion = \"1.0.0\"\n\n[scripts]\nclient = [\"client/stubs.lua\", \"client/client.lua\"]\n",
    )
    .unwrap();
    fs::write(res_dir.join("client/stubs.lua"), STUBS).unwrap();
    fs::write(
        res_dir.join("client/client.lua"),
        include_str!("../../../resources/americasm-draw-demo/client/main.lua"),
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
    rt.set_draw_host(Some(Arc::new(FakeScreen)));
    rt.load_resource(&bundle, &host).unwrap();
    assert!(
        rt.dispatch_command(PlayerId::SERVER, "drawdemo", &[], "drawdemo", &host)
            .unwrap()
    );
    let _ = rt.take_draw_frame();

    for _ in 0..3 {
        rt.tick(50, &host).unwrap();
        let frame = rt.take_draw_frame();
        let texts: Vec<String> = frame
            .items
            .iter()
            .filter_map(|i| match i {
                DrawItem::Text { lines, .. } => Some(
                    lines
                        .iter()
                        .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
                        .collect::<Vec<_>>()
                        .join("|"),
                ),
                DrawItem::Rect { .. } => None,
            })
            .collect();
        let rects = frame.items.len() - texts.len();
        assert_eq!(rects, 2, "HUD box and 3D text box: {texts:?}");
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert_eq!(
            texts[0], "AmericasM draw demo red blue|second line",
            "colour codes and ~n~"
        );
        assert!(
            texts[1].starts_with("Player 7, ") && texts[1].ends_with(" seconds left"),
            "text entry template: {}",
            texts[1]
        );
        assert!(texts[2].starts_with("3D text "), "{}", texts[2]);
        assert_eq!(texts[3], "draw origin");
        // The 3D text, its box and the draw-origin label follow world points.
        let anchored = frame.items.iter().filter(|i| i.anchor().is_some()).count();
        assert_eq!(anchored, 3);
        assert!(frame.anchored);
    }

    let _ = fs::remove_dir_all(&dir);
}

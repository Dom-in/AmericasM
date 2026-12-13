use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use americasm_proto::{BagTarget, BagValue, PlayerId, ShopKind, ShopZone};
use americasm_resources::ResourceCatalog;
use americasm_script_lua::LuaScriptRuntime;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_scripting::{
    DbBridge, DbRow, DbValue, InMemoryHostApi, OutboundEvent, ScriptError, ScriptEvent,
    ScriptHostApi, ScriptRuntime, ScriptSide, ScriptValue, ServerWorldOp,
};

fn roomy_config() -> LuaSandboxConfig {
    LuaSandboxConfig {
        hard_budget_us: 200_000,
        ..LuaSandboxConfig::default()
    }
}

fn repo_resources_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("resources")
}

fn load_resources(
    names: &[&str],
    side: ScriptSide,
    host: &InMemoryHostApi,
) -> (ResourceCatalog, LuaScriptRuntime) {
    let mut catalog = ResourceCatalog::new(repo_resources_dir());
    let (_, errors) = catalog.refresh();
    assert!(errors.is_empty(), "resource parse errors: {errors:?}");

    let mut rt = LuaScriptRuntime::new(side, roomy_config());
    for &name in names {
        let bundles = catalog
            .start_with_deps(name)
            .unwrap_or_else(|e| panic!("failed to start '{name}': {e}"));
        for bundle in bundles {
            host.register_resource_capabilities(
                bundle.name(),
                bundle.manifest.resource.api_version,
                bundle.manifest.capabilities,
            );
            rt.load_resource(&bundle, host)
                .unwrap_or_else(|e| panic!("failed to load '{}': {e}", bundle.name()));
            rt.dispatch_event(
                &ScriptEvent {
                    name: "onResourceStart".to_owned(),
                    source: None,
                    args: vec![ScriptValue::Str(bundle.name().to_owned())],
                },
                host,
            )
            .unwrap_or_else(|e| panic!("onResourceStart failed for '{}': {e}", bundle.name()));
        }
    }
    (catalog, rt)
}

#[derive(Default)]
struct StubDbBridge;

impl DbBridge for StubDbBridge {
    fn query(
        &self,
        _resource: &str,
        _sql: &str,
        _params: &[DbValue],
    ) -> Result<Vec<DbRow>, String> {
        Ok(vec![vec![("1".to_owned(), DbValue::Int(1))]])
    }

    fn execute(&self, _resource: &str, _sql: &str, _params: &[DbValue]) -> Result<u64, String> {
        Ok(1)
    }
}

#[test]
fn res_key_01_and_03_no_duplicate_shop_e_or_dead_chat_t_keybinds() {
    let host = InMemoryHostApi::new();
    let (_, mut client_rt) = load_resources(
        &["americasm-lib", "americasm-shops", "americasm-core-ui"],
        ScriptSide::Client,
        &host,
    );

    let mappings = host.key_mappings();
    assert!(
        mappings
            .iter()
            .any(|m| m.resource == "americasm-lib" && m.command == "+cta_lib_interact"),
        "americasm-lib must remain the sole owner of +cta_lib_interact"
    );
    assert!(
        !mappings
            .iter()
            .any(|m| m.resource == "americasm-shops" || m.command == "+cta_shop_interact"),
        "RES-KEY-01 regression: americasm-shops must not register duplicate E keybind: {mappings:?}"
    );
    assert!(
        !mappings
            .iter()
            .any(|m| m.resource == "americasm-core-ui" && m.command == "+cta_chat"),
        "RES-KEY-03 regression: americasm-core-ui must not register dead duplicate T keybind: {mappings:?}"
    );

    // Pressing E via +cta_lib_interact anywhere outside shops must never fire cta:shops:open.
    let _ = host.drain_outbound_events();
    let _ = client_rt.dispatch_command(
        PlayerId(1),
        "+cta_lib_interact",
        &[],
        "+cta_lib_interact",
        &host,
    );
    let evs = host.drain_outbound_events();
    assert!(
        !evs.iter()
            .any(|e| matches!(e, OutboundEvent::Server { name, .. } if name == "cta:shops:open")),
        "pressing E outside shops must not trigger cta:shops:open: {evs:?}"
    );
}

#[test]
fn ww04_core_nui_manifests_declare_streamer_mode_privacy() {
    let dir = repo_resources_dir();
    let expected = [
        ("americasm-core-ui", r#"privacy = "sensitive""#),
        ("americasm-lib", r#"privacy = "safe""#),
        ("americasm-loadingscreen", r#"privacy = "safe""#),
        ("americasm-welcome", r#"privacy = "safe""#),
    ];
    for (res, needle) in expected {
        let toml_path = dir.join(res).join("resource.toml");
        let text = std::fs::read_to_string(&toml_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", toml_path.display()));
        assert!(
            text.contains(needle),
            "resource '{res}' must declare `{needle}` under [nui]"
        );
    }
}

#[test]
fn res_perf_02_resmon_stops_idle_c2s_spam_and_resets_window_counters() {
    let host = InMemoryHostApi::new();
    let (_, mut client_rt) = load_resources(&["americasm-resmon"], ScriptSide::Client, &host);

    // 1. Overlay hidden + sampling off: even 3 seconds of ticks must emit ZERO C2S samples.
    let _ = host.drain_outbound_events();
    for _ in 0..6 {
        client_rt.tick(500, &host).expect("idle resmon tick");
    }
    let idle_evs = host.drain_outbound_events();
    assert!(
        !idle_evs.iter().any(
            |e| matches!(e, OutboundEvent::Server { name, .. } if name == "resmon:client_sample")
        ),
        "RES-PERF-02 regression: idle client must not send resmon:client_sample: {idle_evs:?}"
    );

    // 2. Boot hitch (150 ms) in window 1 must be cleared after window 2 (10 ms ticks).
    client_rt.tick(150, &host).expect("spike tick");
    client_rt.tick(1900, &host).expect("close spike window");
    for _ in 0..200 {
        client_rt.tick(10, &host).expect("steady 10ms tick");
    }
    let ScriptValue::Map(telem) = client_rt
        .call_export("americasm-resmon", "GetClientTelemetry", vec![], &host)
        .expect("GetClientTelemetry")
    else {
        panic!("expected telemetry map");
    };
    let peak_ms = match telem.get("clientTickPeakMs") {
        Some(ScriptValue::Float(v)) => *v,
        Some(ScriptValue::Int(v)) => *v as f64,
        other => panic!("unexpected peak value: {other:?}"),
    };
    assert!(
        peak_ms <= 11.0,
        "RES-PERF-02 regression: window peak stayed stuck at old boot hitch ({peak_ms} ms)"
    );

    // 3. Opening overlay enables 0.5 Hz windowed C2S samples; closing stops them again.
    client_rt
        .dispatch_event(
            &ScriptEvent {
                name: "cta:resmon:toggle".to_owned(),
                source: Some(PlayerId(0)),
                args: vec![ScriptValue::Null],
            },
            &host,
        )
        .expect("open resmon");
    let _ = host.drain_outbound_events();
    for _ in 0..4 {
        client_rt.tick(550, &host).expect("active resmon tick");
    }
    let active_samples: Vec<_> = host
        .drain_outbound_events()
        .into_iter()
        .filter(|e| matches!(e, OutboundEvent::Server { name, .. } if name == "resmon:client_sample"))
        .collect();
    assert_eq!(
        active_samples.len(),
        1,
        "expected exactly one windowed client_sample while overlay is open: {active_samples:?}"
    );

    // Close overlay -> back to zero C2S traffic.
    client_rt
        .dispatch_event(
            &ScriptEvent {
                name: "cta:resmon:toggle".to_owned(),
                source: Some(PlayerId(0)),
                args: vec![ScriptValue::Null],
            },
            &host,
        )
        .expect("close resmon");
    let _ = host.drain_outbound_events();
    for _ in 0..6 {
        client_rt.tick(500, &host).expect("post-close resmon tick");
    }
    let closed_evs = host.drain_outbound_events();
    assert!(
        !closed_evs.iter().any(
            |e| matches!(e, OutboundEvent::Server { name, .. } if name == "resmon:client_sample")
        ),
        "closing resmon must stop C2S sample traffic: {closed_evs:?}"
    );
}

#[test]
fn res_bug_01_welcome_deduplicates_poll_chains_and_throttles_spam() {
    let host = InMemoryHostApi::new();
    let (_, mut server_rt) = load_resources(
        &["americasm-character-creator", "americasm-welcome"],
        ScriptSide::Server,
        &host,
    );

    let p5 = PlayerId(5);
    host.set_player_identifier(p5, "cta:55555555555555555555555555555555".to_owned());
    server_rt.sync_player_identifiers([(p5, "cta:55555555555555555555555555555555".to_owned())].into());

    // Player joins while character:appearance is not set yet -> enters poll chain.
    // playerJoining is a server-originated lifecycle event (`source: None`).
    server_rt
        .dispatch_event(
            &ScriptEvent {
                name: "playerJoining".to_owned(),
                source: None,
                args: vec![ScriptValue::Int(5)],
            },
            &host,
        )
        .expect("playerJoining");

    // Client also fires americasm:welcome:ready repeatedly (both normal startup + spam attempt).
    for _ in 0..10 {
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "americasm:welcome:ready".to_owned(),
                    source: Some(p5),
                    args: vec![],
                },
                &host,
            )
            .expect("welcome:ready");
    }

    // Character finishes creator -> appearance bag becomes present.
    let appearance = r#"{"first":"Alex","last":"Rivera","model":"mp_m_freemode_01"}"#.to_owned();
    host.set_state_bag(
        "americasm-character-creator",
        BagTarget::Player(p5),
        "character:appearance",
        BagValue::Str(appearance.clone()),
        true,
    )
    .expect("set appearance");
    server_rt.sync_host_cache(
        HashMap::new(),
        vec![(
            BagTarget::Player(p5),
            "character:appearance".to_owned(),
            BagValue::Str(appearance),
        )],
    );
    let _ = host.drain_outbound_events();
    for _ in 0..16 {
        server_rt.tick(500, &host).expect("welcome poll tick");
    }

    let show_count = host
        .drain_outbound_events()
        .into_iter()
        .filter(|e| matches!(e, OutboundEvent::Client { name, .. } if name == "americasm:welcome:show"))
        .count();
    assert_eq!(
        show_count, 1,
        "RES-BUG-01 regression: duplicate poll chains fired americasm:welcome:show {show_count} times instead of 1"
    );

    // Spamming /welcome (americasm:welcome:request) must be throttled at burst=2.
    let _ = host.drain_outbound_events();
    for _ in 0..8 {
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "americasm:welcome:request".to_owned(),
                    source: Some(p5),
                    args: vec![],
                },
                &host,
            )
            .expect("welcome:request");
    }
    let req_shows = host
        .drain_outbound_events()
        .into_iter()
        .filter(|e| matches!(e, OutboundEvent::Client { name, .. } if name == "americasm:welcome:show"))
        .count();
    assert!(
        req_shows <= 2,
        "RES-BUG-01 regression: americasm:welcome:request spam was not throttled ({req_shows} > 2)"
    );
}

#[test]
fn res_bug_03_admin_menu_throttles_actions_and_syncs_server_coords_on_tpwp() {
    let host = InMemoryHostApi::new();
    let (_, mut server_rt) = load_resources(
        &["americasm-permissions", "americasm-admin-menu"],
        ScriptSide::Server,
        &host,
    );

    let admin = PlayerId(1);
    let spammer = PlayerId(2);
    host.set_player_identifier(admin, "cta:11111111111111111111111111111111".to_owned());
    host.set_player_identifier(spammer, "cta:22222222222222222222222222222222".to_owned());
    server_rt
        .call_export(
            "americasm-permissions",
            "SetGroup",
            vec![ScriptValue::Int(1), ScriptValue::Str("admin".to_owned())],
            &host,
        )
        .expect("SetGroup admin");

    // 1. Spammer firing cta:adminmenu:action 20 times must be throttled to <= burst 8 audit entries.
    for _ in 0..20 {
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "cta:adminmenu:action".to_owned(),
                    source: Some(spammer),
                    args: vec![ScriptValue::Str("noclip".to_owned()), ScriptValue::Array(vec![])],
                },
                &host,
            )
            .expect("spam adminmenu:action");
    }
    let ScriptValue::Array(audit) = server_rt
        .call_export("americasm-admin-menu", "GetAuditLog", vec![], &host)
        .expect("GetAuditLog")
    else {
        panic!("expected audit array");
    };
    assert!(
        audit.len() <= 8,
        "RES-BUG-03 regression: unthrottled cta:adminmenu:action appended {} audit rows (expected <= 8)",
        audit.len()
    );

    // 2. Admin tpwp must issue server-authoritative TeleportPlayer (SetPlayerCoords) AND client event.
    let _ = host.drain_world_ops();
    let _ = host.drain_outbound_events();
    server_rt
        .dispatch_event(
            &ScriptEvent {
                name: "cta:adminmenu:action".to_owned(),
                source: Some(admin),
                args: vec![
                    ScriptValue::Str("tpwp".to_owned()),
                    ScriptValue::Array(vec![
                        ScriptValue::Float(100.5),
                        ScriptValue::Float(-200.25),
                        ScriptValue::Float(35.0),
                    ]),
                ],
            },
            &host,
        )
        .expect("admin tpwp");

    let ops = host.drain_world_ops();
    assert!(
        ops.iter().any(|op| matches!(
            op,
            ServerWorldOp::TeleportPlayer { target_id, pos, .. }
                if *target_id == admin
                    && (pos[0] - 100.5).abs() < 0.01
                    && (pos[1] - (-200.25)).abs() < 0.01
                    && (pos[2] - 35.0).abs() < 0.01
        )),
        "RES-BUG-03 regression: admin tpwp did not call SetPlayerCoords server-side: {ops:?}"
    );
    let evs = host.drain_outbound_events();
    assert!(
        evs.iter().any(|e| matches!(
            e,
            OutboundEvent::Client { name, .. } if name == "cta:adminmenu:teleport"
        )),
        "admin tpwp must still emit cta:adminmenu:teleport: {evs:?}"
    );
}

#[test]
fn res_bug_04_shops_jobs_creator_rpc_and_events_are_throttled() {
    let host = InMemoryHostApi::new();
    host.set_shop_zones(vec![ShopZone {
        id: "test_shop".to_owned(),
        name: "Test Shop".to_owned(),
        kind: ShopKind::Clothing,
        pos: [0.0, 0.0, 10.0],
        radius: 10.0,
    }]);
    let (_, mut server_rt) = load_resources(
        &[
            "americasm-shops",
            "americasm-jobs-starter",
            "americasm-character-creator",
        ],
        ScriptSide::Server,
        &host,
    );

    let p1 = PlayerId(1);
    host.set_player_identifier(p1, "cta:11111111111111111111111111111111".to_owned());
    let mut coords = BTreeMap::new();
    coords.insert(p1, [0.0_f32, 0.0, 10.0]);
    host.set_player_snapshot(coords.clone());
    server_rt.sync_host_cache(coords.into_iter().collect(), std::iter::empty());

    // 1. cta:shops:open throttled at burst=5
    let _ = host.drain_outbound_events();
    for _ in 0..10 {
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "cta:shops:open".to_owned(),
                    source: Some(p1),
                    args: vec![],
                },
                &host,
            )
            .expect("cta:shops:open");
    }
    let open_replies = host
        .drain_outbound_events()
        .into_iter()
        .filter(|e| matches!(e, OutboundEvent::Client { name, .. } if name == "cta:shops:openResult"))
        .count();
    assert!(
        open_replies <= 5,
        "RES-BUG-04 regression: cta:shops:open was not throttled ({open_replies} > 5)"
    );

    // 2. americasm:shops:buy RPC throttled at burst=5
    let mut throttled_buy = false;
    for req_id in 1..=8u32 {
        let (_, val) = server_rt
            .dispatch_server_callback(
                p1,
                req_id,
                "americasm:shops:buy",
                vec![ScriptValue::Str("item_water".to_owned()), ScriptValue::Int(1)],
                &host,
            )
            .expect("shops:buy rpc");
        if let ScriptValue::Map(m) = val
            && matches!(m.get("message"), Some(ScriptValue::Str(s)) if s.contains("Slow down"))
        {
            throttled_buy = true;
            break;
        }
    }
    assert!(
        throttled_buy,
        "RES-BUG-04 regression: americasm:shops:buy RPC was not throttled"
    );

    // 3. americasm:creator:submit RPC throttled at burst=3
    let mut throttled_creator = false;
    for req_id in 10..=16u32 {
        let (_, val) = server_rt
            .dispatch_server_callback(
                p1,
                req_id,
                "americasm:creator:submit",
                vec![
                    ScriptValue::Str("Sam".to_owned()),
                    ScriptValue::Str("Morgan".to_owned()),
                    ScriptValue::Str("mp_m_freemode_01".to_owned()),
                ],
                &host,
            )
            .expect("creator:submit rpc");
        if let ScriptValue::Map(m) = val
            && matches!(m.get("message"), Some(ScriptValue::Str(s)) if s.contains("Slow down"))
        {
            throttled_creator = true;
            break;
        }
    }
    assert!(
        throttled_creator,
        "RES-BUG-04 regression: americasm:creator:submit RPC was not throttled"
    );

    // 4. americasm:jobs:select RPC throttled at burst=4
    let mut throttled_jobs = false;
    for req_id in 20..=27u32 {
        let (_, val) = server_rt
            .dispatch_server_callback(
                p1,
                req_id,
                "americasm:jobs:select",
                vec![ScriptValue::Str("delivery".to_owned())],
                &host,
            )
            .expect("jobs:select rpc");
        if let ScriptValue::Map(m) = val
            && matches!(m.get("error"), Some(ScriptValue::Str(s)) if s.contains("Slow down"))
        {
            throttled_jobs = true;
            break;
        }
    }
    assert!(
        throttled_jobs,
        "RES-BUG-04 regression: americasm:jobs:select RPC was not throttled"
    );
}

#[test]
fn res_sec_01_and_02_fixtures_restricted_and_freeroam_welcome_hardened() {
    let host = InMemoryHostApi::new();
    let db = Arc::new(StubDbBridge);
    host.set_db_bridge(Some(Arc::clone(&db) as Arc<dyn DbBridge>));
    let (_, mut server_rt) = load_resources(
        &[
            "fivem-check",
            "fivem-check2",
            "fx-sample",
            "americasm-freeroam-template",
        ],
        ScriptSide::Server,
        &host,
    );
    server_rt.set_db_bridge(Some(db));

    // 1. fivem-check (/fivemcheck) and fivem-check2 (/mysqlcheck) must be restricted=true.
    let cmds = host.commands();
    for (res, cmd_name) in [("fivem-check", "fivemcheck"), ("fivem-check2", "mysqlcheck")] {
        let found = cmds
            .iter()
            .find(|c| c.resource == res && c.name == cmd_name)
            .unwrap_or_else(|| panic!("missing command /{cmd_name} in {res}"));
        assert!(
            found.restricted,
            "RES-SEC-01 regression: /{cmd_name} in {res} must be restricted=true"
        );
        assert!(
            matches!(
                server_rt.dispatch_command(PlayerId(9), cmd_name, &[], cmd_name, &host),
                Err(ScriptError::PermissionDenied(_))
            ),
            "non-admin must be denied /{cmd_name}"
        );
    }

    // 2. fx-sample (fxsample:ping) rate-limits at 1 Hz (blocking 4 of 5 burst calls before MySQL)
    // and cleans up lastPingAtMs on playerDropped.
    let _ = host.drain_logs();
    let long_payload = "A".repeat(256);
    for _ in 0..5 {
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "fxsample:ping".to_owned(),
                    source: Some(PlayerId(9)),
                    args: vec![ScriptValue::Str(long_payload.clone())],
                },
                &host,
            )
            .expect("fxsample:ping");
    }
    for _ in 0..4 {
        server_rt.tick(50, &host).expect("fxsample db callback tick");
    }
    let fx_logs_burst: Vec<_> = host
        .drain_logs()
        .into_iter()
        .filter(|(res, _)| res == "fx-sample")
        .collect();
    assert_eq!(
        fx_logs_burst.len(),
        1,
        "RES-SEC-01 regression: fxsample:ping burst must execute at most once per cooldown: {fx_logs_burst:?}"
    );
    // Evicting player 9 on playerDropped resets their cooldown entry cleanly.
    server_rt
        .dispatch_event(
            &ScriptEvent {
                name: "playerDropped".to_owned(),
                source: None,
                args: vec![ScriptValue::Int(9)],
            },
            &host,
        )
        .expect("playerDropped");
    server_rt
        .dispatch_event(
            &ScriptEvent {
                name: "fxsample:ping".to_owned(),
                source: Some(PlayerId(9)),
                args: vec![ScriptValue::Str("short".to_owned())],
            },
            &host,
        )
        .expect("fxsample:ping post-drop");
    for _ in 0..4 {
        server_rt.tick(50, &host).expect("fxsample post-drop tick");
    }
    let fx_logs_after_drop: Vec<_> = host
        .drain_logs()
        .into_iter()
        .filter(|(res, _)| res == "fx-sample")
        .collect();
    assert_eq!(
        fx_logs_after_drop.len(),
        1,
        "playerDropped must evict fx-sample cooldown state: {fx_logs_after_drop:?}"
    );

    // 3. americasm-freeroam-template ignores client-supplied playerName and throttles burst <= 2.
    let _ = host.drain_outbound_events();
    for _ in 0..6 {
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "freeroam:requestWelcome".to_owned(),
                    source: Some(PlayerId(7)),
                    args: vec![ScriptValue::Str("SPOOFED_CLIENT_INJECTION".to_owned())],
                },
                &host,
            )
            .expect("freeroam:requestWelcome");
    }
    let welcomes: Vec<String> = host
        .drain_outbound_events()
        .into_iter()
        .filter_map(|e| match e {
            OutboundEvent::Client { name, args, .. } if name == "freeroam:welcome" => {
                args.into_iter().next().and_then(|v| match v {
                    ScriptValue::Str(s) => Some(s),
                    _ => None,
                })
            }
            _ => None,
        })
        .collect();
    assert!(
        !welcomes.is_empty() && welcomes.len() <= 2,
        "RES-SEC-02 regression: freeroam:requestWelcome burst should be 1..=2, got {}",
        welcomes.len()
    );
    assert!(
        welcomes
            .iter()
            .all(|msg| !msg.contains("SPOOFED_CLIENT_INJECTION")),
        "RES-SEC-02 regression: freeroam:requestWelcome reflected client-supplied playerName: {welcomes:?}"
    );
}

#[test]
fn res_perf_01_vehicles_idle_ticks_and_revision_driven_prune() {
    let host = InMemoryHostApi::new();
    let (_, mut server_rt) = load_resources(&["americasm-vehicles"], ScriptSide::Server, &host);

    let p1 = PlayerId(1);
    host.set_player_identifier(p1, "cta:11111111111111111111111111111111".to_owned());
    server_rt.sync_player_identifiers([(p1, "cta:11111111111111111111111111111111".to_owned())].into());
    let mut coords = BTreeMap::new();
    coords.insert(p1, [10.0_f32, 20.0, 5.0]);
    host.set_player_snapshot(coords.clone());
    server_rt.sync_host_cache(coords.into_iter().collect(), std::iter::empty());

    assert!(
        server_rt
            .dispatch_command(p1, "veh", &["sultan".to_owned()], "/veh sultan", &host)
            .expect("/veh")
    );
    let ops = host.drain_world_ops();
    let (net_id, pos) = ops
        .into_iter()
        .find_map(|op| match op {
            ServerWorldOp::SpawnServerVehicle { net_id, pos, .. } => Some((net_id, pos)),
            _ => None,
        })
        .expect("spawn op");

    server_rt.track_spawned_vehicle("americasm-vehicles", net_id, pos, 0);
    // First tick sees the new revision and marks seenLive = true.
    server_rt.tick(33, &host).expect("initial live tick");
    // 15 idle ticks (< 1000ms total) with unchanged revision keep vehicle active cleanly.
    for _ in 0..15 {
        server_rt.tick(33, &host).expect("idle vehicle tick");
    }
    assert_eq!(
        server_rt
            .call_export("americasm-vehicles", "getActiveVehicleCount", vec![], &host)
            .expect("count"),
        ScriptValue::Int(1)
    );

    // Server removes vehicle -> revision bumps -> single 33ms tick prunes immediately.
    server_rt.sync_spawned_vehicles(|_| None);
    server_rt.tick(33, &host).expect("prune tick");
    assert_eq!(
        server_rt
            .call_export("americasm-vehicles", "getActiveVehicleCount", vec![], &host)
            .expect("count after prune"),
        ScriptValue::Int(0)
    );
}

#[test]
fn res_perf_03_death_respawn_1hz_bleedout_and_idle_ticks() {
    let host = InMemoryHostApi::new();
    let (_, mut server_rt) = load_resources(&["americasm-death-respawn"], ScriptSide::Server, &host);

    // Idle ticks with 0 downed players execute cleanly with zero errors.
    for _ in 0..10 {
        server_rt.tick(33, &host).expect("idle death tick");
    }

    // Mark player downed and verify state & ticks remain healthy.
    let p1 = PlayerId(1);
    let res = server_rt
        .call_export(
            "americasm-death-respawn",
            "MarkDowned",
            vec![
                ScriptValue::Int(1),
                ScriptValue::Float(0.0),
                ScriptValue::Float(0.0),
                ScriptValue::Float(10.0),
            ],
            &host,
        )
        .expect("MarkDowned");
    assert!(matches!(res, ScriptValue::Map(_)));
    for _ in 0..5 {
        server_rt.tick(33, &host).expect("downed tick");
    }
    assert_eq!(
        server_rt
            .call_export("americasm-death-respawn", "IsDowned", vec![ScriptValue::Int(1)], &host)
            .expect("IsDowned"),
        ScriptValue::Bool(true)
    );
    let _ = server_rt
        .call_export(
            "americasm-death-respawn",
            "RespawnPlayer",
            vec![ScriptValue::Int(1), ScriptValue::Bool(true)],
            &host,
        )
        .expect("RespawnPlayer");
    assert_eq!(
        server_rt
            .call_export("americasm-death-respawn", "IsDowned", vec![ScriptValue::Int(p1.0 as i64)], &host)
            .expect("IsDowned after respawn"),
        ScriptValue::Bool(false)
    );
}

#[test]
fn p0_5_welcome_128_player_burst_join_never_hits_thread_cap_and_delivers_all() {
    let host = InMemoryHostApi::new();
    let (_, mut server_rt) = load_resources(
        &["americasm-character-creator", "americasm-welcome"],
        ScriptSide::Server,
        &host,
    );

    const PLAYER_COUNT: u16 = 128;
    let mut idents = HashMap::new();
    for id in 1..=PLAYER_COUNT {
        let pid = PlayerId(id);
        let ident = format!("cta:{id:032x}");
        host.set_player_identifier(pid, ident.clone());
        idents.insert(pid, ident);
    }
    server_rt.sync_player_identifiers(idents);

    // Simultaneous 128-player burst join + ready spam (previously crashed at 64 threads).
    for id in 1..=PLAYER_COUNT {
        let pid = PlayerId(id);
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "playerJoining".to_owned(),
                    source: None,
                    args: vec![ScriptValue::Int(i64::from(id))],
                },
                &host,
            )
            .expect("burst playerJoining must not exceed MAX_THREADS_PER_VM");
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "americasm:welcome:ready".to_owned(),
                    source: Some(pid),
                    args: vec![],
                },
                &host,
            )
            .expect("burst welcome:ready must not exceed MAX_THREADS_PER_VM");
    }

    // All 128 players finish character creator -> appearance bag becomes present.
    let mut bag_updates = Vec::with_capacity(usize::from(PLAYER_COUNT));
    for id in 1..=PLAYER_COUNT {
        let pid = PlayerId(id);
        let appearance =
            format!(r#"{{"first":"User{id}","last":"Burst","model":"mp_m_freemode_01"}}"#);
        host.set_state_bag(
            "americasm-character-creator",
            BagTarget::Player(pid),
            "character:appearance",
            BagValue::Str(appearance.clone()),
            true,
        )
        .expect("set appearance");
        bag_updates.push((
            BagTarget::Player(pid),
            "character:appearance".to_owned(),
            BagValue::Str(appearance),
        ));
    }
    server_rt.sync_host_cache(HashMap::new(), bag_updates);
    let _ = host.drain_outbound_events();

    let mut delivered = std::collections::BTreeSet::new();
    let mut max_per_tick = 0usize;
    for _ in 0..40 {
        server_rt.tick(500, &host).expect("welcome burst tick");
        let tick_shows: Vec<u16> = host
            .drain_outbound_events()
            .into_iter()
            .filter_map(|e| match e {
                OutboundEvent::Client { target, name, .. } if name == "americasm:welcome:show" => {
                    match target {
                        americasm_proto::EventTarget::Player(p) => Some(p.raw()),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect();
        max_per_tick = max_per_tick.max(tick_shows.len());
        for pid in tick_shows {
            assert!(
                delivered.insert(pid),
                "player #{pid} received duplicate americasm:welcome:show"
            );
        }
    }

    assert_eq!(
        delivered.len(),
        usize::from(PLAYER_COUNT),
        "all 128 burst-joined players must receive the welcome card exactly once"
    );
    assert!(
        max_per_tick <= 16,
        "welcome deliveries must be bounded per tick (max_per_tick={max_per_tick} > 16)"
    );
}

#[test]
fn p1_3_economy_chunked_paychecks_pay_128_players_across_ticks_and_skip_dropped() {
    let host = InMemoryHostApi::new();
    let (_, mut server_rt) = load_resources(&["americasm-economy"], ScriptSide::Server, &host);

    const PLAYER_COUNT: u16 = 128;
    for id in 1..=PLAYER_COUNT {
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "playerJoining".to_owned(),
                    source: None,
                    args: vec![ScriptValue::Int(i64::from(id))],
                },
                &host,
            )
            .expect("economy playerJoining");
    }
    let _ = host.drain_outbound_events();

    // Calling RunPaychecks starts the chunked cycle and pays only the first bounded batch (<= 16).
    let first_batch = server_rt
        .call_export("americasm-economy", "RunPaychecks", vec![], &host)
        .expect("RunPaychecks");
    assert_eq!(
        first_batch,
        ScriptValue::Int(16),
        "first chunked paycheck batch must be bounded at PAYCHECK_BATCH_SIZE=16"
    );

    // Drop player #120 mid-cycle (not yet paid) and verify subsequent ticks finish all 127 online players.
    server_rt
        .dispatch_event(
            &ScriptEvent {
                name: "playerDropped".to_owned(),
                source: None,
                args: vec![ScriptValue::Int(120)],
            },
            &host,
        )
        .expect("playerDropped");

    let mut paid_pids = std::collections::BTreeSet::new();
    let collect_paid = |evs: Vec<OutboundEvent>, out: &mut std::collections::BTreeSet<u16>| {
        let mut tick_count = 0usize;
        for ev in evs {
            if let OutboundEvent::Client {
                target: americasm_proto::EventTarget::Player(p),
                name,
                args,
                ..
            } = ev
                && name == "cta:ui:chatMessage"
                && args
                    .iter()
                    .any(|a| matches!(a, ScriptValue::Str(s) if s.contains("Paycheck received")))
            {
                assert!(out.insert(p.raw()), "player #{} paid twice in one cycle", p.raw());
                tick_count += 1;
            }
        }
        tick_count
    };

    let initial_paid = collect_paid(host.drain_outbound_events(), &mut paid_pids);
    assert_eq!(initial_paid, 16);

    for _ in 0..12 {
        server_rt.tick(33, &host).expect("chunked paycheck tick");
        let per_tick = collect_paid(host.drain_outbound_events(), &mut paid_pids);
        assert!(
            per_tick <= 16,
            "paycheck chunk exceeded PAYCHECK_BATCH_SIZE=16 ({per_tick})"
        );
    }

    assert!(
        !paid_pids.contains(&120) || paid_pids.len() == usize::from(PLAYER_COUNT),
        "unexpected payment count"
    );
    // At least 127 players paid (128 only if #120 happened to be in the first 16 hash-table bucket).
    assert!(
        paid_pids.len() == 127 || paid_pids.len() == 128,
        "expected 127 (or 128 if #120 was in batch 1) paid players, got {}",
        paid_pids.len()
    );
    // Verify a guaranteed online player (#1) received the +250 bank paycheck.
    assert_eq!(
        server_rt
            .call_export(
                "americasm-economy",
                "GetMoney",
                vec![ScriptValue::Int(1), ScriptValue::Str("bank".to_owned())],
                &host,
            )
            .expect("GetMoney"),
        ScriptValue::Int(5250)
    );
}

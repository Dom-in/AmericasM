use americasm_proto::{BagTarget, BagValue, PlayerId};
use americasm_resources::ResourceBundle;
use americasm_script_lua::{LuaScriptRuntime, sandbox::LuaSandboxConfig};
use americasm_scripting::{
    InMemoryHostApi, OutboundEvent, ScriptHostApi, ScriptRuntime, ScriptSide, ScriptValue,
    ServerWorldOp,
};
use std::collections::BTreeMap;
use std::path::Path;

const DRIVER: PlayerId = PlayerId(7);
const BUCKET: u32 = 12;

fn load(can_spawn: bool) -> (LuaScriptRuntime, InMemoryHostApi) {
    let host = InMemoryHostApi::new();
    let mut rt = LuaScriptRuntime::new(
        ScriptSide::Server,
        LuaSandboxConfig {
            hard_budget_us: 200_000,
            ..Default::default()
        },
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
    let mut loaded = BTreeMap::new();
    for name in [
        "americasm-lib",
        "americasm-permissions",
        "americasm-admin-menu",
        "americasm-vehicles",
    ] {
        let mut bundle = ResourceBundle::load_from_dir(&root.join(name)).unwrap();
        bundle.resolve_imports_from(&loaded).unwrap();
        if !can_spawn {
            bundle.manifest.capabilities.entity_spawn = false;
        }
        host.register_resource_capabilities(
            name,
            bundle.manifest.resource.api_version,
            bundle.manifest.capabilities,
        );
        rt.load_resource(&bundle, &host).unwrap();
        loaded.insert(name.to_owned(), bundle);
    }
    let id = String::from("cta:test_driver");
    host.set_player_identifier(DRIVER, id.clone());
    host.ace_engine()
        .unwrap()
        .lock()
        .unwrap()
        .add_ace(&id, "admin.car", true, None)
        .unwrap();
    rt.sync_player_identifiers([(DRIVER, id)].into());
    rt.sync_host_cache([(DRIVER, [40.0, 12.0, 32.0])].into(), []);
    rt.sync_routing_buckets([(DRIVER, BUCKET)].into());
    (rt, host)
}

fn run(rt: &mut LuaScriptRuntime, host: &InMemoryHostApi, command: &str) -> Vec<OutboundEvent> {
    let handled = rt
        .dispatch_command_checked(
            DRIVER,
            true,
            command,
            &["sultan".into()],
            &format!("/{command} sultan"),
            host,
        )
        .unwrap();
    assert!(handled);
    host.drain_outbound_events()
}

fn failed_spawn(command: &str) {
    let (mut rt, host) = load(false);
    let events = run(&mut rt, &host, command);
    assert!(host.drain_world_ops().is_empty());
    assert!(events.iter().any(|e| matches!(e,OutboundEvent::Client {name,args,..}
        if name=="cta:ui:chatMessage" && matches!(args.last(),Some(ScriptValue::Str(msg)) if msg.to_lowercase().contains("failed")))), "{events:#?}");
    assert!(!events.iter().any(|e| matches!(e,OutboundEvent::Client {name,..} if matches!(name.as_str(),"cta:vehicles:spawned"|"cta:adminmenu:spawnVehicle"))));
    assert_eq!(
        rt.call_export("americasm-vehicles", "getActiveVehicleCount", vec![], &host)
            .unwrap(),
        ScriptValue::Int(0)
    );
}

#[test]
fn failed_personal_spawn_has_no_phantom_vehicle() {
    failed_spawn("veh")
}
#[test]
fn failed_staff_spawn_never_confirms_success() {
    failed_spawn("car")
}

#[test]
fn both_commands_spawn_in_the_actors_world_and_use_the_spawn_id() {
    for command in ["car", "veh"] {
        let (mut rt, host) = load(true);
        let events = run(&mut rt, &host, command);
        let ops = host.drain_world_ops();
        let [
            ServerWorldOp::SpawnServerVehicle {
                net_id,
                model_hash,
                opts,
                ..
            },
        ] = ops.as_slice()
        else {
            panic!("expected a car for {command}, got {ops:?}, {events:?}");
        };
        assert_eq!(*model_hash, 0x17E4_7FD6_41C9_4862);
        assert_eq!(opts.routing_bucket, BUCKET, "/{command}");
        if command == "veh" {
            let ScriptValue::Map(rec) = rt
                .call_export(
                    "americasm-vehicles",
                    "getPlayerVehicle",
                    vec![ScriptValue::Int(7)],
                    &host,
                )
                .unwrap()
            else {
                panic!("no vehicle")
            };
            assert_eq!(rec.get("id"), Some(&ScriptValue::Int(net_id.raw().into())));
            assert_eq!(
                host.get_state_bag(BagTarget::Entity(*net_id), "vehicle:owner"),
                Some(BagValue::Int(7))
            );
        }
    }
}

#[test]
fn no_position_cannot_spawn_at_an_unrelated_fallback_or_replace_the_last_car() {
    let (mut rt, host) = load(true);
    run(&mut rt, &host, "veh");
    let before = rt
        .call_export(
            "americasm-vehicles",
            "getPlayerVehicle",
            vec![ScriptValue::Int(7)],
            &host,
        )
        .unwrap();
    assert!(matches!(before, ScriptValue::Map(_)));
    host.drain_world_ops();
    rt.sync_host_cache(Default::default(), []);
    let events = run(&mut rt, &host, "veh");
    assert!(host.drain_world_ops().is_empty(), "{events:?}");
    assert_eq!(
        rt.call_export(
            "americasm-vehicles",
            "getPlayerVehicle",
            vec![ScriptValue::Int(7)],
            &host
        )
        .unwrap(),
        before
    );
}

#[test]
fn an_unseated_driver_cannot_claim_a_seat_in_a_different_world() {
    let (mut rt, host) = load(true);
    run(&mut rt, &host, "veh");
    let ScriptValue::Map(rec) = rt
        .call_export(
            "americasm-vehicles",
            "getPlayerVehicle",
            vec![ScriptValue::Int(7)],
            &host,
        )
        .unwrap()
    else {
        panic!("no vehicle")
    };
    let other = PlayerId(8);
    rt.sync_host_cache(
        [(DRIVER, [40.0, 12.0, 32.0]), (other, [40.0, 12.0, 32.0])].into(),
        [],
    );
    rt.sync_routing_buckets([(DRIVER, BUCKET), (other, BUCKET + 1)].into());
    let attempt = |rt: &mut LuaScriptRuntime| {
        let ScriptValue::Map(result) = rt
            .call_export(
                "americasm-vehicles",
                "enterSeat",
                vec![ScriptValue::Int(8), rec["id"].clone(), ScriptValue::Int(1)],
                &host,
            )
            .unwrap()
        else {
            panic!("missing seat decision")
        };
        result["ok"].clone()
    };
    assert_eq!(attempt(&mut rt), ScriptValue::Bool(false));
    rt.sync_routing_buckets([(DRIVER, BUCKET), (other, BUCKET)].into());
    assert_eq!(attempt(&mut rt), ScriptValue::Bool(true));
}

#[test]
fn vehicle_announcements_only_reach_players_in_the_same_world() {
    let (mut rt, host) = load(true);
    rt.sync_host_cache(
        (7..=9)
            .map(|id| (PlayerId(id), [40.0, 12.0, 32.0]))
            .collect(),
        [],
    );
    rt.sync_routing_buckets(
        [
            (DRIVER, BUCKET),
            (PlayerId(8), BUCKET + 1),
            (PlayerId(9), BUCKET),
        ]
        .into(),
    );
    for (command, suffix) in [
        ("veh", "spawned"),
        ("vlock", "lockChanged"),
        ("dv", "despawned"),
    ] {
        let events = if command == "veh" {
            run(&mut rt, &host, command)
        } else {
            assert!(
                rt.dispatch_command_checked(
                    DRIVER,
                    true,
                    command,
                    &[],
                    &format!("/{command}"),
                    &host
                )
                .unwrap()
            );
            host.drain_outbound_events()
        };
        let matching: Vec<_> = events
            .into_iter()
            .filter_map(|e| match e {
                OutboundEvent::Client { name, target, .. }
                    if name == format!("cta:vehicles:{suffix}") =>
                {
                    Some(target)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            matching,
            [
                americasm_proto::EventTarget::Player(DRIVER),
                americasm_proto::EventTarget::Player(PlayerId(9))
            ]
        );
    }
}

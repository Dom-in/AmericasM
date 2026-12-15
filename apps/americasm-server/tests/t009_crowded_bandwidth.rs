//! T-009 Crowded-server bandwidth acceptance tests:
//! - Scoped `DamageAck` delivery (in-scope observers + shooter/victim, NOT out-of-scope peers)
//! - Scoped vehicle `OwnershipTransfer` & `EVENT_LMP3_OWNERSHIP_EPOCH` delivery
//!   (in-scope observers + old/new owner, NOT out-of-scope peers)

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use americasm_proto::{
    ClientTransport, ConnectionStatus, Lmp3Capabilities, NetEntityId, PlayerIdentity, PlayerState,
    VehicleState, WeaponFireEvent, WorldSyncEvent, player_flags,
};
use americasm_server::{
    BlipMode, EVENT_LMP3_HELLO, OneSyncPopulationMode, Server, ServerConfig,
    encode_lmp3_caps_payload,
};

const PISTOL_HASH: u32 = 0x1b06_d571;

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "americasm_t009_{}_{}_{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn connect_client(server: &mut Server, addr: &str, name: &str, v3: bool) -> ClientTransport {
    let mut client = ClientTransport::new();
    client.set_identity(PlayerIdentity::generate().expect("generate identity"));
    client.set_timeouts(Duration::from_secs(10), Duration::from_secs(15));
    client.connect(addr, name, 0x1001).expect("start connect");

    let hello_payload = encode_lmp3_caps_payload(Lmp3Capabilities::ALL_KNOWN);
    let mut hello_sent = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        server.step(Instant::now());
        let _ = client.poll();
        if client.status() == ConnectionStatus::Connected {
            if !v3 {
                break;
            }
            if !hello_sent {
                let _ = client.send_net_event(EVENT_LMP3_HELLO, &hello_payload);
                hello_sent = true;
            } else if client
                .local_player_id()
                .and_then(|pid| server.client_lmp3_caps(pid))
                .is_some_and(|caps| caps.contains(Lmp3Capabilities::V3_SCOPED_STATE_BAGS))
            {
                break;
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        client.status(),
        ConnectionStatus::Connected,
        "client {name} must connect"
    );
    client
}

fn step_all(
    server: &mut Server,
    clients: &mut [&mut ClientTransport],
    ticks: usize,
    sleep_ms: u64,
) -> Vec<Vec<WorldSyncEvent>> {
    let mut world_evs = vec![Vec::new(); clients.len()];
    for _ in 0..ticks {
        server.step(Instant::now());
        for (i, c) in clients.iter_mut().enumerate() {
            let _ = c.poll();
            world_evs[i].extend(c.drain_world_events());
        }
        if sleep_ms > 0 {
            thread::sleep(Duration::from_millis(sleep_ms));
        }
    }
    world_evs
}

#[test]
fn t009_damage_ack_reaches_involved_and_in_scope_not_out_of_scope() {
    let tmp = unique_temp_dir("damage_ack_scope");
    let mut cfg = ServerConfig {
        bind: "127.0.0.1:0".to_owned(),
        tick_rate_hz: 50,
        enable_anticheat: true,
        onesync_population_mode: OneSyncPopulationMode::Infinity,
        blip_mode: BlipMode::Scoped,
        resources_dir: tmp.join("resources"),
        pcap_dir: tmp.join("netdumps"),
        backup_dir: tmp.join("backups"),
        ..ServerConfig::default()
    };
    cfg.sanitize();
    let mut server = Server::bind(cfg).expect("bind server");
    let addr = server.local_addr().to_string();

    let mut shooter = connect_client(&mut server, &addr, "Shooter", true);
    let mut victim = connect_client(&mut server, &addr, "Victim", true);
    let mut near_obs = connect_client(&mut server, &addr, "NearObs", true);
    let mut far_obs = connect_client(&mut server, &addr, "FarObs", true);

    let shooter_id = shooter.local_player_id().unwrap();
    let victim_id = victim.local_player_id().unwrap();

    // Place Shooter, Victim, and NearObs within 25 m of each other; FarObs 900 m away in bucket 0.
    shooter
        .send_local_state(&PlayerState {
            pos: [0.0, 0.0, 20.0],
            seq: 1,
            ..PlayerState::default()
        })
        .unwrap();
    victim
        .send_local_state(&PlayerState {
            pos: [0.0, 10.0, 20.0],
            seq: 1,
            ..PlayerState::default()
        })
        .unwrap();
    near_obs
        .send_local_state(&PlayerState {
            pos: [15.0, 10.0, 20.0],
            seq: 1,
            ..PlayerState::default()
        })
        .unwrap();
    far_obs
        .send_local_state(&PlayerState {
            pos: [900.0, 900.0, 20.0],
            seq: 1,
            ..PlayerState::default()
        })
        .unwrap();

    let _ = step_all(
        &mut server,
        &mut [&mut shooter, &mut victim, &mut near_obs, &mut far_obs],
        20,
        5,
    );

    shooter
        .send_weapon_fire(&WeaponFireEvent {
            shooter_id,
            shot_seq: 1,
            client_time_ms: 0,
            weapon_hash: PISTOL_HASH,
            origin: [0.0, 0.0, 20.0],
            dir: [0.0, 1.0, 0.0],
            claimed_target: Some(victim_id),
            claimed_hit_pos: [0.0, 10.0, 20.0],
            headshot: false,
        })
        .unwrap();

    let world_evs = step_all(
        &mut server,
        &mut [&mut shooter, &mut victim, &mut near_obs, &mut far_obs],
        30,
        5,
    );

    let has_accepted_ack = |evs: &[WorldSyncEvent]| {
        evs.iter().any(|e| {
            matches!(
                e,
                WorldSyncEvent::DamageAck(ack)
                    if ack.accepted && ack.shot_seq == 1 && ack.shooter_id == shooter_id && ack.victim_id == victim_id
            )
        })
    };

    assert!(
        has_accepted_ack(&world_evs[0]),
        "shooter must receive accepted DamageAck"
    );
    assert!(
        has_accepted_ack(&world_evs[1]),
        "victim must receive accepted DamageAck"
    );
    assert!(
        has_accepted_ack(&world_evs[2]),
        "in-scope observer must receive accepted DamageAck"
    );
    assert!(
        !has_accepted_ack(&world_evs[3]),
        "out-of-scope observer (900 m away) must NOT receive accepted DamageAck"
    );

    server.shutdown();
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn t009_ownership_transfer_reaches_involved_and_in_scope_not_out_of_scope() {
    let tmp = unique_temp_dir("ownership_scope");
    let mut cfg = ServerConfig {
        bind: "127.0.0.1:0".to_owned(),
        tick_rate_hz: 50,
        onesync_population_mode: OneSyncPopulationMode::Infinity,
        blip_mode: BlipMode::Scoped,
        resources_dir: tmp.join("resources"),
        pcap_dir: tmp.join("netdumps"),
        backup_dir: tmp.join("backups"),
        ..ServerConfig::default()
    };
    cfg.sanitize();
    let mut server = Server::bind(cfg).expect("bind server");
    let addr = server.local_addr().to_string();

    let mut owner_a = connect_client(&mut server, &addr, "OwnerA", true);
    let mut owner_b = connect_client(&mut server, &addr, "OwnerB", true);
    let mut near_obs = connect_client(&mut server, &addr, "NearObs", true);
    let mut far_obs = connect_client(&mut server, &addr, "FarObs", true);

    let id_a = owner_a.local_player_id().unwrap();
    let id_b = owner_b.local_player_id().unwrap();

    // Cluster A/B/NearObs within 20 m; FarObs 900 m away in the same routing bucket 0.
    owner_a
        .send_local_state(&PlayerState {
            pos: [10.0, 10.0, 20.0],
            seq: 1,
            ..PlayerState::default()
        })
        .unwrap();
    owner_b
        .send_local_state(&PlayerState {
            pos: [14.0, 10.0, 20.0],
            seq: 1,
            ..PlayerState::default()
        })
        .unwrap();
    near_obs
        .send_local_state(&PlayerState {
            pos: [22.0, 10.0, 20.0],
            seq: 1,
            ..PlayerState::default()
        })
        .unwrap();
    far_obs
        .send_local_state(&PlayerState {
            pos: [910.0, 910.0, 20.0],
            seq: 1,
            ..PlayerState::default()
        })
        .unwrap();

    let _ = step_all(
        &mut server,
        &mut [&mut owner_a, &mut owner_b, &mut near_obs, &mut far_obs],
        20,
        5,
    );

    // 1. Vehicle creation by OwnerA -> OwnershipTransfer(entity_created) must reach OwnerA & NearObs, NOT FarObs.
    let sultan_hash = americasm_server::rage9_archetype_hash("sultan");
    owner_a
        .send_vehicle_state(&VehicleState {
            net_id: NetEntityId::NONE,
            owner: id_a,
            model: sultan_hash,
            pos: [10.0, 10.0, 20.0],
            rot_quat: [0.0, 0.0, 0.0, 1.0],
            ..VehicleState::default()
        })
        .unwrap();

    let create_world_evs = step_all(
        &mut server,
        &mut [&mut owner_a, &mut owner_b, &mut near_obs, &mut far_obs],
        25,
        5,
    );

    let veh_id = *owner_a
        .vehicles()
        .keys()
        .next()
        .or_else(|| near_obs.vehicles().keys().next())
        .expect("vehicle must be created and replicated");

    let has_create_xfer = |evs: &[WorldSyncEvent]| {
        evs.iter().any(|e| {
            matches!(
                e,
                WorldSyncEvent::OwnershipTransfer(t)
                    if t.net_id == veh_id && t.new_owner == id_a && t.reason == "entity_created"
            )
        })
    };
    assert!(
        has_create_xfer(&create_world_evs[0]),
        "creator must receive entity_created OwnershipTransfer"
    );
    assert!(
        has_create_xfer(&create_world_evs[2]),
        "in-scope observer must receive entity_created OwnershipTransfer"
    );
    assert!(
        !has_create_xfer(&create_world_evs[3]),
        "out-of-scope observer (900 m away) must NOT receive entity_created OwnershipTransfer"
    );

    // 2. OwnerB takes the driver seat -> OwnershipTransfer + EVENT_LMP3_OWNERSHIP_EPOCH
    //    must reach OwnerA (old_owner), OwnerB (new_owner), and NearObs, NOT FarObs.
    owner_b
        .send_local_state(&PlayerState {
            pos: [10.0, 10.0, 20.0],
            flags: player_flags::IN_VEHICLE,
            veh_net_id: veh_id,
            veh_model: sultan_hash,
            veh_pos: [10.0, 10.0, 20.0],
            seat_idx: 0,
            seq: 2,
            ..PlayerState::default()
        })
        .unwrap();

    let handoff_world_evs = step_all(
        &mut server,
        &mut [&mut owner_a, &mut owner_b, &mut near_obs, &mut far_obs],
        25,
        5,
    );

    assert_eq!(
        server.entity_authority().owner_of(veh_id),
        Some(id_b),
        "authority must transfer to OwnerB unchanged"
    );

    let has_handoff_xfer = |evs: &[WorldSyncEvent]| {
        evs.iter().any(|e| {
            matches!(
                e,
                WorldSyncEvent::OwnershipTransfer(t)
                    if t.net_id == veh_id && t.old_owner == id_a && t.new_owner == id_b
            )
        })
    };

    assert!(
        has_handoff_xfer(&handoff_world_evs[0]),
        "old_owner must receive OwnershipTransfer on driver handoff"
    );
    assert!(
        has_handoff_xfer(&handoff_world_evs[1]),
        "new_owner must receive OwnershipTransfer on driver handoff"
    );
    assert!(
        has_handoff_xfer(&handoff_world_evs[2]),
        "in-scope observer must receive OwnershipTransfer on driver handoff"
    );
    assert!(
        !has_handoff_xfer(&handoff_world_evs[3]),
        "out-of-scope observer must NOT receive OwnershipTransfer on driver handoff"
    );
    assert!(
        owner_a.entity_owner_epoch(veh_id).is_some_and(|e| e >= 2)
            && owner_b.entity_owner_epoch(veh_id).is_some_and(|e| e >= 2)
            && near_obs.entity_owner_epoch(veh_id).is_some_and(|e| e >= 2),
        "involved players and in-scope V3 observer must receive EVENT_LMP3_OWNERSHIP_EPOCH (a={:?}, b={:?}, near={:?})",
        owner_a.entity_owner_epoch(veh_id),
        owner_b.entity_owner_epoch(veh_id),
        near_obs.entity_owner_epoch(veh_id),
    );
    assert_eq!(
        far_obs.entity_owner_epoch(veh_id),
        None,
        "out-of-scope V3 observer must NOT receive EVENT_LMP3_OWNERSHIP_EPOCH"
    );

    server.shutdown();
    let _ = fs::remove_dir_all(&tmp);
}

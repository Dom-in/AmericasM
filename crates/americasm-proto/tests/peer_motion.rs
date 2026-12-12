use americasm_proto::{
    MAX_EXTRAPOLATION_MS, MAX_RELAY_EXTRAPOLATION_MS, NetEntityId, PlayerId, PlayerState,
    RemotePlayer, SenderTimeline, player_flags, relay_age_ms, resample_player_state,
};

fn runner() -> PlayerState {
    PlayerState {
        player_id: PlayerId(3),
        seq: 1,
        pos: [1.0, 0.0, 2.0],
        vel: [6.5, 0.0, 0.0],
        ..PlayerState::default()
    }
}

#[test]
fn one_stalled_sender_cannot_be_projected_again_by_its_observers() {
    let source = runner();
    let mut timeline = SenderTimeline::new();
    timeline.observe(1000, 3000);
    let age = relay_age_ms(&timeline, 1000, 4000).unwrap();
    let relayed = resample_player_state(&source, age);
    let mut observer = RemotePlayer::new(source.player_id, "Runner", 0);
    observer.push_snapshot_with_server_time(relayed.clone(), 4030, 4000);
    let seen = observer.sample_at_server_time(4200).unwrap();
    println!(
        "relay x={}, observer x={}, observed vx={}",
        relayed.pos[0], seen.pos[0], seen.vel[0]
    );
    assert_eq!(seen.pos, relayed.pos);
    assert_eq!(seen.vel, [0.0; 3]);
    assert_eq!(age, MAX_RELAY_EXTRAPOLATION_MS);
    assert_eq!(resample_player_state(&source, 50).vel, source.vel);
}

#[test]
fn a_frozen_observer_pose_does_not_keep_asking_the_engine_to_run() {
    let source = runner();
    let mut observer = RemotePlayer::new(source.player_id, "Runner", 0);
    observer.push_snapshot_with_server_time(source.clone(), 1000, 1000);
    assert_eq!(
        observer.sample_at_server_time(1050).unwrap().vel,
        source.vel
    );
    let frozen = observer.sample_at_server_time(1500).unwrap();
    assert_eq!(
        frozen.pos,
        observer
            .sample_at_server_time(1000 + MAX_EXTRAPOLATION_MS)
            .unwrap()
            .pos
    );
    assert_eq!(frozen.vel, [0.0; 3]);
    let resumed = PlayerState {
        seq: 2,
        pos: [4.25, 0.0, 2.0],
        ..source
    };
    observer.push_snapshot_with_server_time(resumed.clone(), 1501, 1501);
    assert_eq!(
        observer.sample_at_server_time(1501).unwrap().vel,
        resumed.vel
    );
}

#[test]
fn entering_and_leaving_a_vehicle_are_atomic_on_the_render_clock() {
    let walking = runner();
    let riding = PlayerState {
        seq: 2,
        pos: [2.0, 0.0, 2.0],
        vel: [0.0; 3],
        veh_pos: [2.0, 0.0, 1.0],
        veh_net_id: NetEntityId(9),
        veh_model: 23,
        flags: player_flags::IN_VEHICLE,
        seat_idx: 1,
        ..walking.clone()
    };
    let mut observer = RemotePlayer::new(walking.player_id, "Rider", 0);
    for (time, state) in [
        (1000, walking.clone()),
        (1040, riding.clone()),
        (
            1080,
            PlayerState {
                seq: 3,
                ..walking.clone()
            },
        ),
    ] {
        observer.push_snapshot_with_server_time(state, time + 30, time);
    }
    for (time, expected) in [
        (1039, &walking),
        (1040, &riding),
        (1079, &riding),
        (1080, &walking),
    ] {
        let seen = observer.sample_at_server_time(time).unwrap();
        assert_eq!(seen.seat_idx, expected.seat_idx, "seat at {time}");
        assert_eq!(seen.veh_net_id, expected.veh_net_id);
        assert_eq!(seen.flags, expected.flags);
        assert_eq!(seen.pos, expected.pos);
        assert_eq!(seen.vel, expected.vel);
    }
}

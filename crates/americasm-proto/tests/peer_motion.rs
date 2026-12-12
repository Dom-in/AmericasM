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

fn runner_after_gap(end_x: f32, end_vx: f32, end_ms: u64, mid_x: f32) -> RemotePlayer {
    let source = runner();
    let mut observer = RemotePlayer::new(source.player_id, "Gap", 0);
    for (ms, x, vx, z) in [
        (0, 1.0, 6.5, 2.0),
        (40, 1.26, 6.5, 2.0),
        (80, 1.52, 6.5, 2.0),
        (120, mid_x, 0.0, 2.5),
        (160, mid_x, 0.0, 2.3),
        (end_ms, end_x, end_vx, 2.0),
    ] {
        let pose = PlayerState {
            seq: ms as u32 + 1,
            pos: [x, 0.0, z],
            vel: [vx, 0.0, 0.0],
            ..source.clone()
        };
        observer.push_snapshot_with_server_time(pose, ms + 30, ms);
    }
    observer
}

#[test]
fn short_uplink_stall_does_not_stop_and_relaunch_a_continuous_sprint() {
    // At 120 ms the relay has to hold. The observer already has the next
    // real pose by the time the held samples are played out.
    let peer = runner_after_gap(2.30, 6.5, 200, 1.78);
    let mut before = peer.sample_at_server_time(80).unwrap();
    let mut min = f32::MAX;
    let mut max = 0.0_f32;
    let mut stops = 0;
    for ms in (90..=200).step_by(10) {
        let pose = peer.sample_at_server_time(ms).unwrap();
        let speed = (pose.pos[0] - before.pos[0]) * 100.0;
        min = min.min(speed);
        max = max.max(speed);
        stops += u32::from(pose.vel[0] < 1.0);
        if ms == 120 {
            assert_eq!(pose.pos[2], 2.5, "keep vertical motion");
        }
        before = pose;
    }
    println!("180 ms interruption min={min:.3} max={max:.3} stopped samples={stops}");
    assert!(min > 6.49 && max < 6.51 && stops == 0);
    assert_eq!(
        peer.snapshots_iter().nth(4).unwrap().2.pos[0],
        1.78,
        "keep received samples"
    );
}

#[test]
fn gap_recovery_preserves_real_stops_turns_and_changes_of_surface() {
    for (end, vel, ms, held) in [
        (1.80, 6.5, 200, 1.78),
        (2.30, -6.5, 200, 1.78),
        (2.30, 0.0, 200, 1.78),
        (4.12, 6.5, 480, 1.78),
        (2.30, 6.5, 200, 14.0),
    ] {
        let observed = runner_after_gap(end, vel, ms, held)
            .sample_at_server_time(140)
            .unwrap();
        assert_eq!(observed.pos[0], held);
        assert_eq!(observed.vel[0], 0.0);
    }
}

#[test]
fn relay_hold_on_a_curve_preserves_a_continuous_stride() {
    // At 30 Hz the sender misses five consecutive updates. At 933ms the
    // observer already has the 1000ms pose when rendering 100ms behind.
    let mut peer = RemotePlayer::new(PlayerId(3), "Curve", 0);
    peer.set_snapshot_interval_ms(33);
    let mut last = runner();
    let mut sent = 0;
    let mut previous: Option<([f32; 3], u64)> = None;
    let mut min = f32::MAX;
    let mut max = 0.0_f32;
    for frame in 0..=45_u64 {
        let now = frame * 1000 / 30;
        if !(820..1000).contains(&now) {
            sent = now;
            let (s, c) = (6.5 * now as f32 / 4500.0).sin_cos();
            last.pos = [4.5 * s, 4.5 * c, 66.0];
            last.vel = [6.5 * c, -6.5 * s, 0.0];
        }
        let mut snapshot = resample_player_state(&last, now - sent);
        snapshot.seq = frame as u32 + 1;
        peer.push_snapshot_with_server_time(snapshot, now + 25, now);
        if now < 200 {
            continue;
        }
        let pose = peer.sample_at_server_time(now - 100).unwrap();
        if let Some((before, ms)) = previous {
            let speed = (pose.pos[0] - before[0]).hypot(pose.pos[1] - before[1]) * 1000.0
                / (now - ms) as f32;
            min = min.min(speed);
            max = max.max(speed);
        }
        previous = Some((pose.pos, now));
    }
    println!("relay curve speed range {min:.2}..{max:.2} m/s");
    assert!(min > 5.5 && max < 7.5, "sprint stalled at the curve");
}

#[test]
fn recovered_samples_keep_their_stride_when_the_preceding_pose_is_evicted() {
    let mut peer = RemotePlayer::new(PlayerId(3), "History", 0);
    peer.set_snapshot_interval_ms(17);
    let mut prev = None;
    for frame in 0..=90_u64 {
        let now = frame * 1000 / 60;
        let sent = if (750..1000).contains(&now) { 733 } else { now };
        let raw = PlayerState {
            seq: frame as u32 + 1,
            pos: [6.5 * sent as f32 / 1000.0, 0.0, 0.0],
            ..runner()
        };
        peer.push_snapshot_with_server_time(resample_player_state(&raw, now - sent), now + 22, now);
        if now >= 300 {
            let at = now - 150;
            let x = peer.sample_at_server_time(at).unwrap().pos[0];
            if let Some(before) = prev {
                assert!(x >= before && x - before < 0.13, "{before} -> {x} at {at}");
            }
            prev = Some(x);
        }
    }
}

// Sender time 0 is projected forward to server time 60. The sender's
// next step arrives late with no physics velocity and isn't projected.
// Its *raw* x is newer, but 17.55 cm behind the last relayed x.
#[test]
fn a_delayed_unprojected_step_does_not_reverse_a_buffered_runner() {
    let mut observer = RemotePlayer::new(PlayerId(3), "Running", 0);
    for (sent, relayed, moving) in [(0, 60, true), (33, 100, false), (133, 140, true)] {
        let mut pose = runner();
        pose.seq = sent + 1;
        pose.pos[0] += 6.5 * sent as f32 * 0.001;
        if !moving {
            pose.vel = [0.0; 3];
        }
        let stamp = u64::from(relayed);
        let sample = resample_player_state(&pose, u64::from(relayed - sent));
        observer.push_snapshot_with_server_time(sample, stamp + 50, stamp);
    }

    let before = observer.sample_at_server_time(60).unwrap();
    let middle = observer.sample_at_server_time(100).unwrap();
    let after = observer.sample_at_server_time(140).unwrap();
    let speeds = [
        (middle.pos[0] - before.pos[0]) / 0.04,
        (after.pos[0] - middle.pos[0]) / 0.04,
    ];
    println!("overlapping projection: {speeds:?} m/s");
    assert!(speeds.iter().all(|v| (v - 6.5).abs() < 0.01));
    assert_eq!(middle.vel, before.vel);
    let received = observer.snapshots_iter().nth(1).unwrap().2;
    assert!(received.pos[0] < before.pos[0] && received.vel[0] == 0.0);
}

#[test]
fn a_backstep_outside_relay_projection_is_still_shown() {
    for (end, vel, held) in [
        (2.3, 6.5, 0.49),  // farther back than 120 ms of projection
        (1.62, 6.5, 1.36), // real stop and restart
        (2.3, -6.5, 1.36), // heading back
        (1.36, 0., 1.36),  // real stop after overshoot
    ] {
        let peer = runner_after_gap(end, vel, 200, held);
        let pose = peer.sample_at_server_time(120).unwrap();
        assert_eq!(pose.pos[0], held);
        assert_eq!(pose.vel[0], 0.);
    }
}

// The sender stops at 100 ms. Its update arrives after the relay has
// projected a further 60 ms of running. Both resting poses are in the
// buffer before this section is displayed.
#[test]
fn a_buffered_stop_caps_projected_steps_before_they_reverse() {
    let mut observer = RemotePlayer::new(PlayerId(3), "Brake", 0);
    for (ms, sent) in [
        (0_u32, 0_u32),
        (40, 40),
        (80, 80),
        (120, 80),
        (160, 80),
        (200, 100),
        (240, 133),
    ] {
        let mut pose = runner();
        pose.seq = ms + 1;
        pose.pos[0] += 6.5 * sent.min(100_u32) as f32 * 0.001;
        if sent >= 100 {
            pose.vel = [0.; 3];
        }
        let sample = resample_player_state(&pose, u64::from(ms - sent));
        observer.push_snapshot_with_server_time(sample, u64::from(ms) + 50, u64::from(ms));
    }
    let raw_pos = observer.snapshots_iter().nth(4).unwrap().2.pos[0];
    assert!(
        (raw_pos - 2.04).abs() < 0.001,
        "raw projected history is preserved"
    );
    let mut peak = 0.0_f32;
    let mut previous = 0.;
    let mut reverse = 0.0_f32;
    for t in (40..=240).step_by(5) {
        let shown = observer.sample_at_server_time(t).unwrap().pos[0];
        peak = peak.max(shown - 1.65);
        reverse = reverse.max(previous - shown);
        previous = shown;
    }
    println!("confirmed stop excess {peak:.3}m, largest reverse step {reverse:.3}m");
    assert!(peak < 0.005 && reverse < 0.001 && (previous - 1.65).abs() < 0.001);
}

// A held sample has no measured forward speed. It is not a stop if
// either position is still advancing or belongs to a different ped.
#[test]
fn braking_does_not_cross_a_model_change_or_a_single_missing_velocity() {
    for case in 0..4 {
        let mut peer = RemotePlayer::new(PlayerId(3), "Running", 0);
        for (i, (ms, x)) in [(0, 1.0), (40, 1.26), (80, 1.52), (120, 1.34), (160, 1.34)]
            .into_iter()
            .enumerate()
        {
            if i == 4 && case == 0 {
                break;
            }
            let mut pose = runner();
            pose.seq = i as u32 + 1;
            pose.ped_model = 3;
            pose.pos[0] = x;
            if i >= 3 {
                pose.vel = [0.; 3];
            }
            if i == 4 {
                match case {
                    1 => pose.pos[0] += 0.12,
                    2 => pose.ped_model = 42,
                    _ => pose.flags = player_flags::DEAD,
                }
            }
            peer.push_snapshot_with_server_time(pose, ms + 30, ms);
        }
        let at = peer.sample_at_server_time(80).unwrap();
        assert_eq!(at.pos[0], 1.52);
        assert_eq!(at.vel[0], 6.5);
    }
}

#[test]
fn a_buffered_curve_recovers_even_when_one_relay_tick_is_missing() {
    // Received at 25 Hz with one missing packet. The sender resumed
    // before the observer rendered the end of the held segment.
    fn pose(end_ms: u64, vx: f32) -> RemotePlayer {
        let mut peer = RemotePlayer::new(PlayerId(3), "Sprint", 0);
        peer.set_snapshot_interval_ms(40);
        for (ms, x, y, vx, vy) in [
            (0, 1.6675, 4.2031, 6.25, -1.7969),
            (80, 1.9922, 4.1099, 0., 0.),
            (120, 1.9922, 4.1099, 0., 0.),
            (160, 1.9922, 4.1099, 0., 0.),
            (200, 1.9922, 4.1099, 0., 0.),
            (end_ms, 2.9908, 3.3725, vx, -4.0312),
        ] {
            let state = PlayerState {
                seq: ms as u32 + 1,
                pos: [x, y, 1.],
                vel: [vx, vy, 0.],
                ..runner()
            };
            peer.push_snapshot_with_server_time(state, ms + 30, ms);
        }
        peer
    }
    let peer = pose(240, 5.1094);
    let at = peer.sample_at_server_time(162).unwrap();
    let speed = at.vel[0].hypot(at.vel[1]);
    println!("between anchors at 162 ms: x={:.3} v={speed:.2}", at.pos[0]);
    assert!(at.pos[0] > 2.5 && (6.2..6.8).contains(&speed));
    for keep in [pose(240, -5.1094), pose(280, 5.1094)] {
        let at = keep.sample_at_server_time(162).unwrap();
        assert_eq!(at.pos[0], 1.9922);
        assert_eq!(at.vel[0], 0.);
    }
}

fn frozen_relay_then_final_stop(
    final_x: f32,
    confirm_after: u64,
    final_model: u64,
) -> RemotePlayer {
    let mut observer = RemotePlayer::new(PlayerId(3), "Late stop", 0);
    for (i, x) in [0.0, 0.165, 0.165, 0.165, final_x, final_x]
        .into_iter()
        .enumerate()
    {
        if i == 5 && confirm_after == 0 {
            break;
        }
        let mut state = runner();
        state.seq = u32::try_from(i + 1).unwrap();
        state.pos[0] = x;
        if i > 0 {
            state.vel = [0.; 3];
        }
        state.ped_model = if i < 4 { 1 } else { final_model };
        let ms = if i == 5 {
            160 + confirm_after
        } else {
            u64::try_from(i).unwrap() * 40
        };
        observer.push_snapshot_with_server_time(state, ms + 20, ms);
    }
    observer
}

#[test]
fn a_delayed_confirmed_stop_does_not_add_a_second_burst_of_running() {
    // At 25 Hz the relay hit the projection limit, then received the final
    // stopped position 53 cm farther along. Both resting poses are buffered.
    let peer = frozen_relay_then_final_stop(0.695, 40, 1);
    let at = |t| peer.sample_at_server_time(t).unwrap().pos[0];
    let mut peak = 0.0_f32;
    for ms in (5..=200).step_by(5) {
        let v = (at(ms) - at(ms - 5)) * 200.;
        assert!(v >= -0.001);
        peak = peak.max(v);
    }
    println!("peak forward speed at delayed stop {peak:.3} m/s");
    assert!(peak < 6.51);
    assert_eq!(at(160), 0.695);
    assert_eq!(peer.sample_at_server_time(180).unwrap().vel, [0.; 3]);
    assert_eq!(peer.snapshots_iter().nth(2).unwrap().2.pos[0], 0.165);
}

#[test]
fn an_unconfirmed_stop_a_real_pause_or_a_different_body_keeps_the_hold() {
    for (x, confirmed, model) in [
        (0.695, 0, 1),
        (0.695, 16, 1),
        (0.695, 40, 2),
        (0.21, 40, 1),
        (-0.55, 40, 1),
        (1.66, 40, 1),
    ] {
        let peer = frozen_relay_then_final_stop(x, confirmed, model);
        let sampled = peer.sample_at_server_time(80).unwrap();
        assert_eq!(sampled.pos[0], 0.165);
        assert_eq!(sampled.vel, [0.; 3]);
    }
}

#[test]
fn two_reports_from_one_sender_frame_do_not_establish_a_held_position() {
    // At 60 Hz one input can cover several ticks. The relay held for
    // only 34 ms before a confirmed stop, too short to identify a stall.
    let mut observer = RemotePlayer::new(PlayerId(3), "Running", 0);
    for (ms, x) in [
        (0u32, 0.),
        (50, 0.135),
        (67, 0.135),
        (84, 0.135),
        (100, 0.54),
        (150, 0.54),
    ] {
        let mut state = runner();
        state.seq = ms + 1;
        state.pos[0] = x;
        if ms > 0 {
            state.vel = [0.; 3];
        }
        observer.push_snapshot_with_server_time(state, u64::from(ms) + 20, u64::from(ms));
    }
    assert_eq!(observer.sample_at_server_time(67).unwrap().pos[0], 0.135);
}

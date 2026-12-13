//! Client-side pieces of the net-feel work that the end-to-end simulator does not exercise
//! directly: the vehicle matrix <-> quaternion convention, the measured velocities we send for
//! the driven car, and the server-timeline vehicle path's correction handling.

use std::time::{Duration, Instant};

use americasm::runtime::LocalVehicleMotion;
use americasm::world_sync::{
    VEH_ERROR_DECAY_SECS, VehicleInterpBuffer, build_sector_mat34v_from_quat,
    quat_angle_between_rad,
};
use americasm_proto::quat_from_rotation_columns;

fn axis_angle(axis: [f32; 3], angle: f32) -> [f32; 4] {
    let n = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let (s, c) = (angle * 0.5).sin_cos();
    [axis[0] / n * s, axis[1] / n * s, axis[2] / n * s, c]
}

fn yaw(angle: f32) -> [f32; 4] {
    axis_angle([0.0, 0.0, 1.0], angle)
}

/// What we read from a car (`+0x40/+0x50/+0x60` columns) must decode to the same rotation the
/// remote-vehicle writer encodes, including pitch and roll.
#[test]
fn vehicle_matrix_columns_round_trip_through_quaternion() {
    let cases = [
        yaw(0.0),
        yaw(1.2),
        yaw(-3.1),
        axis_angle([1.0, 0.0, 0.0], 0.3),
        axis_angle([0.0, 1.0, 0.0], -0.25),
        axis_angle([0.3, -0.4, 0.85], 2.4),
        axis_angle([-0.7, 0.2, 0.1], 3.0),
    ];
    for q in cases {
        let m = build_sector_mat34v_from_quat([10.0, -20.0, 5.0], q, [0.0; 3]);
        let col = |c: [f32; 4]| [c[0], c[1], c[2]];
        let back = quat_from_rotation_columns(col(m.col0), col(m.col1), col(m.col2))
            .expect("valid rotation decodes");
        let err = quat_angle_between_rad(q, back);
        assert!(
            err < 1e-3,
            "round trip of {q:?} came back as {back:?} ({err} rad off)"
        );
    }
}

#[test]
fn local_vehicle_motion_measures_velocity_and_spin() {
    let t0 = Instant::now();
    let prev = LocalVehicleMotion {
        ptr: 0x1000,
        at: t0,
        pos: [0.0, 0.0, 0.0],
        rot_quat: yaw(0.0),
        vel: [0.0; 3],
        ang_vel: [0.0; 3],
    };
    // 1 m east and 0.05 rad of yaw in 50 ms: 20 m/s and 1 rad/s raw, blended 60 % from rest.
    let t1 = t0 + Duration::from_millis(50);
    let (vel, ang) = prev.velocities_to(0x1000, t1, [1.0, 0.0, 0.0], yaw(0.05), [9.0; 3]);
    assert!((vel[0] - 12.0).abs() < 0.05, "vel {vel:?}");
    assert!(vel[1].abs() < 1e-3 && vel[2].abs() < 1e-3, "vel {vel:?}");
    assert!((ang[2] - 0.6).abs() < 0.01, "ang {ang:?}");
    assert!(ang[0].abs() < 1e-3 && ang[1].abs() < 1e-3, "ang {ang:?}");

    // Another car, a long gap or a teleport fall back to the engine velocity and no spin.
    let fallback = [3.0, 4.0, 0.0];
    for (ptr, at, pos) in [
        (0x2000, t1, [1.0, 0.0, 0.0]),
        (0x1000, t0 + Duration::from_millis(400), [1.0, 0.0, 0.0]),
        (0x1000, t1, [80.0, 0.0, 0.0]),
    ] {
        assert_eq!(
            prev.velocities_to(ptr, at, pos, yaw(0.05), fallback),
            (fallback, [0.0; 3])
        );
    }
}

/// A server-timeline vehicle that was dead-reckoned past its newest snapshot must absorb the
/// next contradicting snapshot as a fading offset (no visible jump) and converge onto it.
#[test]
fn server_timeline_vehicle_absorbs_correction_without_a_jump() {
    let t0 = Instant::now();
    let interval = Duration::from_millis(40);
    let speed = 10.0_f32;
    let mut buf = VehicleInterpBuffer::new(yaw(0.0));
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    for k in 0..=5u64 {
        let x = speed * (k as f32) * 0.04;
        buf.push_server_sample(
            at(k * 40),
            [x, 0.0, 0.0],
            yaw(0.0),
            [speed, 0.0, 0.0],
            [0.0; 3],
            0.0,
            interval,
        );
    }

    // Render 60 ms past the newest snapshot (200 ms): dead reckoning along +x.
    let mut render_ms = 180u64;
    let mut last = buf.sample_at(at(render_ms), 0.0).unwrap().pos;
    let step = |buf: &mut VehicleInterpBuffer, render_ms: u64, last: &mut [f32; 3]| {
        let p = buf.sample_at(at(render_ms), 0.0).unwrap().pos;
        let d = [p[0] - last[0], p[1] - last[1], p[2] - last[2]];
        *last = p;
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
    };
    while render_ms < 260 {
        render_ms += 16;
        step(&mut buf, render_ms, &mut last);
    }
    assert!(buf.sample_at(at(render_ms), 0.0).unwrap().dead_reckoned);

    // The car actually swerved 0.8 m to the side: the next snapshot says so.
    let push = |buf: &mut VehicleInterpBuffer, ms: u64, y: f32| {
        let x = speed * ms as f32 / 1000.0;
        buf.push_server_sample(
            at(ms),
            [x, y, 0.0],
            yaw(0.0),
            [speed, 0.0, 0.0],
            [0.0; 3],
            0.0,
            interval,
        );
    };
    push(&mut buf, 240, 0.8);
    push(&mut buf, 280, 0.8);

    // Frame-to-frame motion stays close to the 16 ms * 10 m/s = 0.16 m the car really moves.
    let mut max_step = 0.0_f32;
    for _ in 0..8 {
        render_ms += 16;
        max_step = max_step.max(step(&mut buf, render_ms, &mut last));
    }
    assert!(
        max_step < 0.16 + 0.12,
        "visible jump: {max_step} m in one frame"
    );
    assert!(
        buf.take_max_correction() > 0.5,
        "the swerve was absorbed as a correction"
    );

    // After a few decay constants the pose sits on the authoritative path.
    let settle_ms = (VEH_ERROR_DECAY_SECS * 1000.0 * 5.0) as u64;
    push(&mut buf, render_ms + settle_ms, 0.8);
    let mut p = last;
    while render_ms < 280 + settle_ms {
        render_ms += 16;
        p = buf.sample_at(at(render_ms), 0.0).unwrap().pos;
    }
    assert!(
        (p[1] - 0.8).abs() < 0.02,
        "lateral position did not converge: {p:?}"
    );
}

#[test]
fn stale_relay_does_not_send_a_car_past_its_last_projected_driver() {
    use americasm_proto::{
        MAX_RELAY_EXTRAPOLATION_MS, NetEntityId, PlayerState, VehicleState, resample_player_state,
        resample_vehicle_state,
    };
    let car = VehicleState {
        net_id: NetEntityId(81),
        pos: [100., 200., 30.],
        vel: [20., 0., 0.],
        rot_quat: yaw(0.),
        ang_vel: [0., 0., 1.],
        ..Default::default()
    };
    let driver = PlayerState {
        pos: car.pos,
        veh_net_id: car.net_id,
        seat_idx: 0,
        veh_pos: car.pos,
        vel: car.vel,
        ..Default::default()
    };
    let start = Instant::now();
    let limit = MAX_RELAY_EXTRAPOLATION_MS;
    for age in [limit - 1, limit, limit + 200] {
        let relayed = resample_vehicle_state(&car, age);
        let seated = resample_player_state(&driver, age);
        assert_eq!(relayed.pos, seated.veh_pos);
        let mut buf = VehicleInterpBuffer::new(car.rot_quat);
        buf.push_server_sample(
            start,
            relayed.pos,
            relayed.rot_quat,
            relayed.vel,
            relayed.ang_vel,
            relayed.steer_angle,
            Duration::from_millis(40),
        );
        let late = buf
            .sample_at(start + Duration::from_millis(250), 0.0)
            .unwrap();
        let extra = late.pos[0] - seated.veh_pos[0];
        let angle = quat_angle_between_rad(relayed.rot_quat, late.rot_quat);
        eprintln!("age={age}ms extra={extra:.3}m turn={angle:.3}rad");
        if age < limit {
            assert!((extra - 5.0).abs() < 0.001 && (angle - 0.25).abs() < 0.002);
        } else {
            assert!(
                extra.abs() < 0.001 && angle < 0.002,
                "extrapolated a capped pose by {extra} m and {angle} rad"
            );
            assert_eq!(relayed.vel, seated.vel);
        }
    }
}

#[test]
fn local_vehicle_motion_does_not_project_residual_motion_from_an_unchanged_pose() {
    let now = Instant::now();
    let prev = LocalVehicleMotion {
        ptr: 0x1000,
        at: now,
        pos: [-5352., 3420., 66.],
        rot_quat: yaw(0.7),
        vel: [18., 0., 0.],
        ang_vel: [0., 0., 0.4],
    };
    let at = now + Duration::from_millis(33);
    let stopped = prev.velocities_to(prev.ptr, at, prev.pos, prev.rot_quat, [0.; 3]);
    assert_eq!(
        stopped,
        ([0.; 3], [0.; 3]),
        "two identical poses should not keep predicting forward"
    );
    let (rolling, turning) = prev.velocities_to(
        prev.ptr,
        at,
        [prev.pos[0] + 0.5, prev.pos[1], prev.pos[2]],
        prev.rot_quat,
        [0.; 3],
    );
    assert!(rolling[0] > 15.);
    assert_eq!(
        turning, [0.; 3],
        "straight motion must not inherit the previous turn"
    );
    let (stationary, spin) = prev.velocities_to(prev.ptr, at, prev.pos, yaw(0.73), [0.; 3]);
    assert_eq!(stationary, [0.; 3], "turning in place must not slide");
    assert!(spin[2] > 0.);
}

#[test]
fn local_vehicle_motion_does_not_stop_on_a_repeated_read_when_physics_is_still_moving() {
    let now = Instant::now();
    let prev = LocalVehicleMotion {
        ptr: 0x1000,
        at: now,
        pos: [1., 2., 3.],
        rot_quat: yaw(0.),
        vel: [18., 0., 0.],
        ang_vel: [0.; 3],
    };
    let (vel, _) = prev.velocities_to(
        prev.ptr,
        now + Duration::from_millis(33),
        prev.pos,
        prev.rot_quat,
        [18., 0., 0.],
    );
    assert!(vel[0] > 0.);
}

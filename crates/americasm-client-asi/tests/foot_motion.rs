use std::time::{Duration, Instant};

use americasm::world_sync::blocked_foot_velocity;

// Positions and velocities at the motel, translated to the first step.
// A foot against the wall continues to report movement into the wall.
#[test]
fn packets_follow_the_observed_slide_along_a_wall() {
    let tape = [
        (0, 0.0000, 0.0000, -0.0001, 1.1996),
        (32138, 0.0164, 0.0093, -0.0001, 1.2008),
        (65183, 0.0335, 0.0186, 0.0255, 1.1557),
        (99632, 0.0506, 0.0281, 0.0115, 1.1784),
        (133419, 0.0677, 0.0374, 0.0253, 1.1546),
        (166353, 0.0843, 0.0467, 0.0247, 1.1543),
        (198811, 0.1014, 0.0559, 0.0245, 1.1560),
        (235453, 0.1200, 0.0657, -0.0001, 1.2024),
        (264886, 0.1366, 0.0750, 0.0264, 1.1510),
        (300730, 0.1540, 0.0847, 0.0098, 1.1833),
        (332861, 0.1710, 0.0940, 0.0244, 1.1544),
        (367896, 0.1883, 0.1035, 0.0118, 1.1798),
        (399283, 0.2054, 0.1127, 0.0258, 1.1552),
        (432378, 0.2215, 0.1217, 0.0244, 1.1544),
    ];
    let mut anchor = None;
    let start = Instant::now();
    let mut worst = 0.0_f32;
    for (us, x, y, vx, vy) in tape {
        let v = [vx, vy, 0.07];
        let (sent, next) =
            blocked_foot_velocity([x, y, 1.], v, anchor, start + Duration::from_micros(us));
        anchor = Some(next);
        if us < 95_000 {
            assert_eq!(sent, v);
        }
        if us >= 165_000 {
            worst = worst.max((sent[0] - 0.512).hypot(sent[1] - 0.282));
        }
        assert_eq!(sent[2], 0.07);
    }
    println!(
        "wall slide worst velocity error {worst:.3} m/s, 120ms projection {:.3} m",
        worst * 0.12
    );
    assert!(worst < 0.08);
    // Turning away immediately recovers the normal walk.
    let clear = [-1.2, 0.0, 0.0];
    let (v, _) = blocked_foot_velocity(
        [0.1815, 0.1217, 1.],
        clear,
        anchor,
        start + Duration::from_micros(465711),
    );
    assert_eq!(v, clear);
}

#[test]
fn a_single_offset_jump_turn_or_delay_never_creates_a_sideways_walk() {
    let start = Instant::now();
    let mut anchor = None;
    for (ms, pos, vel) in [
        (0, [0., 0., 1.], [0., 1.2, 0.]),
        (33, [0.017, 0.009, 1.], [0., 1.2, 0.]),
        (66, [0.034, 0.018, 1.], [0., 1.2, 0.]),
        (99, [0.051, 0.027, 1.], [0., 1.2, 0.]),
        (132, [0.068, 0.036, 1.2], [0., 1.2, 3.8]),
        (165, [0.085, 0.045, 1.4], [0., 1.2, 3.2]),
        (582, [0.30, 0.16, 1.], [0., 1.2, 0.]),
        (615, [0.317, 0.169, 1.], [1.2, 0., 0.]),
        (648, [-50., 3., 1.], [1.2, 0., 0.]),
        (681, [-50., 3., 1.], [0.; 3]),
    ] {
        let (sent, next) =
            blocked_foot_velocity(pos, vel, anchor, start + Duration::from_millis(ms));
        anchor = Some(next);
        assert_eq!(sent, vel, "at {ms}ms");
    }
}

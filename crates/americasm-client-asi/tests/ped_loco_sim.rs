//! Drives the remote-ped locomotion planner with realistic network targets and counts what the
//! game would be asked to do: move-task re-issues (each restarts the native locomotion), gait
//! changes (walk/run/sprint animation switches) and stops.
//!
//! The engine is modelled as "the ped ends up where we put it, then moves by the velocity we
//! wrote": the planner's own outputs drive it, so the counts reflect the planner's decisions.

use std::time::{Duration, Instant};

use americasm::locomotion::{
    GaitTier, LocomotionCommand, RemotePedLocoState, gait_with_hysteresis,
    plan_remote_ped_locomotion,
};

struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn noise(&mut self, amp: f32) -> f32 {
        (self.unit() * 2.0 - 1.0) * amp
    }
}

#[derive(Debug, Default)]
struct Counts {
    go_to: u32,
    gait_changes: u32,
    stops: u32,
    snaps: u32,
    max_drift_m: f32,
}

/// `speed_at(t)` is the sender's speed along +X; `noise` is the jitter of the speed the sender's
/// engine reports (foot-plant cadence makes it wobble by about +-0.1 m/s).
fn drive(seconds: f32, speed_at: impl Fn(f32) -> f32, noise: f32, seed: u64) -> Counts {
    let t0 = Instant::now();
    let dt = 1.0 / 60.0;
    let mut rng = Rng(seed);
    let mut st = RemotePedLocoState::with_initial_heading(-std::f32::consts::FRAC_PI_2);
    let mut engine = [0.0f32, 0.0, 10.0];
    let mut target_x = 0.0f32;
    let mut last_gait = GaitTier::Idle;
    let mut c = Counts::default();
    let frames = (seconds / dt) as u32;
    for k in 0..frames {
        let t = k as f32 * dt;
        let v = speed_at(t).max(0.0);
        target_x += v * dt;
        let vel = [
            if v > 0.0 {
                (v + rng.noise(noise)).max(0.0)
            } else {
                0.0
            },
            0.0,
            0.0,
        ];
        let target = [target_x + rng.noise(0.02), rng.noise(0.02), 10.0];
        let now = t0 + Duration::from_secs_f32(t);
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            engine,
            -std::f32::consts::FRAC_PI_2,
            target,
            -std::f32::consts::FRAC_PI_2,
            vel,
            dt,
            false,
            now,
        );
        let (placed, wrote_vel) = match cmd {
            LocomotionCommand::GoToPoint {
                damped_pos,
                tracking_vel_xy,
                ..
            } => {
                c.go_to += 1;
                (damped_pos.unwrap_or(engine), tracking_vel_xy)
            }
            LocomotionCommand::HoldNativeTask {
                damped_pos,
                tracking_vel_xy,
                ..
            } => (damped_pos.unwrap_or(engine), tracking_vel_xy),
            LocomotionCommand::StopAt { .. } => {
                c.stops += 1;
                (engine, Some([0.0, 0.0]))
            }
            LocomotionCommand::AchieveHeading { .. } => (engine, None),
            LocomotionCommand::HardSnap { pos, .. } => {
                c.snaps += 1;
                (pos, Some([0.0, 0.0]))
            }
        };
        if st.last_gait != last_gait {
            c.gait_changes += 1;
            last_gait = st.last_gait;
        }
        let w = wrote_vel.unwrap_or([0.0, 0.0]);
        engine = [placed[0] + w[0] * dt, placed[1] + w[1] * dt, placed[2]];
        let drift = (engine[0] - target[0]).hypot(engine[1] - target[1]);
        if t > 1.0 {
            c.max_drift_m = c.max_drift_m.max(drift);
        }
    }
    c
}

#[test]
fn ped_locomotion_task_and_gait_churn() {
    // (name, speed profile, reported-speed noise, gait changes a player would really make)
    type Case = (&'static str, Box<dyn Fn(f32) -> f32>, f32, u32);
    let cases: [Case; 5] = [
        ("walk 1.8 m/s", Box::new(|_| 1.8), 0.1, 1),
        (
            "jog near walk/run line 2.15",
            Box::new(|t| 2.15 + 0.08 * (t * 1.3).sin()),
            0.1,
            1,
        ),
        (
            "run near run/sprint line 4.65",
            Box::new(|t| 4.65 + 0.1 * (t * 0.9).sin()),
            0.15,
            1,
        ),
        ("sprint 6.5 m/s", Box::new(|_| 6.5), 0.15, 1),
        (
            "walk, run, sprint, stop",
            Box::new(|t| match t {
                t if t < 2.0 => 1.8,
                t if t < 4.0 => 3.5,
                t if t < 6.0 => 6.5,
                _ => 0.0,
            }),
            0.1,
            4,
        ),
    ];
    println!(
        "\n{:<32} {:>8} {:>7} {:>6} {:>6} {:>8}",
        "case (8 s)", "tasks/s", "gaits", "stops", "snaps", "drift m"
    );
    for (i, (name, f, noise, real_gait_changes)) in cases.iter().enumerate() {
        let c = drive(8.0, f, *noise, 0x51ed_2701 + i as u64);
        println!(
            "{:<32} {:>8.2} {:>7} {:>6} {:>6} {:>8.2}",
            name,
            c.go_to as f32 / 8.0,
            c.gait_changes,
            c.stops,
            c.snaps,
            c.max_drift_m
        );
        // Before gait hysteresis, a speed on a boundary flipped the gait ~190 times in 8 s and
        // re-issued the move task ~23 times a second.
        assert_eq!(c.gait_changes, *real_gait_changes, "{name}: gait flapping");
        assert!(c.go_to as f32 / 8.0 <= 2.5, "{name}: move task churn {c:?}");
        assert_eq!(c.snaps, 0, "{name}");
        assert!(c.max_drift_m < 0.25, "{name}: drift {c:?}");
    }
}

#[test]
fn gait_hysteresis_holds_on_boundaries_and_follows_clear_changes() {
    use GaitTier::{Idle, Run, Sprint, Walk};
    // Inside the band the current gait stays.
    assert_eq!(gait_with_hysteresis(2.3, Walk), Walk);
    assert_eq!(gait_with_hysteresis(2.0, Run), Run);
    assert_eq!(gait_with_hysteresis(4.8, Run), Run);
    assert_eq!(gait_with_hysteresis(4.5, Sprint), Sprint);
    assert_eq!(gait_with_hysteresis(0.25, Idle), Idle);
    assert_eq!(gait_with_hysteresis(0.15, Walk), Walk);
    // Clearly past the boundary it changes.
    assert_eq!(gait_with_hysteresis(2.5, Walk), Run);
    assert_eq!(gait_with_hysteresis(1.8, Run), Walk);
    assert_eq!(gait_with_hysteresis(5.0, Run), Sprint);
    assert_eq!(gait_with_hysteresis(0.3, Idle), Walk);
    assert_eq!(gait_with_hysteresis(0.1, Walk), Idle);
    // Skipping a gait (standing to sprint, sprint to stop) is immediate.
    assert_eq!(gait_with_hysteresis(6.0, Idle), Sprint);
    assert_eq!(gait_with_hysteresis(0.0, Sprint), Idle);
    assert_eq!(gait_with_hysteresis(3.0, Idle), Run);
}

/// What one in-game frame of a remote ped looks like, as measured read-only on the live game
/// (orbit bots at 3 m/s, ~21 FPS): the engine first moves the ped by its own walk step (about
/// half the network speed, +-5 cm per frame, ignoring the velocity we write), then our sync
/// writes the position that is rendered.
struct EngineModel {
    /// Engine walk speed as a share of the network speed.
    mover_share: f32,
    /// Per-frame noise of the engine step (m, uniform +-; in-game sd 0.033-0.038 m).
    step_noise_m: f32,
    /// A standing ped the engine keeps pinned here (obstacle / stand-still task), if any.
    pinned_at: Option<[f32; 2]>,
}

struct Visible {
    /// Coefficient of variation of the rendered per-frame speed while walking (%).
    speed_cv_pct: f32,
    /// Mean rendered speed (m/s).
    mean_speed: f32,
    /// Largest rendered distance from the network position (m).
    max_off_m: f32,
    /// Rendered movement of a standing ped (sum of per-frame steps, m).
    standing_travel_m: f32,
}

/// Runs the planner against [`EngineModel`] for `seconds` of an orbit (radius 4 m, `speed`
/// m/s; 0 = standing at the orbit start) at a jittery ~21 FPS and measures what is rendered.
fn render_against_engine(speed: f32, model: &EngineModel, seconds: f32, seed: u64) -> Visible {
    let t0 = Instant::now();
    let mut rng = Rng(seed);
    let mut st = RemotePedLocoState::with_initial_heading(0.0);
    let radius = 4.0f32;
    let omega = speed / radius;
    let target_at = |t: f32| {
        let a = omega * t;
        [radius * a.cos(), radius * a.sin(), 10.0]
    };
    let vel_at = |t: f32| {
        let a = omega * t;
        [-speed * a.sin(), speed * a.cos(), 0.0]
    };
    let mut shown = target_at(0.0);
    let mut t = 0.0f32;
    let mut steps = Vec::new();
    let (mut max_off, mut standing_travel) = (0.0f32, 0.0f32);
    while t < seconds {
        let dt = 0.047 + rng.noise(0.008);
        t += dt;
        let target = target_at(t);
        let vel = vel_at(t);
        // Engine step from what was rendered last frame.
        let engine = match model.pinned_at {
            Some(p) => [p[0], p[1], shown[2]],
            None => {
                let (dx, dy) = (target[0] - shown[0], target[1] - shown[1]);
                let d = dx.hypot(dy).max(1e-6);
                let step =
                    (speed * model.mover_share * dt + rng.noise(model.step_noise_m)).max(0.0);
                let step = step.min(d);
                [shown[0] + dx / d * step, shown[1] + dy / d * step, shown[2]]
            }
        };
        let heading = (-vel[0]).atan2(vel[1]);
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            engine,
            heading,
            target,
            heading,
            vel,
            dt,
            false,
            t0 + Duration::from_secs_f32(t),
        );
        let placed = match cmd {
            LocomotionCommand::GoToPoint { damped_pos, .. }
            | LocomotionCommand::HoldNativeTask { damped_pos, .. } => damped_pos.unwrap_or(engine),
            LocomotionCommand::HardSnap { pos, .. } => pos,
            LocomotionCommand::StopAt { .. } | LocomotionCommand::AchieveHeading { .. } => engine,
        };
        let step = (placed[0] - shown[0]).hypot(placed[1] - shown[1]);
        if t > 1.0 {
            steps.push(step / dt);
            max_off = max_off.max((placed[0] - target[0]).hypot(placed[1] - target[1]));
            standing_travel += step;
        }
        shown = placed;
    }
    let mean = steps.iter().sum::<f32>() / steps.len() as f32;
    let var = steps.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / steps.len() as f32;
    Visible {
        speed_cv_pct: if mean > 0.0 {
            var.sqrt() / mean * 100.0
        } else {
            0.0
        },
        mean_speed: mean,
        max_off_m: max_off,
        standing_travel_m: standing_travel,
    }
}

#[test]
fn remote_walk_renders_smoothly_against_a_slow_engine_walk() {
    // In-game (before): rendered speed CV 18-19 % for orbit bots at 3 m/s (the model: 20 %).
    let engine = EngineModel {
        mover_share: 0.45,
        step_noise_m: 0.066,
        pinned_at: None,
    };
    let runs: Vec<(f32, Visible)> = [1.6f32, 3.0, 6.5]
        .into_iter()
        .enumerate()
        .map(|(i, speed)| {
            (
                speed,
                render_against_engine(speed, &engine, 20.0, 0xa11c_e000 + i as u64),
            )
        })
        .collect();
    for (speed, v) in &runs {
        println!(
            "walk {speed:.1} m/s: rendered speed {:.2} m/s, CV {:.1} %, max off target {:.2} m",
            v.mean_speed, v.speed_cv_pct, v.max_off_m
        );
    }
    for (speed, v) in runs {
        // Before: CV 34.7 / 20.0 / 8.5 % and up to 0.21 / 0.34 / 0.60 m off the network path.
        assert!(
            v.speed_cv_pct < 5.0,
            "{speed} m/s: CV {:.1} %",
            v.speed_cv_pct
        );
        assert!(
            (v.mean_speed - speed).abs() < 0.1 * speed,
            "{speed} m/s: {:.2}",
            v.mean_speed
        );
        assert!(v.max_off_m < 0.05, "{speed} m/s: off {:.2} m", v.max_off_m);
    }
}

#[test]
fn standing_remote_ped_does_not_vibrate_when_the_engine_holds_it() {
    // In-game (before): a standing mirror bot 0.32 m from its network spot, which the engine
    // would not let it reach, was pulled 7 cm and pushed back every frame (model before: 1.52 m
    // of drawn travel in 9 s).
    let target = [4.0f32, 0.0];
    let engine = EngineModel {
        mover_share: 0.0,
        step_noise_m: 0.0,
        pinned_at: Some([target[0] + 0.236, target[1] + 0.214]),
    };
    let v = render_against_engine(0.0, &engine, 10.0, 0x5eed);
    println!(
        "standing, pinned 0.32 m off: rendered travel {:.2} m in 9 s",
        v.standing_travel_m
    );
    assert!(
        v.standing_travel_m < 0.01,
        "travel {:.2} m",
        v.standing_travel_m
    );
}

#[test]
fn a_standing_avatar_that_does_not_turn_gets_its_heading_set() {
    // Live 2026-12-10: an avatar stopped facing 82 degrees off its player and stayed there,
    // because the planner compared against the heading it last asked for, not the ped's own.
    let t0 = Instant::now();
    let mut st = RemotePedLocoState::with_initial_heading(0.0);
    let pos = [0.0f32, 0.0, 10.0];
    let stuck_heading = -1.44f32;
    let mut turns = 0;
    let mut snapped_at = None;
    for k in 0..200u32 {
        let now = t0 + Duration::from_millis(u64::from(k) * 16);
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            pos,
            stuck_heading,
            pos,
            0.0,
            [0.0; 3],
            0.016,
            false,
            now,
        );
        if let LocomotionCommand::AchieveHeading { heading, snap } = cmd {
            assert_eq!(heading, 0.0);
            turns += 1;
            if snap {
                snapped_at = Some(turns);
                break;
            }
        }
    }
    assert_eq!(snapped_at, Some(5), "4 turn tasks, then the heading is set");

    // Once it faces the right way, no more turns.
    let mut st = RemotePedLocoState::with_initial_heading(0.0);
    for k in 0..100u32 {
        let now = t0 + Duration::from_millis(u64::from(k) * 16);
        let cmd =
            plan_remote_ped_locomotion(&mut st, pos, 0.05, pos, 0.0, [0.0; 3], 0.016, false, now);
        assert!(!matches!(cmd, LocomotionCommand::AchieveHeading { .. }));
    }
}

/// The engine has already walked half a step before the script tick. A single
/// corrected sample must not make an otherwise steady sprint run backwards,
/// nor cause a pop when the error falls back below the exact-follow radius.
fn sprint_with_corrections(fps: u32, residual: impl Fn(u32) -> f32, drop_velocity: bool) -> (f32, f32, u32, f32) {
    let t0 = Instant::now();
    let mut st = RemotePedLocoState::with_initial_heading(0.0);
    let dt = 1.0 / fps as f32;
    let speed = 6.5;
    let mut shown = -5310.0;
    let (mut min_speed, mut max_speed, mut stops, mut end_error) = (speed, speed, 0, 0.0);
    for frame in 1..=4 * fps {
        let t = frame as f32 * dt;
        let x = -5310.0 + speed * t + residual(frame);
        let vx = if drop_velocity && (frame % 14 < 2) { 0.0 } else { speed };
        let engine = [shown + 0.45 * speed * dt, 3300.0, 67.0];
        let cmd = plan_remote_ped_locomotion(
            &mut st, engine, 0.0, [x, 3300.0, 67.0], 0.0, [vx, 0.0, 0.0], dt,
            false, t0 + Duration::from_secs_f32(t),
        );
        let placed = match cmd {
            LocomotionCommand::GoToPoint { damped_pos, .. }
            | LocomotionCommand::HoldNativeTask { damped_pos, .. } => damped_pos.unwrap_or(engine),
            LocomotionCommand::StopAt { .. } => {
                stops += 1;
                engine
            }
            LocomotionCommand::AchieveHeading { .. } => engine,
            LocomotionCommand::HardSnap { .. } => panic!("a short correction is not a teleport"),
        };
        if frame > 2 {
            let v = (placed[0] - shown) / dt;
            min_speed = f32::min(min_speed, v);
            max_speed = f32::max(max_speed, v);
        }
        shown = placed[0];
        end_error = (x - shown).abs();
    }
    (min_speed, max_speed, stops, end_error)
}

#[test]
fn forward_sprint_survives_a_late_position_correction() {
    for fps in [60, 35, 21, 120] {
        // Position revised backwards by 50 ms for up to 80 ms, then restored.
        let (min, max, _, end) = sprint_with_corrections(fps, |f| {
            if (fps..=fps + fps / 13).contains(&f) { -0.325 } else { 0.0 }
        }, false);
        println!("{fps} fps late sample: {min:.2}..{max:.2} m/s, residual {end:.4} m");
        assert!(min >= 0.0 && max < 13.0 && end < 0.01);
    }
}

#[test]
fn closing_a_gap_does_not_pop_back_into_exact_follow() {
    for fps in [60, 35, 21, 120] {
        let (min, max, _, end) = sprint_with_corrections(fps, |f| {
            if f >= fps { 1.5 } else { 0.0 }
        }, false);
        println!("{fps} fps gap: {min:.2}..{max:.2} m/s, residual {end:.4} m");
        assert!(min >= 0.0 && max < 14.0 && end < 0.01);
    }
}

#[test]
fn zero_speed_samples_during_forward_progress_do_not_restart_the_legs() {
    for fps in [60, 35, 21, 120] {
        let (min, max, stops, end) = sprint_with_corrections(fps, |_| 0.0, true);
        println!("{fps} fps velocity gaps: {min:.2}..{max:.2} m/s, {stops} stops, residual {end:.4} m");
        assert_eq!(stops, 0);
        assert!(min > 5.0 && max < 8.0 && end < 0.01);
    }
}

/// Short section of an orbit in the two-peer game test, translated to the
/// origin. The relay's interpolated velocity fades out before the two zeros,
/// while the positions keep advancing. Speeds are in m/s and times in us.
#[test]
fn interpolated_velocity_dropout_on_a_curve_preserves_momentum() {
    let samples: [(u64, f32, f32, f32, f32); 15] = [
        (0, 0.00000, 0.00000, 4.5406, -4.6578),
        (33197, 0.14630, -0.16280, 4.3344, -4.8383),
        (66671, 0.28150, -0.32980, 4.1531, -5.0062),
        (100240, 0.41300, -0.50780, 3.9469, -5.1688),
        (134583, 0.53100, -0.69160, 3.5938, -5.4062),
        (167392, 0.62400, -0.85150, 2.2465, -3.7652),
        (202570, 0.70100, -0.99460, 0.0000, 0.0000),
        (234643, 0.77900, -1.14960, 0.0000, 0.0000),
        (268425, 0.91040, -1.45430, 2.1117, -5.1000),
        (302015, 0.98660, -1.67380, 2.0941, -6.1477),
        (333842, 1.04570, -1.87420, 1.7652, -6.2559),
        (366691, 1.09900, -2.08350, 1.5203, -6.3203),
        (399625, 1.14200, -2.29250, 1.2734, -6.3809),
        (433965, 1.17650, -2.51050, 1.0078, -6.4207),
        (467083, 1.19900, -2.72830, 0.7422, -6.4605),
    ];
    let mut st = RemotePedLocoState::default();
    let t0 = Instant::now();
    let mut shown = [0.0; 3];
    let mut last_time = 0;
    let (mut low, mut high, mut stops) = (6.5_f32, 6.5_f32, 0);
    for (us, x, y, vx, vy) in samples {
        let dt = Duration::from_micros(us - last_time).as_secs_f32();
        let cmd = plan_remote_ped_locomotion(
            &mut st, shown, 0.0, [x, y, 0.0], 0.0, [vx, vy, 0.0],
            dt, false, t0 + Duration::from_micros(us),
        );
        let placed = match cmd {
            LocomotionCommand::GoToPoint { damped_pos, .. }
            | LocomotionCommand::HoldNativeTask { damped_pos, .. } => damped_pos.unwrap_or(shown),
            _ => { stops += 1; shown }
        };
        if dt > 0.0 {
            let speed = (placed[0] - shown[0]).hypot(placed[1] - shown[1]) / dt;
            low = low.min(speed);
            high = high.max(speed);
        }
        shown = placed;
        last_time = us;
    }
    println!("curve with missing velocity: {low:.2}..{high:.2} m/s, {stops} stops");
    assert_eq!(stops, 0);
    assert!(low > 3.0 && high < 10.0);
    assert!((shown[0] - 1.199).hypot(shown[1] + 2.7283) < 0.04);
}

// From a 30 Hz remote sprint, expressed relative to the centre of the turn.
// The fifth position was late. The measured direction never reversed.
#[test]
fn one_late_sample_during_a_turn_does_not_make_a_forward_runner_step_back() {
    let tape = [
        (0, 3.3052, -3.0805, -3.9344, -5.1742),
        (32153, 3.1622, -3.2315, -4.1977, -4.9445),
        (65747, 2.9864, -3.3701, -4.7188, -4.4688),
        (99145, 2.8262, -3.5225, -4.7188, -4.4688),
        (132612, 2.9228, -3.4245, -0.8258, -0.7820),
        (166175, 2.5713, -3.6845, -3.5754, -2.5418),
        (199871, 2.2793, -3.8877, -5.3906, -3.6328),
        (232542, 2.0904, -3.9912, -5.5859, -3.3223),
    ];
    let mut st = RemotePedLocoState::default();
    let t0 = Instant::now();
    let mut shown = [tape[0].1, tape[0].2, 0.0];
    let mut last_time = 0;
    let (mut low, mut high) = (6.5_f32, 6.5_f32);
    for (us, x, y, vx, vy) in tape {
        let dt = if us == 0 {
            0.033
        } else {
            (us - last_time) as f32 * 1e-6
        };
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            shown,
            0.,
            [x, y, 0.],
            0.,
            [vx, vy, 0.],
            dt,
            false,
            t0 + Duration::from_micros(us),
        );
        let placed = match cmd {
            LocomotionCommand::GoToPoint {
                damped_pos: Some(pos),
                ..
            }
            | LocomotionCommand::HoldNativeTask {
                damped_pos: Some(pos),
                ..
            } => pos,
            _ => panic!("a moving sample lost its tracking position"),
        };
        if us > 0 {
            let speed =
                ((placed[0] - shown[0]) * vx + (placed[1] - shown[1]) * vy) / (dt * vx.hypot(vy));
            low = low.min(speed);
            high = high.max(speed);
        }
        shown = placed;
        last_time = us;
    }
    println!("late curve sample {low:.3}..{high:.3} m/s");
    assert!(low >= -0.001 && high < 10.0);
}

#[test]
fn an_early_velocity_flip_preserves_the_last_outward_stride() {
    // Recorded long11d Turn 1 at 30 Hz: position was still travelling west when
    // velocity flipped east. Include the actual engine drift on the disagreement frame.
    let mut st = RemotePedLocoState::default();
    let start = Instant::now();
    let mut shown = Vec::new();
    for (us, dt, x, y, target, vx) in [
        (0, 0.036_047_5, -5357.417, 3495.0735, -5357.59, -6.5),
        (31_300, 0.031_300_3, -5357.59, 3495.0874, -5357.778, -3.9),
        (68_897, 0.037_596_8, -5357.836, 3495.0527, -5357.894, 6.5),
        (97_536, 0.028_639, -5357.714, 3495.0535, -5357.713, 6.5),
    ] {
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            [x, y, 0.],
            0.,
            [target, 3495.0874, 0.],
            0.,
            [vx, 0., 0.],
            dt,
            false,
            start + Duration::from_micros(us),
        );
        let pos = match cmd {
            LocomotionCommand::GoToPoint {
                damped_pos: Some(pos),
                ..
            }
            | LocomotionCommand::HoldNativeTask {
                damped_pos: Some(pos),
                ..
            } => pos,
            _ => panic!("expected an uninterrupted stride, got {cmd:?}"),
        };
        shown.push(pos[0]);
    }
    assert!(shown[2] < shown[1] - 0.05, "turned too early: {shown:?}");
    assert!(shown[3] > shown[2] + 0.10, "missed the turn: {shown:?}");
    assert!(
        (shown[2] + 5357.894).abs() < 0.002,
        "missed the apex: {shown:?}"
    );
}

#[test]
fn a_coasted_apex_frame_within_3mm_does_not_overshoot_on_reversal() {
    // Recorded long12a Turn 4 at 30 Hz: coasting on frame 1 leaves self.shown
    // 2.56 cm ahead of self.target, so on frame 2 target is 3 mm behind shown
    // (same sign as the reversed -6.5 m/s velocity). The planner must still land
    // on the apex target rather than jumping 14.85 cm past it.
    let mut st = RemotePedLocoState::default();
    let start = Instant::now();
    let mut shown = Vec::new();
    for (us, dt, ex, ey, tx, ty, vx) in [
        (0, 0.034_268_3, -5351.972, 3495.0784, -5351.793, 3495.0874, 6.5),
        (32_610, 0.032_609_8, -5351.7456, 3495.0771, -5351.6206, 3495.0874, 1.95),
        (70_590, 0.037_979_8, -5351.543, 3495.0676, -5351.598, 3495.0874, -6.5),
        (101_170, 0.030_58, -5351.701, 3495.0637, -5351.799, 3495.0874, -6.5),
    ] {
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            [ex, ey, 0.],
            0.,
            [tx, ty, 0.],
            0.,
            [vx, 0., 0.],
            dt,
            false,
            start + Duration::from_micros(us),
        );
        let pos = match cmd {
            LocomotionCommand::GoToPoint {
                damped_pos: Some(pos),
                ..
            }
            | LocomotionCommand::HoldNativeTask {
                damped_pos: Some(pos),
                ..
            } => pos,
            _ => panic!("expected an uninterrupted stride, got {cmd:?}"),
        };
        shown.push(pos[0]);
    }
    assert!(
        (shown[2] + 5351.598).abs() < 0.002,
        "overshot coasted apex on reversal: {shown:?}"
    );
    assert!(
        (shown[3] + 5351.799).abs() < 0.002,
        "residual overshoot on frame after reversal: {shown:?}"
    );
}

#[test]
fn a_sharp_90_degree_corner_does_not_overshoot_into_new_heading() {
    for fps in [20, 30, 60, 120] {
        let dt = 1.0 / fps as f32;
        let step = 6.5 * dt;
        let start = Instant::now();
        let mut st = RemotePedLocoState::default();
        let _ = plan_remote_ped_locomotion(
            &mut st,
            [0., 0., 0.],
            0.,
            [step, 0., 0.],
            0.,
            [6.5, 0., 0.],
            dt,
            false,
            start,
        );
        let corner_target = [step + 0.5 * step, 0.5 * step, 0.];
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            [step, 0., 0.],
            0.,
            corner_target,
            std::f32::consts::FRAC_PI_2,
            [0., 6.5, 0.],
            dt,
            false,
            start + Duration::from_secs_f32(dt),
        );
        let pos = match cmd {
            LocomotionCommand::GoToPoint {
                damped_pos: Some(pos),
                ..
            }
            | LocomotionCommand::HoldNativeTask {
                damped_pos: Some(pos),
                ..
            } => pos,
            _ => panic!("expected tracking pos on 90 deg corner at {fps} Hz: {cmd:?}"),
        };
        let err = (pos[0] - corner_target[0]).hypot(pos[1] - corner_target[1]);
        assert!(
            err < 0.002,
            "{fps} Hz 90 deg corner overshot by {err:.4} m: {pos:?} vs {corner_target:?}"
        );
    }
}

#[test]
fn an_early_velocity_flip_cannot_snap_a_blocked_or_oversized_stride() {
    for fps in [20, 30, 60, 120] {
        let dt = 1.0 / fps as f32;
        let start = Instant::now();
        for (engine, x) in [(0.8, -3.0 * dt), (0.0, -14.0 * dt)] {
            let mut st = RemotePedLocoState::default();
            let _ = plan_remote_ped_locomotion(
                &mut st,
                [0.; 3],
                0.,
                [0.; 3],
                0.,
                [-6., 0., 0.],
                dt,
                false,
                start,
            );
            let cmd = plan_remote_ped_locomotion(
                &mut st,
                [engine, 0., 0.],
                0.,
                [x, 0., 0.],
                0.,
                [6., 0., 0.],
                dt,
                false,
                start + Duration::from_secs_f32(dt),
            );
            match cmd {
                LocomotionCommand::GoToPoint {
                    damped_pos: Some(pos),
                    ..
                }
                | LocomotionCommand::HoldNativeTask {
                    damped_pos: Some(pos),
                    ..
                } => {
                    assert!(
                        pos[0] > 0.,
                        "{fps} Hz, engine {engine}, target {x}, got {pos:?}"
                    );
                }
                _ => panic!("unexpected correction at {fps} Hz: {cmd:?}"),
            }
        }
        // Straight-line extrapolation rollback control (same velocity direction)
        // must still be damped/held rather than snapping backward.
        let mut st = RemotePedLocoState::default();
        let _ = plan_remote_ped_locomotion(
            &mut st,
            [0.; 3],
            0.,
            [0.; 3],
            0.,
            [6.5, 0., 0.],
            dt,
            false,
            start,
        );
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            [0.; 3],
            0.,
            [-0.15, 0., 0.],
            0.,
            [6.5, 0., 0.],
            dt,
            false,
            start + Duration::from_secs_f32(dt),
        );
        match cmd {
            LocomotionCommand::GoToPoint {
                damped_pos: Some(pos),
                ..
            }
            | LocomotionCommand::HoldNativeTask {
                damped_pos: Some(pos),
                ..
            } => {
                assert!(
                    pos[0] >= -0.001,
                    "{fps} Hz straight rollback snapped backward: {pos:?}"
                );
            }
            _ => panic!("unexpected straight rollback command at {fps} Hz: {cmd:?}"),
        }
    }
}

#[test]
fn a_real_direction_change_and_stop_are_not_delayed_by_a_stray_pose_guard() {
    let mut st = RemotePedLocoState::default();
    let t0 = Instant::now();
    let mut shown = [0.; 3];
    for (i, (x, vx)) in [
        (0., 6.5),
        (0.2145, 6.5),
        (0.0, -6.5),
        (-0.2145, -6.5),
        (-0.2145, 0.),
    ]
    .into_iter()
    .enumerate()
    {
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            shown,
            0.,
            [x, 0., 0.],
            0.,
            [vx, 0., 0.],
            0.033,
            false,
            t0 + Duration::from_millis(i as u64 * 33),
        );
        if vx == 0. {
            assert!(matches!(cmd, LocomotionCommand::StopAt { .. }));
        } else {
            shown = match cmd {
                LocomotionCommand::GoToPoint {
                    damped_pos: Some(pos),
                    ..
                }
                | LocomotionCommand::HoldNativeTask {
                    damped_pos: Some(pos),
                    ..
                } => pos,
                _ => panic!("expected a moving sample"),
            };
            assert!((shown[0] - x).abs() < 0.001);
        }
    }
}

// At 30 Hz a single held pose followed by a half-metre update used to
// re-enter exact follow, briefly doubling or tripling the runner's speed.
#[test]
fn accelerating_out_of_a_network_hold_does_not_snap_a_half_metre() {
    for fps in [21, 30, 60, 120] {
        let t0 = Instant::now();
        let dt = 1.0 / fps as f32;
        let mut st = RemotePedLocoState::default();
        let mut shown = [0.; 3];
        let mut peak = 0.0_f32;
        let mut final_error = 0.0;
        for i in 0..=fps {
            let (x, vx) = match i {
                0 => (0., 6.5),
                1 => (0., 0.),
                _ => (0.5 + (i - 2) as f32 * dt * 6.5, 6.5),
            };
            let cmd = plan_remote_ped_locomotion(
                &mut st,
                shown,
                0.,
                [x, 0., 0.],
                0.,
                [vx, 0., 0.],
                dt,
                false,
                t0 + Duration::from_secs_f32(i as f32 * dt),
            );
            let step = match cmd {
                LocomotionCommand::GoToPoint {
                    damped_pos: Some(pos),
                    ..
                }
                | LocomotionCommand::HoldNativeTask {
                    damped_pos: Some(pos),
                    ..
                } => pos,
                LocomotionCommand::StopAt { .. } if i == 1 => shown,
                _ => panic!("unexpected restart command {cmd:?}"),
            };
            peak = peak.max((step[0] - shown[0]) / dt);
            shown = step;
            final_error = (x - shown[0]).abs();
        }
        println!("{fps} fps late restart: {peak:.2} m/s, residual {final_error:.4} m");
        assert!(peak < 10. && final_error < 0.01);
    }
}

// A large correction can arrive just a second before a stop. A limit tuned
// for centimetre-scale packet jitter must not strand the ped metres away.
#[test]
fn a_large_gap_is_closed_before_the_next_stop() {
    for fps in [21, 30, 60, 120] {
        let (_, peak, _, residual) =
            sprint_with_corrections(fps, |f| if f > 3 * fps { 6.0 } else { 0.0 }, false);
        println!("{fps} fps six-metre correction: {peak:.2} m/s, residual {residual:.4} m");
        assert!(peak < 17.0 && residual < 0.1);
    }
}

#[test]
fn continuous_turns_keep_native_headings_in_one_revolution() {
    use std::f32::consts::PI;
    let start = Instant::now();
    for sign in [-1.0_f32, 1.0] {
        let mut st = RemotePedLocoState::default();
        let mut last = 0.0;
        for i in 0..1650 {
            let angle = sign * i as f32 * (6.5 / 4.5 / 30.);
            let (s, c) = angle.sin_cos();
            let pos = [4.5 * c, 4.5 * s, 0.];
            let cmd = plan_remote_ped_locomotion(
                &mut st,
                pos,
                last,
                pos,
                s.atan2(c),
                [-6.5 * s, 6.5 * c, 0.],
                1. / 30.,
                false,
                start + Duration::from_secs_f32(i as f32 / 30.),
            );
            let (LocomotionCommand::GoToPoint {
                desired_heading, ..
            }
            | LocomotionCommand::HoldNativeTask {
                desired_heading, ..
            }) = cmd
            else {
                panic!("unexpected command {cmd:?}");
            };
            assert!(
                desired_heading.abs() <= PI,
                "frame {i}: native heading {desired_heading}"
            );
            let delta = americasm::world_sync::angle_delta_rad(desired_heading, last);
            assert!((delta - if i == 0 { 0. } else { sign * 6.5 / 4.5 / 30. }).abs() < 0.00005);
            last = desired_heading;
        }
    }
}

#[test]
fn an_active_runner_facing_away_retries_without_restarting_the_move_task() {
    // At 26.73 s in the VPS reversal test the engine still faced east,
    // even though the last command and remote heading both faced west.
    let mut st = RemotePedLocoState::with_initial_heading(1.57);
    let start = Instant::now();
    for (i, actual) in [1.57, -1.58, -1.12, 1.53].into_iter().enumerate() {
        let pos = [-0.2167 * i as f32, 0., 0.];
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            pos,
            actual,
            pos,
            1.57,
            [-6.5, 0., 0.],
            1. / 30.,
            false,
            start + Duration::from_secs_f32(i as f32 / 30.),
        );
        if i == 0 {
            assert!(matches!(cmd, LocomotionCommand::GoToPoint { .. }));
            continue;
        }
        let LocomotionCommand::HoldNativeTask { update_heading, .. } = cmd else {
            panic!("must keep the running task {cmd:?}")
        };
        assert_eq!(update_heading, i < 3, "frame {i} engine facing {actual}");
        let steer = st.heading_step();
        if i < 3 {
            let next = steer.expect("the stale native heading needs a direct turn step");
            let turn = americasm::world_sync::angle_delta_rad(next, actual);
            assert!(turn.abs() <= 6.5 / 30. + 0.0001);
            let error = |h| americasm::world_sync::angle_delta_rad(1.57, h).abs();
            assert!(error(next) < error(actual));
        } else {
            assert!(steer.is_none());
        }
    }
}

#[test]
fn repeated_native_turns_towards_an_old_goal_do_not_cancel_the_rendered_turn() {
    let start = Instant::now();
    for fps in [21, 30, 60, 120] {
        let dt = 1.0 / fps as f32;
        let mut st = RemotePedLocoState::with_initial_heading(-1.58);
        let mut last = -1.58;
        let delta = americasm::world_sync::angle_delta_rad;
        // The native task keeps restoring its old yaw before each script tick.
        // Each rendered frame must still advance the turn, including across -PI.
        for i in 0..fps {
            let at = i as f32 * dt;
            let pos = [-6.5 * at, 0., 0.];
            let _cmd = plan_remote_ped_locomotion(
                &mut st,
                pos,
                -1.58,
                pos,
                1.57,
                [-6.5, 0., 0.],
                dt,
                false,
                start + Duration::from_secs_f32(at),
            );
            let shown = st.heading_step().unwrap_or(-1.58);
            assert!(delta(shown, last).abs() <= 6.5 * dt + 0.0001);
            last = shown;
        }
        let error = delta(1.57, last).abs();
        println!("{fps} Hz residual yaw {:.1} deg", error.to_degrees());
        assert!(error < 0.05);
        st.reset_after_snap();
        assert_eq!(st.heading_step(), None);
    }
}

#[test]
fn unavailable_native_tasks_do_not_drop_placed_strides() {
    let start = Instant::now();
    let mut st = RemotePedLocoState::default();
    let first = plan_remote_ped_locomotion(
        &mut st,
        [0.; 3],
        2.,
        [0.; 3],
        0.,
        [6.5, 0., 0.],
        0.033,
        false,
        start,
    );
    assert!(matches!(first, LocomotionCommand::GoToPoint { .. }));
    // The fallback still places the actor and sets heading directly.
    st.rollback_failed_move_task();
    assert_eq!(st.heading_step(), None);
    let next = plan_remote_ped_locomotion(
        &mut st,
        [0.; 3],
        0.,
        [0.2145, 0., 0.],
        0.,
        [0.; 3],
        0.033,
        false,
        start + Duration::from_millis(33),
    );
    let LocomotionCommand::GoToPoint {
        damped_pos: Some(p),
        ..
    } = next
    else {
        panic!("lost stride on reissue: {next:?}");
    };
    assert!((p[0] - 0.2145).abs() < 0.001);
}

#[test]
fn braking_does_not_restart_the_legs_or_drag_the_avatar_out_of_place() {
    // Measured horizontal root motion after StopAt on a real remote avatar.
    let mut st = RemotePedLocoState::default();
    let start = Instant::now();
    let dt = 1. / 30.;
    let mut shown = [0., 0., 4.];
    let mut peak = 0_f32;
    let mut starts = 0;
    for i in 0..55 {
        let residual = match i {
            0 => 0.,
            1..=16 => -0.045,
            17..=26 => -0.038,
            _ => 0.,
        };
        let engine = [shown[0] + residual, 0., 4.];
        let vel = if i == 0 { [-6.5, 0., 0.] } else { [0.; 3] };
        let cmd = plan_remote_ped_locomotion(
            &mut st,
            engine,
            0.,
            [0., 0., 4.],
            0.,
            vel,
            dt,
            false,
            start + Duration::from_secs_f32(i as f32 * dt),
        );
        if i > 0 && matches!(cmd, LocomotionCommand::GoToPoint { .. }) {
            starts += 1;
        }
        shown = match cmd {
            LocomotionCommand::GoToPoint { damped_pos, .. }
            | LocomotionCommand::HoldNativeTask { damped_pos, .. } => damped_pos.unwrap_or(engine),
            LocomotionCommand::HardSnap { .. } => panic!("a stop cannot teleport"),
            _ => engine,
        };
        if let Some([x, y]) = st.settling_xy() {
            shown[..2].copy_from_slice(&[x, y]);
        }
        peak = peak.max(shown[0].abs());
    }
    println!(
        "after braking: peak {peak:.3} m, restarts {starts}, final {:.3} m",
        shown[0]
    );
    assert!(peak < 0.05 && shown[0].abs() < 0.02);
    assert_eq!(starts, 0);
    assert_eq!(st.settling_xy(), None, "do not keep pinning idle bodies");
}

#[test]
fn braking_replaces_the_lead_once_with_the_actual_stop() {
    // Even a dispatched clear left the body walking at 1.75 m/s past
    // the stop. Give the stand-still task the endpoint, never the lead.
    for fps in [20, 30, 60, 120] {
        let start = Instant::now();
        let dt = 1.0 / fps as f32;
        for (residual, vertical, expected) in
            [(0.04, 0., true), (0.32, 0., false), (0.04, 2., false)]
        {
            let mut st = RemotePedLocoState::default();
            let at = [5., 3., 2.];
            let mut goals = Vec::new();
            for frame in 0..(2 * fps) {
                let cmd = plan_remote_ped_locomotion(
                    &mut st,
                    if frame == 1 {
                        [at[0] + residual, at[1], at[2]]
                    } else {
                        at
                    },
                    0.,
                    at,
                    0.,
                    [if frame == 0 { 3.25 } else { 0. }, 0., vertical],
                    dt,
                    false,
                    start + Duration::from_secs_f32(frame as f32 * dt),
                );
                match cmd {
                    LocomotionCommand::StopAt {
                        finish_at: Some(goal),
                        ..
                    } => goals.push(goal),
                    LocomotionCommand::GoToPoint { target, .. } => {
                        assert_eq!(frame, 0, "a stop must not restart walking");
                        assert!(target[0] > at[0] + 1.);
                    }
                    LocomotionCommand::HardSnap { .. } => panic!("a stop cannot teleport"),
                    _ => {}
                }
            }
            assert_eq!(
                goals,
                if expected { vec![at] } else { vec![] },
                "{fps} Hz, step {residual} vertical {vertical}"
            );
            assert!(st.settling_xy().is_none());
        }
    }
}

#[test]
fn one_missing_stride_does_not_pull_a_runner_back_while_clearing_the_task() {
    // 35.265 s of rough4: one projected pose 9 cm behind the last shown
    // position, and 4 cm of engine travel against the direction of motion.
    let mut st = RemotePedLocoState::default();
    let start = Instant::now();
    let at = |i: u64| start + Duration::from_millis(i * 33);
    let _ = plan_remote_ped_locomotion(
        &mut st,
        [0.; 3],
        0.,
        [0.; 3],
        0.,
        [4.37, 0., 0.],
        0.033,
        false,
        at(0),
    );
    let cmd = plan_remote_ped_locomotion(
        &mut st,
        [-0.041, 0., 0.],
        0.,
        [-0.089, 0., 0.],
        0.,
        [0.; 3],
        0.033,
        false,
        at(1),
    );
    assert!(matches!(cmd, LocomotionCommand::StopAt { .. }));
    let shown = st.settling_xy().unwrap_or([-0.041, 0.]);
    assert!((0.0..0.01).contains(&shown[0]), "backwards {shown:?}");
    let _ = plan_remote_ped_locomotion(
        &mut st,
        [0.; 3],
        0.,
        [0.52, 0., 0.],
        0.,
        [6.42, 0., 0.],
        0.033,
        false,
        at(2),
    );
    assert_eq!(st.settling_xy(), None);
}

#[test]
fn braking_yields_to_obstacles_and_clears_on_warps() {
    let now = Instant::now();
    for reset in [false, true] {
        let mut st = RemotePedLocoState::default();
        for (frame, (x, speed)) in [(0.0, 6.5), (0.04, 0.), (0.32, 0.)].into_iter().enumerate() {
            let at = now + Duration::from_millis(frame as u64 * 33);
            let cmd = plan_remote_ped_locomotion(
                &mut st,
                [x, 0., 0.],
                0.,
                [0.; 3],
                0.,
                [speed, 0., 0.],
                0.033,
                reset && frame == 2,
                at,
            );
            if frame == 1 {
                assert!(st.settling_xy().is_some());
            }
            if frame == 2 {
                assert_eq!(matches!(cmd, LocomotionCommand::HardSnap { .. }), reset);
                assert!(st.settling_xy().is_none());
            }
        }
    }
}

#[test]
fn a_confirmed_stop_behind_a_projected_step_settles_without_a_reverse_walk() {
    for fps in [21, 30, 60, 120] {
        let mut st = RemotePedLocoState::default();
        let now = Instant::now();
        let dt = 1. / fps as f32;
        let mut shown = [0.; 3];
        for i in 0..fps {
            let moving = i == 0;
            let target = if moving { [0.; 3] } else { [-0.22, 0., 0.] };
            let speed = if moving { 6.5 } else { 0. };
            let cmd = plan_remote_ped_locomotion(
                &mut st,
                shown,
                0.,
                target,
                0.,
                [speed, 0., 0.],
                dt,
                false,
                now + Duration::from_secs_f32(i as f32 * dt),
            );
            if !moving {
                assert!(!matches!(cmd, LocomotionCommand::GoToPoint { .. }));
                let xy = st.settling_xy().unwrap();
                assert!((xy[0] - shown[0]).abs() <= 3.25 * dt + 0.001);
                shown[..2].copy_from_slice(&xy);
            }
        }
        assert!((shown[0] + 0.22).abs() < 0.005);
    }
}

#[test]
fn a_walk_to_a_late_resting_position_finishes_the_last_thirty_centimetres() {
    // When the final at-rest position arrives more than 35 cm away the
    // normal tracking spring walks up to it, without a moving snapshot.
    for fps in [21, 30, 60, 120] {
        let start = Instant::now();
        let dt = 1.0 / fps as f32;
        let mut st = RemotePedLocoState::default();
        let mut shown = [0.; 3];
        let goal = [0.535, 0., 0.];
        let mut turns = 0;
        for i in 0..2 * fps {
            let cmd = plan_remote_ped_locomotion(
                &mut st,
                shown,
                0.,
                goal,
                0.,
                [0.; 3],
                dt,
                false,
                start + Duration::from_secs_f32(i as f32 * dt),
            );
            let old = shown;
            match cmd {
                LocomotionCommand::GoToPoint { damped_pos, .. }
                | LocomotionCommand::HoldNativeTask { damped_pos, .. } => {
                    shown = damped_pos.unwrap_or(shown)
                }
                LocomotionCommand::HardSnap { .. } => panic!("a short catch-up cannot teleport"),
                LocomotionCommand::StopAt { .. } => turns += 1,
                _ => {}
            }
            if let Some([x, y]) = st.settling_xy() {
                assert!(
                    (x - old[0]).abs() <= dt + 0.001,
                    "finish at walking pace, step {}",
                    x - old[0]
                );
                shown[..2].copy_from_slice(&[x, y]);
            }
            assert!(shown[0] >= old[0] - 0.0001 && shown[0] <= goal[0] + 0.001);
        }
        let error = goal[0] - shown[0];
        println!("{fps} Hz residual after walking to a stop = {error:.4} m");
        assert_eq!(turns, 1);
        assert!(error < 0.005);
        assert!(st.settling_xy().is_none());
    }
}

#[test]
fn idle_peers_do_not_chase_small_independent_physics_drifts() {
    let now = Instant::now();
    let mut st = RemotePedLocoState::default();
    for frame in 0..40 {
        plan_remote_ped_locomotion(
            &mut st,
            [0.; 3],
            0.,
            [0.3, 0., 0.],
            0.,
            [0.; 3],
            0.033,
            false,
            now + Duration::from_millis(frame * 33),
        );
        assert_eq!(st.settling_xy(), None);
    }
}

#[test]
fn idle_pivots_finish_in_bounded_steps_even_when_native_turns_are_ignored() {
    // At 30 Hz a body stayed at 0 through four turns, snapped to 90
    // after 1.33 s, then turned back while the target stayed at 90.
    for fps in [20, 30, 60, 120] {
        let start = Instant::now();
        let dt = 1.0 / fps as f32;
        let mut st = RemotePedLocoState::with_initial_heading(0.);
        let mut engine = 0.0;
        let mut worst = 0.0_f32;
        let mut stalled = 0;
        let mut settled = 0;
        let goal = std::f32::consts::FRAC_PI_2;
        for i in 0..(2 * fps) {
            let time = i as f32 * dt;
            let target = goal * (time / 0.20).min(1.0);
            let cmd = plan_remote_ped_locomotion(
                &mut st,
                [0.; 3],
                engine,
                [0.; 3],
                target,
                [0.; 3],
                dt,
                false,
                start + Duration::from_secs_f32(time),
            );
            let next = match cmd {
                LocomotionCommand::AchieveHeading { heading, snap } => st
                    .heading_step()
                    .unwrap_or(if snap { heading } else { engine }),
                LocomotionCommand::HoldNativeTask {
                    update_heading: true,
                    ..
                } => st.heading_step().unwrap_or(engine),
                LocomotionCommand::HoldNativeTask { .. } => engine,
                _ => panic!("a standing turn must leave the feet in place"),
            };
            if time >= 0.4 && (target - next).abs() > 0.05 {
                stalled += 1;
            }
            if time > 1.0 && st.heading_step().is_none() {
                settled += 1;
            }
            worst = worst.max((next - engine).abs());
            engine = next;
        }
        println!(
            "{fps} Hz, stalled frames {stalled}, max step {:.1} deg",
            worst.to_degrees()
        );
        assert_eq!(stalled, 0);
        assert!(worst <= 6.5 * dt + 0.001);
        assert!(settled > fps / 2);
    }
}

#[test]
fn resting_turns_cross_pi_and_forget_assistance_after_an_interruption() {
    let now = Instant::now();
    let delta = americasm::world_sync::angle_delta_rad;
    let pos = [0.; 3];
    let dt = 0.033;
    let plan = |st: &mut RemotePedLocoState, ms, vel, force| {
        plan_remote_ped_locomotion(
            st,
            pos,
            3.0,
            pos,
            -1.6,
            vel,
            dt,
            force,
            now + Duration::from_millis(ms),
        )
    };
    let mut baseline = RemotePedLocoState::with_initial_heading(3.);
    let mut last = 3.0;
    for i in 0..10 {
        let cmd = plan(&mut baseline, 33 * i, [0.; 3], false);
        assert!(matches!(
            cmd,
            LocomotionCommand::AchieveHeading { .. }
                | LocomotionCommand::HoldNativeTask {
                    update_heading: true,
                    ..
                }
        ));
        let shown = baseline.heading_step().unwrap();
        assert!((-0.0001..=6.5 * dt + 0.0001).contains(&delta(shown, last)));
        last = shown;
    }
    assert!(delta(last, -1.6).abs() < 0.05);

    let mut paused = baseline.clone();
    plan(&mut paused, 520, [0.; 3], false);
    assert!((delta(paused.heading_step().unwrap(), 3.) - 6.5 * dt).abs() < 0.001);
    for (vel, force) in [([0., 0., 2.], false), ([0.; 3], true)] {
        let mut st = baseline.clone();
        plan(&mut st, 330, vel, force);
        assert_eq!(st.heading_step(), None);
    }
    plan(&mut baseline, 330, [3., 0., 0.], false);
    assert!((delta(baseline.heading_step().unwrap(), 3.) - 6.5 * dt).abs() < 0.001);
}

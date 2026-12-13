//! S02 qualification: cold stops, sidesteps and 180 degree reversals through the real chain
//! (sender send gate -> 25 Hz relay with sender-clock resampling -> render clock -> remote player
//! interpolation -> remote ped locomotion planner) at 30, 60 and 120 viewer FPS.
//!
//! The engine is modelled as in `ped_loco_sim`: the ped ends up where the planner put it, then
//! moves by the velocity the planner wrote. What is measured is what a viewer would see: ghost
//! steps against the direction of travel, overshoot past a stop or a reversal apex, and how far
//! the ped rests from where the sender stopped.
//!
//! Run `cargo test -p americasm-client-asi --test s02_maneuver_sim -- --nocapture` for the table.

use std::f32::consts::PI;
use std::time::{Duration, Instant};

use americasm::locomotion::{LocomotionCommand, RemotePedLocoState, plan_remote_ped_locomotion};
use americasm_proto::{
    PlayerId, PlayerState, RemotePlayer, RenderClock, SenderTimeline, relay_age_ms,
    resample_player_state,
};

struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Maneuver {
    /// Sprint +Y at 6.5 m/s from 0.5 s, stop dead at 2.0 s.
    ColdStop,
    /// Jog +Y at 3 m/s from 0.5 s, then strafe +X at 2 m/s still facing +Y from 2.0 s to 2.6 s,
    /// then stop.
    Sidestep,
    /// Sprint +Y at 6.5 m/s from 0.5 s, reverse to -Y at 2.0 s (facing -Y), stop at 3.0 s.
    Reverse180,
}

/// `(pos, vel, heading)`; heading 0 faces +Y, as the engine reports it.
fn truth(m: Maneuver, t: f32) -> ([f32; 3], [f32; 3], f32) {
    let z = 10.0;
    match m {
        Maneuver::ColdStop => {
            let y = 6.5 * (t.clamp(0.5, 2.0) - 0.5);
            let v = if (0.5..2.0).contains(&t) { 6.5 } else { 0.0 };
            ([0.0, y, z], [0.0, v, 0.0], 0.0)
        }
        Maneuver::Sidestep => {
            let y = 3.0 * (t.clamp(0.5, 2.0) - 0.5);
            let x = 2.0 * (t.clamp(2.0, 2.6) - 2.0);
            let vel = if (0.5..2.0).contains(&t) {
                [0.0, 3.0, 0.0]
            } else if (2.0..2.6).contains(&t) {
                [2.0, 0.0, 0.0]
            } else {
                [0.0; 3]
            };
            ([x, y, z], vel, 0.0)
        }
        Maneuver::Reverse180 => {
            let out = 6.5 * (t.clamp(0.5, 2.0) - 0.5);
            let back = 6.5 * (t.clamp(2.0, 3.0) - 2.0);
            let (vy, heading) = if (0.5..2.0).contains(&t) {
                (6.5, 0.0)
            } else if (2.0..3.0).contains(&t) {
                (-6.5, PI)
            } else if t >= 3.0 {
                (0.0, PI)
            } else {
                (0.0, 0.0)
            };
            ([0.0, out - back, z], [0.0, vy, 0.0], heading)
        }
    }
}

#[derive(Debug, Default)]
struct Seen {
    /// Frames whose step went more than 1 cm against the direction of travel while moving.
    ghost_steps: u32,
    /// Largest distance past the stop point (or reversal apex) along the travel direction (m).
    overshoot_m: f32,
    /// Distance from the sender's final resting position after 1.5 s at rest (m).
    rest_error_m: f32,
    snaps: u32,
    /// Times the rendered direction of travel along the main axis flipped sign.
    direction_flips: u32,
}

fn run(m: Maneuver, viewer_fps: f64, seed: u64) -> Seen {
    let mut rng = Rng(seed);
    let end_ms = 5_000.0;
    let (one_way, jitter) = (1.0, 1.5);
    let client_epoch = 3_000.0;
    let mut uplink: Vec<(f64, u64, PlayerState)> = Vec::new();
    let mut downlink: Vec<(f64, u64, PlayerState)> = Vec::new();
    let mut timeline = SenderTimeline::new();
    let mut latest: Option<(u64, PlayerState)> = None;
    let mut clock = RenderClock::new(40.0);
    let mut peer = RemotePlayer::new(PlayerId(2), "peer", 1);
    let mut st = RemotePedLocoState::with_initial_heading(0.0);
    let epoch = Instant::now();

    let (mut next_send, mut next_tick, mut next_frame) = (0.0f64, 3.0f64, 5.0f64);
    let (mut seq, mut rseq) = (0u32, 0u32);
    let mut last_poll: Option<u64> = None;
    let mut last_frame_ms = 0.0f64;
    let mut shown = truth(m, 0.0).0;
    let mut engine = shown;
    let mut heading = 0.0f32;
    let mut seen = Seen::default();
    let mut prev_shown = shown;
    let mut last_sign = 0i8;

    // Where the motion ends and in which direction it was heading just before.
    let (stop_point, stop_dir, stop_ms) = match m {
        Maneuver::ColdStop => (truth(m, 3.0).0, [0.0, 1.0], 2_000.0),
        Maneuver::Sidestep => (truth(m, 3.0).0, [1.0, 0.0], 2_600.0),
        Maneuver::Reverse180 => (truth(m, 2.0).0, [0.0, 1.0], 2_000.0),
    };
    let rest = truth(m, 4.9).0;

    let mut t = 0.0f64;
    while t < end_ms {
        // Sender: the game's >= 33 ms send gate on ~60 FPS frames.
        if t >= next_send {
            next_send = t + 33.0 + rng.unit() * 2.0;
            seq += 1;
            let (pos, vel, h) = truth(m, (t / 1000.0) as f32);
            let state = PlayerState {
                player_id: PlayerId(2),
                seq,
                pos,
                vel,
                heading: h,
                ped_model: 1,
                ..PlayerState::default()
            };
            let client_ms = (t + client_epoch) as u64;
            uplink.push((t + one_way + rng.unit() * jitter, client_ms, state));
        }
        // Server: receive continuously, relay every 40 ms as of the relay instant.
        uplink.retain(|(arrive, client_ms, state)| {
            if *arrive > t {
                return true;
            }
            timeline.observe(*client_ms, *arrive as u64);
            if latest.as_ref().is_none_or(|(_, l)| state.seq > l.seq) {
                latest = Some((*client_ms, state.clone()));
            }
            false
        });
        if t >= next_tick {
            next_tick += 40.0;
            if let Some((client_ms, state)) = latest.as_ref() {
                let server_ms = t as u64;
                let age = relay_age_ms(&timeline, *client_ms, server_ms).unwrap_or(0);
                let relayed = resample_player_state(state, age);
                downlink.push((t + one_way + rng.unit() * jitter, server_ms, relayed));
            }
        }
        // Viewer frame.
        if t >= next_frame {
            let frame_ms = 1000.0 / viewer_fps;
            next_frame = t + frame_ms;
            let local_ms = t as u64;
            let gap = last_poll.map_or(0, |p| local_ms.saturating_sub(p));
            last_poll = Some(local_ms);
            downlink.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut kept = Vec::with_capacity(downlink.len());
            for (arrive, server_ms, mut state) in downlink.drain(..) {
                if arrive > t {
                    kept.push((arrive, server_ms, state));
                    continue;
                }
                clock.observe_polled(local_ms, server_ms, gap);
                rseq += 1;
                state.seq = rseq;
                peer.push_snapshot_with_server_time(state, local_ms, server_ms);
            }
            downlink = kept;
            let dt = ((t - last_frame_ms) / 1000.0).max(1e-3) as f32;
            last_frame_ms = t;
            let Some(target) = clock
                .render_ms(local_ms)
                .and_then(|r| peer.sample_at_server_time(r))
            else {
                t += 0.25;
                continue;
            };
            let cmd = plan_remote_ped_locomotion(
                &mut st,
                engine,
                heading,
                target.pos,
                target.heading,
                target.vel,
                dt,
                false,
                epoch + Duration::from_secs_f64(t / 1000.0),
            );
            let (mut placed, wrote) = match cmd {
                LocomotionCommand::GoToPoint {
                    damped_pos,
                    tracking_vel_xy,
                    desired_heading,
                    ..
                } => {
                    heading = desired_heading;
                    (damped_pos.unwrap_or(engine), tracking_vel_xy)
                }
                LocomotionCommand::HoldNativeTask {
                    damped_pos,
                    tracking_vel_xy,
                    desired_heading,
                    ..
                } => {
                    heading = desired_heading;
                    (damped_pos.unwrap_or(engine), tracking_vel_xy)
                }
                LocomotionCommand::StopAt { heading: h, .. } => {
                    heading = h;
                    (engine, None)
                }
                LocomotionCommand::AchieveHeading { heading: h, .. } => {
                    heading = h;
                    (engine, None)
                }
                LocomotionCommand::HardSnap { pos, heading: h } => {
                    seen.snaps += 1;
                    heading = h;
                    (pos, None)
                }
            };
            if let Some([x, y]) = st.settling_xy() {
                placed[0] = x;
                placed[1] = y;
            }
            shown = placed;
            let w = wrote.unwrap_or([0.0, 0.0]);
            engine = [placed[0] + w[0] * dt, placed[1] + w[1] * dt, placed[2]];

            // --- what the viewer sees ---
            let step = [shown[0] - prev_shown[0], shown[1] - prev_shown[1]];
            prev_shown = shown;
            let now_s = (t / 1000.0) as f32;
            // Compare with the truth as it was one render delay ago (what should be on screen).
            let lag_s = clock.delay_ms() / 1000.0;
            let (_, v_then, _) = truth(m, now_s - lag_s);
            let speed = v_then[0].hypot(v_then[1]);
            let settled_motion = speed > 0.5
                && (truth(m, now_s - lag_s - 0.15).1 == v_then)
                && (truth(m, now_s - lag_s + 0.15).1 == v_then);
            if settled_motion
                && (step[0] * v_then[0] + step[1] * v_then[1]) / speed < -0.01
            {
                seen.ghost_steps += 1;
            }
            if t >= stop_ms {
                let past = (shown[0] - stop_point[0]) * stop_dir[0]
                    + (shown[1] - stop_point[1]) * stop_dir[1];
                seen.overshoot_m = seen.overshoot_m.max(past);
            }
            // Visible direction flips (> 1 cm step, matching `ghost_steps`) along the Y axis.
            if step[1].abs() > 0.01 {
                let sign = if step[1] > 0.0 { 1 } else { -1 };
                if last_sign != 0 && sign != last_sign {
                    seen.direction_flips += 1;
                }
                last_sign = sign;
            }
            // During a 90-degree sidestep (moving +X), also bound perpendicular Y drift past 4.5 m.
            if m == Maneuver::Sidestep && t >= 2_000.0 {
                let y_past = shown[1] - 4.5;
                seen.overshoot_m = seen.overshoot_m.max(y_past);
            }
        }
        t += 0.25;
    }
    seen.rest_error_m = (shown[0] - rest[0]).hypot(shown[1] - rest[1]);
    seen
}

#[test]
fn s02_cold_stop_sidestep_and_reverse_at_30_60_120_fps() {
    println!(
        "\n{:<11} {:>4} | {:>6} {:>10} {:>9} {:>6} {:>6}",
        "maneuver", "fps", "ghost", "overshoot", "rest err", "flips", "snaps"
    );
    let mut failures = Vec::new();
    for m in [Maneuver::ColdStop, Maneuver::Sidestep, Maneuver::Reverse180] {
        for fps in [30.0, 60.0, 120.0] {
            for seed in 0..4u64 {
                let s = run(m, fps, 0x5302_0000 + seed);
                if seed == 0 {
                    println!(
                        "{:<11} {:>4} | {:>6} {:>8.3} m {:>7.3} m {:>6} {:>6}",
                        format!("{m:?}"),
                        fps,
                        s.ghost_steps,
                        s.overshoot_m,
                        s.rest_error_m,
                        s.direction_flips,
                        s.snaps
                    );
                }
                // A reversal flips direction exactly once; nothing else may.
                let flips = usize::from(m == Maneuver::Reverse180);
                if s.ghost_steps > 0
                    || s.overshoot_m > 0.05
                    || s.rest_error_m > 0.03
                    || s.snaps > 0
                    || s.direction_flips as usize > flips
                {
                    failures.push(format!("{m:?} {fps} fps seed {seed}: {s:?}"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "S02 regressions:\n{}", failures.join("\n"));
}

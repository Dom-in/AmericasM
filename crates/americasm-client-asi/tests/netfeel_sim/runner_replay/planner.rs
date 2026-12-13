//! Horizontal planner controls only. Compare a model coasting on the commanded velocity,
//! one that freezes during the gap and one with no native stride. No physics is observed.

use super::{CLEAN, Frame, Pause, SPRINT, publish, route, view};
use americasm::locomotion::{LocomotionCommand, RemotePedLocoState, plan_remote_ped_locomotion};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Clone, Copy)]
enum Motion {
    Coast,
    FreezeGap,
    PlacementOnly,
}

#[derive(Default, Debug)]
struct Plan {
    sprint_error_cm: f32,
    resume_error_cm: Option<f32>,
    first_target_excess_ms: Option<u64>,
    first_after_step_excess_ms: Option<u64>,
    target_excess_cm: f32,
    pre_step_excess_cm: f32,
    explicit_write_excess_cm: f32,
    after_step_excess_cm: f32,
    resting_offset_cm: f32,
}

fn plan(frames: &[Frame], motion: Motion) -> Plan {
    let epoch = Instant::now();
    let mut result = Plan::default();
    let heading = route(0).heading;
    let mut loco = RemotePedLocoState::with_initial_heading(heading);
    let mut x = frames[0].x;
    let mut speed = 0.;
    let stop = route(3430).pos[0];
    for pair in frames.windows(2) {
        let f = pair[1];
        if f.source >= 4000 {
            break;
        }
        let elapsed = Duration::from_millis(f.wall - pair[0].wall);
        let stalled = elapsed > Duration::from_millis(120);
        if motion == Motion::Coast || (motion == Motion::FreezeGap && !stalled) {
            x += speed * elapsed.as_secs_f32();
        }
        let before = x;
        let mut placed = false;
        let command = plan_remote_ped_locomotion(
            &mut loco,
            [x, 0., 10.],
            heading,
            [f.x, 0., 10.],
            heading,
            [f.vx, 0., 0.],
            elapsed.as_secs_f32().clamp(0.004, 0.12),
            false,
            epoch + Duration::from_millis(f.wall),
        );
        match command {
            LocomotionCommand::GoToPoint {
                damped_pos,
                tracking_vel_xy,
                ..
            }
            | LocomotionCommand::HoldNativeTask {
                damped_pos,
                tracking_vel_xy,
                ..
            } => {
                if let Some(pos) = damped_pos {
                    x = pos[0];
                    placed = true;
                }
                if let Some(v) = tracking_vel_xy {
                    speed = v[0];
                }
            }
            LocomotionCommand::StopAt { .. } => speed = 0.,
            LocomotionCommand::AchieveHeading { .. } => {}
            LocomotionCommand::HardSnap { .. } => panic!("unexpected warp at {}", f.source),
        }
        if let Some([settle, _]) = loco.settling_xy()
            && (settle - x).abs() > 0.005
        {
            x = settle;
            placed = true;
        }
        let error = (x - f.x).abs() * 100.;
        if SPRINT.contains(&f.source) {
            result.sprint_error_cm = result.sprint_error_cm.max(error);
        }
        if stalled {
            result.resume_error_cm = Some(error);
        }
        if f.source >= 3430 {
            result.target_excess_cm = result.target_excess_cm.max((f.x - stop) * 100.);
            result.pre_step_excess_cm = result.pre_step_excess_cm.max((before - stop) * 100.);
            result.after_step_excess_cm = result.after_step_excess_cm.max((x - stop) * 100.);
            result.resting_offset_cm = (x - stop) * 100.;
            if placed {
                result.explicit_write_excess_cm =
                    result.explicit_write_excess_cm.max((x - stop) * 100.);
            }
            if f.x - stop > 0.001 {
                result.first_target_excess_ms.get_or_insert(f.source);
            }
            if x - stop > 0.001 {
                result.first_after_step_excess_ms.get_or_insert(f.source);
            }
        }
    }
    result
}

#[test]
fn separate_planner_response_from_target_motion() {
    for pause in [
        Pause::None,
        Pause::Sender,
        Pause::Server,
        Pause::Viewer,
        Pause::Brake,
    ] {
        let tape = publish(CLEAN, CLEAN, pause, 42, 0);
        for fps in [30, 60] {
            let frames = view(&tape, fps, fps, pause == Pause::Viewer);
            for motion in [Motion::Coast, Motion::FreezeGap, Motion::PlacementOnly] {
                if pause != Pause::Viewer && motion == Motion::FreezeGap {
                    continue;
                }
                let output = plan(&frames, motion);
                println!("planner only fps={fps} pause={pause:?} {motion:?} {output:?}");
                assert_eq!(output.resume_error_cm.is_some(), pause == Pause::Viewer);
                if pause == Pause::None {
                    assert!(output.sprint_error_cm < 1.);
                    assert!(output.target_excess_cm < 0.1);
                }
                if pause == Pause::Viewer && motion == Motion::Coast {
                    assert!(output.resume_error_cm.unwrap() < 1.);
                }
            }
        }
    }
}

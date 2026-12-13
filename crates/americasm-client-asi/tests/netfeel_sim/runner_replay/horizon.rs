//! Offline counterfactual only. Limit both the projected distance and the advertised
//! velocity, as the normal relay does at 120 ms. Packet schedules stay identical.
use super::{
    CLEAN, Link, Pause, PlayerState, RUNNER, Readout, publish_with, resample_player_state, route,
    sampling::Stall, view,
};

fn shorter(state: &PlayerState, age: u64) -> PlayerState {
    let mut limited = resample_player_state(state, age.min(90));
    if age >= 90 {
        limited.vel = [0.; 3];
    }
    limited
}

#[derive(Default)]
struct Trial {
    movement: Readout,
    starts: Vec<f32>,
    restarts: Vec<f32>,
    relay_stop: Vec<f32>,
}

fn p95(values: &mut [f32]) -> f32 {
    values.sort_by(f32::total_cmp);
    values[(values.len() * 95).div_ceil(100) - 1]
}

impl Trial {
    fn record(&mut self, tape: &super::Tape, fps: u64) {
        let frames = view(tape, fps, fps, false);
        self.movement.record(&frames);
        let peak = |start: u64| {
            frames
                .iter()
                .filter(|f| (start..start + 250).contains(&f.source))
                .map(|f| (f.x - route(f.source).pos[0]).abs() * 100.)
                .fold(0., f32::max)
        };
        self.starts.push(peak(500));
        self.restarts.push(peak(4000));
        self.relay_stop.push(tape.max_overshoot_m * 100.);
    }

    fn scores(&mut self) -> [f32; 7] {
        [
            p95(&mut self.relay_stop),
            p95(&mut self.movement.brake_cm),
            p95(&mut self.starts),
            p95(&mut self.movement.walk_cm),
            p95(&mut self.movement.travel_cm),
            p95(&mut self.restarts),
            p95(&mut self.movement.delay_ms),
        ]
    }
}

fn compare(link: Link, pause: Pause, seeds: std::ops::RangeInclusive<u64>) -> bool {
    let mut baseline = [Trial::default(), Trial::default()];
    let mut candidate = [Trial::default(), Trial::default()];
    for seed in seeds {
        for phase in [0, 10, 20, 30] {
            let run = |relay| publish_with(link, link, pause, seed * 0x1234_5678, phase, relay);
            let original = run(resample_player_state);
            let limited = run(shorter);
            assert!(
                original
                    .arrivals
                    .iter()
                    .map(|p| p.0)
                    .eq(limited.arrivals.iter().map(|p| p.0))
            );
            for (index, fps) in [30, 60].into_iter().enumerate() {
                baseline[index].record(&original, fps);
                candidate[index].record(&limited, fps);
            }
        }
    }
    let mut accepted = true;
    for (index, fps) in [30, 60].into_iter().enumerate() {
        let count = baseline[index].starts.len();
        let a = baseline[index].scores();
        let b = candidate[index].scores();
        let regressed = (0..6).any(|i| b[i] > a[i] * 1.05) || b[6] - a[6] >= 33.;
        let improved =
            pause != Pause::Read(3400, Stall::BeforeRead) || (b[0] < a[0] && b[1] < a[1]);
        let pass = !regressed && improved;
        println!(
            "{} {pause:?} fps={fps} runs={count} p95 relay stop/retreat/start/walk/sprint/restart cm/delay ms {a:.3?} -> {b:.3?} pass={pass}",
            link.name
        );
        accepted &= pass;
    }
    accepted
}

#[test]
fn screen_shorter_projection_against_braking_and_uninterrupted_motion() {
    // At 3366 ms the last stride has 64 ms left before the stop. The candidate must
    // spend at most another 26 ms at 5.5 m/s, even if a fresh sample never arrives.
    let stop = Pause::Read(3400, Stall::BeforeRead);
    let tape = publish_with(CLEAN, CLEAN, stop, 42, 0, shorter);
    assert!(
        tape.max_overshoot_m <= 0.144,
        "excess {}",
        tape.max_overshoot_m
    );
    let mut accepted = true;
    for pause in [Pause::None, Pause::Read(2200, Stall::BeforeRead), stop] {
        accepted &= compare(CLEAN, pause, 1..=1);
        accepted &= compare(RUNNER, pause, 1..=10);
    }
    if accepted {
        for pause in [Pause::None, Pause::Read(2200, Stall::BeforeRead), stop] {
            accepted &= compare(RUNNER, pause, 11..=138);
        }
    }
    println!("90 ms relay candidate meets all control gates: {accepted}");
}

//! Replay the exact motion history and clock used by an observer. The vehicle
//! trajectory ends at the sampler, before any engine physics or seat handling.

#[path = "../../../americasm-proto/tests/support/netfeel_trace.rs"]
mod netfeel_trace;

use super::VehicleInterpBuffer;
use netfeel_trace::{Frame, Trace};
use std::time::Instant;

struct Report {
    n: usize,
    back: usize,
    jumps: usize,
    cv: f64,
    travel_cm: [f64; 4],
    delay_ms: f64,
}

fn percentile(sorted: &[f64], p: usize) -> f64 {
    sorted[(p * sorted.len()).div_ceil(100) - 1]
}

fn score(trace: &Trace, positions: &[[f32; 3]]) -> Report {
    let frames = &trace.frames;
    assert_eq!(frames.len(), positions.len(), "missing sampled frame");
    let radius = f64::from(trace.radius);
    let speed = f64::from(trace.speed);
    let w = speed / radius;
    let chord = 2. * radius * (0.05 * w).sin();
    let mut speeds = vec![];
    let mut errors = vec![];
    let mut delays = vec![];
    let mut back = 0;
    let mut jumps = 0;
    let mut start = 0;
    let xy = |i: usize| (f64::from(positions[i][0]), f64::from(positions[i][1]));
    for (i, f) in frames.iter().enumerate().filter(|(_, r)| r.measured) {
        let (x, y) = xy(i);
        let (a, b) = xy(i.checked_sub(1).expect("missing warmup"));
        let dt = f64::from(f.dt);
        let step = (x - a).hypot(y - b);
        speeds.push(step / dt);
        if (a * (y - b) - b * (x - a)) / a.hypot(b).max(0.01) < -0.05 {
            back += 1;
        }
        if step > (3. * speed * dt).max(1.) {
            jumps += 1;
        }

        // A 100 ms window rarely lands on an observer frame. Interpolate the
        // earlier point at that precise instant, also across uneven frame times.
        let cutoff = f.us.checked_sub(100_000).expect("short warmup");
        assert!(frames[start].us <= cutoff, "missing warmup coverage");
        while frames[start + 1].us <= cutoff {
            start += 1;
        }
        let u =
            (cutoff - frames[start].us) as f64 / (frames[start + 1].us - frames[start].us) as f64;
        let (x0, y0) = xy(start);
        let (x1, y1) = xy(start + 1);
        let distance = (x - (x0 + u * (x1 - x0))).hypot(y - (y0 + u * (y1 - y0)));
        errors.push(100. * (distance - chord).abs());
        // Effective age from the source angle on this circle, modulo one lap.
        let delta = f64::from(trace.phase) + f.us as f64 * 1e-6 * w - y.atan2(x);
        delays.push(1000. * delta.sin().atan2(delta.cos()) / w);
    }
    let n = speeds.len();
    assert!(n > 0);
    let mean = speeds.iter().sum::<f64>() / n as f64;
    assert!(mean > 1e-3, "motion missing");
    let var = speeds.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / n as f64;
    errors.sort_by(f64::total_cmp);
    delays.sort_by(f64::total_cmp);
    Report {
        n,
        back,
        jumps,
        cv: var.sqrt() / mean * 100.,
        travel_cm: [50, 95, 99, 100].map(|p| percentile(&errors, p)),
        delay_ms: percentile(&delays, 95),
    }
}

fn replay(trace: &Trace) -> Report {
    let epoch = Instant::now();
    let mut buf = VehicleInterpBuffer::default();
    let mut start = 0;
    let mut positions = Vec::with_capacity(trace.frames.len());
    for f in &trace.frames {
        let (last, earlier) = trace.poses[start..f.end]
            .split_last()
            .expect("frame without car");
        let p = buf
            .sample_motion(epoch, earlier, *last, f.render_ms, f.interval_ms)
            .expect("missing car sample");
        assert!(p.pos.iter().all(|v| v.is_finite()));
        positions.push(p.pos);
        start = f.end;
    }
    score(trace, &positions)
}

#[test]
#[ignore = "reads the three AM_NETFEEL_RECORD traces from the server netfeel_live exercise"]
fn replay_netfeel_ride() {
    let dir = std::env::var_os("AM_NETFEEL_REPLAY")
        .expect("point AM_NETFEEL_REPLAY at a recorded netfeel_live run");
    let mut failures = vec![];
    for link in ["lan", "wan", "rough"] {
        let path = std::path::Path::new(&dir).join(format!("{link}.car"));
        let input = std::fs::read_to_string(path).expect("read car replay");
        let trace = Trace::read(&input);
        let r = replay(&trace);
        println!(
            "{link} n={} CV={:.4}% back={} jumps={} travel_cm[p50,p95,p99,max]={:.4?} p95_age_ms={:.3}",
            r.n, r.cv, r.back, r.jumps, r.travel_cm, r.delay_ms
        );
        if r.n < 500 || r.jumps > 0 || r.back > 0 {
            failures.push(link);
        }
    }
    assert!(
        failures.is_empty(),
        "insufficient samples or discontinuous ride in {failures:?}"
    );
}

fn circular_ride() -> (Trace, Vec<[f32; 3]>) {
    let mut trace = Trace {
        speed: 20.,
        radius: 55.,
        phase: 3.,
        frames: vec![],
        poses: vec![],
    };
    let mut positions = vec![];
    for frame in 0..=115 {
        let us = frame * 17_000;
        trace.frames.push(Frame {
            us,
            dt: 0.017,
            measured: frame >= 16,
            render_ms: us / 1000,
            interval_ms: 40,
            end: 0,
        });
        let angle = trace.phase + (us as f32 * 1e-6 - 0.18) * trace.speed / trace.radius;
        positions.push([trace.radius * angle.cos(), trace.radius * angle.sin(), 20.]);
    }
    (trace, positions)
}

#[test]
fn detects_a_skipped_step_even_at_the_expected_average_speed() {
    let (trace, mut positions) = circular_ride();
    let raw = score(&trace, &positions);
    assert_eq!((raw.n, raw.back, raw.jumps), (100, 0, 0));
    assert!(raw.cv < 0.01 && raw.travel_cm[3] < 0.01);
    assert!((raw.delay_ms - 180.).abs() < 0.01);
    positions[33] = positions[29];
    let hit = score(&trace, &positions);
    assert_eq!((hit.back, hit.jumps), (1, 1));
    assert!(hit.travel_cm[3] > 100. && hit.cv > 30.);
    assert_eq!(trace.frames.len(), positions.len());
}

#[test]
#[should_panic(expected = "missing sampled frame")]
fn partial_playback_is_never_scored() {
    let (trace, mut positions) = circular_ride();
    positions.pop();
    score(&trace, &positions);
}

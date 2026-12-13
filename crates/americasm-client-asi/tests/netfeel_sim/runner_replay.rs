//! Same sender, relay and packet arrivals for every viewer. Time is virtual, in ms.
//! This stops at the interpolated target. A native body read needs a live game.

use super::{Link, Pipe, Rng};
use americasm::world_sync::blocked_foot_velocity;
use americasm_proto::{
    PROTOCOL_VERSION, Packet, PacketHeader, PacketPayload, PlayerId, PlayerState, RemotePlayer,
    RenderClock, SenderTimeline, UnreliableMsg, append_compact_player_state_wire,
    begin_compact_state_snapshot, decode_packet, encode_packet, finish_compact_snapshot_packet,
    relay_age_ms, resample_player_state,
};
use std::time::{Duration, Instant};

// The production pacer is private to runtime. Exercise it without exposing a test API.
#[path = "../../src/runtime/state_send.rs"]
mod state_send;

#[path = "runner_replay/horizon.rs"]
mod horizon;
#[path = "runner_replay/planner.rs"]
mod planner;
#[path = "runner_replay/sampling.rs"]
mod sampling;
#[path = "runner_replay/turn.rs"]
mod turn;

const CLEAN: Link = Link {
    name: "clean",
    one_way_ms: 0.,
    jitter_ms: 0.,
    loss: 0.,
};
const STABLE: Link = Link {
    name: "120ms",
    one_way_ms: 60.,
    ..CLEAN
};
// Pipe samples a uniform positive jitter. 20 + [0,60) represents 50 +/- 30.
const RUNNER: Link = Link {
    name: "runner",
    one_way_ms: 20.,
    jitter_ms: 60.,
    loss: 0.03,
};
const SENDER_EPOCH: u32 = 7_000;
const END: u64 = 8_000;
const WALK: std::ops::RangeInclusive<u64> = 750..=1_350;
const SPRINT: std::ops::RangeInclusive<u64> = 1_850..=3_250;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pause {
    None,
    Sender,
    Brake,
    Server,
    Viewer,
    Read(u64, sampling::Stall),
}

fn paused(ms: u64) -> bool {
    (2_200..2_380).contains(&ms)
}

// Walk, sprint, brake at 3.43 s, turn back, jump once, then rest for over a second.
fn route(ms: u64) -> PlayerState {
    let t = ms as f32 / 1000.;
    let x = 1.8 * (t - 0.5).clamp(0., 1.) + 5.5 * (t - 1.5).clamp(0., 1.93)
        - 5.5 * (t - 4.).clamp(0., 2.1);
    let vx = match ms {
        500..1500 => 1.8,
        1500..3430 => 5.5,
        4000..6100 => -5.5,
        _ => 0.,
    };
    let air = (t - 4.75).clamp(0., 0.6);
    let vz = if (4750..5350).contains(&ms) {
        3. - 10. * air
    } else {
        0.
    };
    PlayerState {
        player_id: PlayerId(2),
        pos: [x, 0., 10. + 5. * air * (0.6 - air)],
        vel: [vx, 0., vz],
        heading: if ms < 4000 { -1. } else { 1. } * std::f32::consts::FRAC_PI_2,
        ped_model: 1,
        ..PlayerState::default()
    }
}

fn header(seq: u32) -> PacketHeader {
    PacketHeader {
        version: PROTOCOL_VERSION,
        flags: 0,
        seq,
        ack: 0,
        ack_bits: 0,
    }
}

fn send(pipe: &mut Pipe<Vec<u8>>, rng: &mut Rng, link: Link, ms: u64, packet: Vec<u8>) {
    // Match the explicit 1% reorder burst in addition to natural jitter reordering.
    let extra = if link.loss > 0. && rng.unit() < 0.01 {
        15. + (rng.next_u64() % 35) as f64
    } else {
        0.
    };
    pipe.send(rng, link, ms as f64 + extra, packet);
}

struct Tape {
    delayed: Option<sampling::Sample>,
    arrivals: Vec<(f64, Vec<u8>)>,
    relay_peak_m: f32,
    // Source ms, last capture ms, projection age ms and excess cm beyond the known stop.
    first_overshoot: Option<(u64, u64, u64, f32)>,
    max_overshoot_m: f32,
    uplink_floor: u64,
    max_send_gap_ms: u64,
    first_stop: Option<(u64, u64)>,
    max_tick_gap_ms: u64,
}

fn publish(up: Link, down: Link, pause: Pause, seed: u64, phase: u64) -> Tape {
    publish_with(up, down, pause, seed, phase, resample_player_state)
}

fn publish_with(
    up: Link,
    down: Link,
    pause: Pause,
    seed: u64,
    phase: u64,
    relay: fn(&PlayerState, u64) -> PlayerState,
) -> Tape {
    publish_route(up, down, pause, seed, phase, relay, route)
}

fn publish_route(
    up: Link,
    down: Link,
    pause: Pause,
    seed: u64,
    phase: u64,
    relay: fn(&PlayerState, u64) -> PlayerState,
    route: fn(u64) -> PlayerState,
) -> Tape {
    let mut uplink = Pipe::new();
    let mut downlink = Pipe::new();
    let mut tx = Rng(seed);
    let mut rx = Rng(seed ^ 0x9e37_79b9_7f4a_7c15);
    let start = Instant::now();
    let mut pacer = state_send::StateSendPacer::new(start);
    let mut anchor = None;
    let mut seq = 0;
    let mut delayed = None;
    let mut reads = Vec::new();
    let (mut last_send, mut max_send_gap_ms) = (0, 0);
    for frame in 1..=30 * (END as u32 / 1000) {
        let elapsed = Duration::from_secs_f64(f64::from(frame) / 30.);
        let ms = elapsed.as_millis() as u64;
        let Some((read, sent)) = sampling::schedule(pause, ms) else {
            continue;
        };
        if (pause == Pause::Sender && paused(ms))
            || (pause == Pause::Brake && (3400..3580).contains(&ms))
            || !pacer.due(start + elapsed)
        {
            continue;
        }
        max_send_gap_ms = max_send_gap_ms.max(sent - last_send);
        last_send = sent;
        let mut state = route(read);
        reads.push(read);
        seq += 1;
        state.seq = seq;
        // read_local_player_state returns the default zero tick. Model the transport's
        // send_local_state rule on this connection clock without constructing a socket.
        if matches!(
            pause,
            Pause::Read(_, sampling::Stall::AfterReadWithCaptureStamp)
        ) {
            state.tick_ms = SENDER_EPOCH + read as u32;
        }
        if state.tick_ms == 0 {
            state.tick_ms = SENDER_EPOCH + sent as u32;
        }
        if sent != ms {
            delayed = Some(sampling::Sample {
                read,
                sent,
                stamp: u64::from(state.tick_ms - SENDER_EPOCH),
                relay: None,
            });
        }
        let (vel, next) = blocked_foot_velocity(state.pos, state.vel, anchor, start + elapsed);
        anchor = Some(next);
        state.vel = vel;
        let packet = Packet {
            header: header(seq),
            payload: PacketPayload::Unreliable(UnreliableMsg::LocalStateAcked {
                state,
                acked_snapshot_tick: 0,
                ack_bits: 0,
            }),
        };
        let bytes = encode_packet(&packet).unwrap();
        send(&mut uplink, &mut tx, up, sent, bytes);
    }

    let mut timeline = SenderTimeline::new();
    let mut latest = PlayerState::default();
    let (mut last_tick, mut max_tick_gap_ms) = (0, 0);
    let mut relay_peak_m = 0_f32;
    let mut first_overshoot = None;
    let mut first_stop = None;
    let mut max_overshoot_m = 0_f32;
    // The production relay timeline projects against the fastest path. Its offset
    // estimate is under test, so use the known minimum uplink delay as the reference.
    let uplink_floor = up.one_way_ms as u64;
    for ms in (phase..=END).step_by(40) {
        if pause == Pause::Server && paused(ms) {
            continue;
        }
        max_tick_gap_ms = max_tick_gap_ms.max(ms - last_tick);
        last_tick = ms;
        // Intake continues independently of publication. No anti-cheat or socket emulation.
        for (arrival, bytes) in uplink.recv_until(ms as f64) {
            let PacketPayload::Unreliable(UnreliableMsg::LocalStateAcked { state, .. }) =
                decode_packet(&bytes).unwrap().payload
            else {
                panic!("expected sender pose")
            };
            if state.seq <= latest.seq {
                continue;
            }
            let capture = reads[state.seq as usize - 1];
            assert_eq!(
                state.pos,
                route(capture).pos,
                "intake diverged at {capture}"
            );
            if (3430..4000).contains(&capture) && state.vel[0] == 0. {
                first_stop.get_or_insert((capture, arrival as u64));
            }
            timeline.observe(u64::from(state.tick_ms), arrival as u64);
            latest = state;
        }
        if latest.seq == 0 {
            continue;
        }
        let age = relay_age_ms(&timeline, u64::from(latest.tick_ms), ms).unwrap();
        let state = relay(&latest, age);
        let source = ms - uplink_floor;
        let read = reads[latest.seq as usize - 1];
        if let Some(sample) = delayed.as_mut()
            && sample.read == read
        {
            sample
                .relay
                .get_or_insert((source, age, (state.pos[0] - route(source).pos[0]) * 100.));
        }
        if SPRINT.contains(&source) {
            relay_peak_m = relay_peak_m.max((state.pos[0] - route(source).pos[0]).abs());
        }
        if (3430..4000).contains(&source) {
            let excess = state.pos[0] - route(source).pos[0];
            if excess > 0.001 {
                first_overshoot.get_or_insert((source, read, age, excess * 100.));
                max_overshoot_m = max_overshoot_m.max(excess);
            }
        }
        // One nearby runner, full publications. Keep the actual compact tick and wire precision.
        let tick = (ms / 40 + 1) as u32;
        let mut bytes = Vec::new();
        let count = begin_compact_state_snapshot(header(tick), tick, ms as u32, &mut bytes);
        append_compact_player_state_wire(&state, true, true, &mut bytes).unwrap();
        finish_compact_snapshot_packet(&mut bytes, count, 1);
        send(&mut downlink, &mut rx, down, ms, bytes);
    }
    Tape {
        delayed,
        arrivals: downlink.recv_until(END as f64),
        relay_peak_m,
        first_overshoot,
        max_overshoot_m,
        uplink_floor,
        max_send_gap_ms,
        first_stop,
        max_tick_gap_ms,
    }
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    wall: u64,
    source: u64,
    x: f32,
    vx: f32,
    heading: f32,
    z: f32,
}

fn view(tape: &Tape, fps: u64, poll_hz: u64, pause: bool) -> Vec<Frame> {
    let mut peer = RemotePlayer::new(PlayerId(2), "runner", 1);
    peer.set_snapshot_interval_ms(40);
    let mut clock = RenderClock::new(40.);
    let mut frames = Vec::new();
    let mut packets = tape.arrivals.iter().peekable();
    let mut last_poll = 0;
    let mut poll = 0;
    for frame in 0..=END * fps / 1000 {
        let wall = frame * 1000 / fps;
        while poll * 1000 / poll_hz <= wall {
            let at = poll * 1000 / poll_hz;
            poll += 1;
            if pause && paused(at) {
                continue;
            }
            while let Some((_, bytes)) = packets.next_if(|(arrival, _)| *arrival <= at as f64) {
                let PacketPayload::Unreliable(UnreliableMsg::StateSnapshot {
                    server_tick,
                    server_time_ms,
                    states,
                }) = decode_packet(bytes).unwrap().payload
                else {
                    panic!("expected server pose")
                };
                let stamp = u64::from(server_time_ms);
                let state = states.into_iter().next().unwrap();
                assert_eq!(state.seq, server_tick);
                clock.observe_polled(at, stamp, at - last_poll);
                peer.push_snapshot_with_server_time(state, at, stamp);
            }
            last_poll = at;
        }
        if pause && paused(wall) {
            continue;
        }
        if let Some(render) = clock.render_ms(wall)
            && let Some(pose) = peer.sample_at_server_time(render)
        {
            frames.push(Frame {
                wall,
                source: render.saturating_sub(tape.uplink_floor),
                x: pose.pos[0],
                vx: pose.vel[0],
                heading: pose.heading,
                z: pose.pos[2],
            });
        }
    }
    frames
}

#[derive(Default)]
struct Readout {
    travel_cm: Vec<f32>,
    walk_cm: Vec<f32>,
    brake_cm: Vec<f32>,
    worst_height_error_m: f32,
    bad_jump_counts: usize,
    turn_peak_m: f32,
    delay_ms: Vec<f32>,
    target_peak_m: f32,
    back_m: f32,
    max_frame_gap: u64,
}

impl Readout {
    fn record(&mut self, frames: &[Frame]) {
        let mut start = 0;
        let mut brake = 0.;
        let mut launches = 0;
        let mut turn_peak = 0_f32;
        for pair in frames.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            assert!(b.source >= a.source);
            self.max_frame_gap = self.max_frame_gap.max(b.wall - a.wall);
            // End before the intentional reversal. Count actual retreats, not distance to the stop.
            if (3250..4000).contains(&b.source) {
                brake += (a.x - b.x).max(0.);
            }
            let expected = route(b.source).pos;
            if (4000..4500).contains(&b.source) {
                turn_peak = turn_peak.max((b.x - expected[0]).abs());
            }
            launches += usize::from(a.z < 10.2 && b.z >= 10.2);
            self.worst_height_error_m = self.worst_height_error_m.max((b.z - expected[2]).abs());
            let (window, travel) = if SPRINT.contains(&b.source) {
                self.delay_ms.push((b.wall - b.source) as f32);
                self.target_peak_m = self.target_peak_m.max((b.x - expected[0]).abs());
                self.back_m = self.back_m.max(a.x - b.x);
                (SPRINT, &mut self.travel_cm)
            } else if WALK.contains(&b.source) {
                (WALK, &mut self.walk_cm)
            } else {
                continue;
            };
            // 100 ms of observed travel vs the reference over the same source interval.
            // A viewer stall leaves no observations inside the missing interval.
            while frames[start].wall + 100 < b.wall {
                start += 1;
            }
            let prev = frames[start];
            if prev.wall + 100 == b.wall && window.contains(&prev.source) {
                let expected = route(b.source).pos[0] - route(prev.source).pos[0];
                travel.push(((b.x - prev.x) - expected).abs() * 100.);
            }
        }
        self.brake_cm.push(brake * 100.);
        self.turn_peak_m = self.turn_peak_m.max(turn_peak);
        self.bad_jump_counts += usize::from(launches != 1);
        assert!((frames.last().unwrap().x - route(END).pos[0]).abs() < 0.001);
    }

    fn print(&mut self, link: &str, fps: u64, poll: u64, pause: Pause, relay_peak: f32) {
        self.walk_cm.sort_by(f32::total_cmp);
        self.brake_cm.sort_by(f32::total_cmp);
        self.travel_cm.sort_by(f32::total_cmp);
        self.delay_ms.sort_by(f32::total_cmp);
        let percentile = |values: &[f32], p: usize| values[(values.len() * p).div_ceil(100) - 1];
        println!(
            "{link:>8} fps={fps} poll={poll} pause={pause:?} n={} sprint 100ms cm p50/p95/p99/max={:.2}/{:.2}/{:.2}/{:.2} relay/target peak cm={:.2}/{:.2} worst back cm={:.2} delay p95 ms={:.0} max frame gap ms={}",
            self.travel_cm.len(),
            percentile(&self.travel_cm, 50),
            percentile(&self.travel_cm, 95),
            percentile(&self.travel_cm, 99),
            percentile(&self.travel_cm, 100),
            relay_peak * 100.,
            self.target_peak_m * 100.,
            self.back_m * 100.,
            percentile(&self.delay_ms, 95),
            self.max_frame_gap
        );
        println!(
            "walk 100ms p95 cm={:.2} brake retreat p95/max cm={:.2}/{:.2} turn peak cm={:.2} height peak error cm={:.2} trials with rise count != 1: {}",
            percentile(&self.walk_cm, 95),
            percentile(&self.brake_cm, 95),
            percentile(&self.brake_cm, 100),
            self.turn_peak_m * 100.,
            self.worst_height_error_m * 100.,
            self.bad_jump_counts
        );
    }
}

// Compare observers on the same source timeline, never by frame index. Interpolate only
// between adjacent rendered frames in the steady sprint, never across a viewer stall.
fn paired_gap(a: &[Frame], b: &[Frame]) -> f32 {
    let mut gap = 0_f32;
    let mut count = 0;
    for f in a.iter().filter(|f| SPRINT.contains(&f.source)) {
        let j = b.partition_point(|g| g.source < f.source);
        let (left, right) = (b[j - 1], b[j]);
        if right.wall - left.wall > 50 {
            continue;
        }
        let t = (f.source - left.source) as f32 / (right.source - left.source) as f32;
        let x = left.x + t * (right.x - left.x);
        gap = gap.max((f.x - x).abs());
        count += 1;
    }
    assert!(count > 10);
    gap
}

#[test]
fn same_packets_at_four_frame_rates_and_independent_poll_rates() {
    for (profile, up, down) in [
        ("clean", CLEAN, CLEAN),
        ("120ms", STABLE, STABLE),
        ("up", RUNNER, CLEAN),
        ("down", CLEAN, RUNNER),
        ("both", RUNNER, RUNNER),
    ] {
        let rates = [
            (30, 30),
            (60, 60),
            (20, 20),
            (120, 120),
            (30, 120),
            (60, 30),
        ];
        let mut results = rates.map(|_| Readout::default());
        let mut peak = 0_f32;
        let mut pair_peak = 0_f32;
        // Varying a seed has no effect on a fixed-delay link.
        let fixed = up.loss == 0. && down.loss == 0.;
        let seeds = if fixed { 1 } else { 10 };
        for seed in 1..=seeds {
            for phase in [0, 10, 20, 30] {
                let tape = publish(up, down, Pause::None, seed * 0x1234_5678, phase);
                assert!(tape.max_send_gap_ms <= 34 && tape.max_tick_gap_ms == 40);
                peak = peak.max(tape.relay_peak_m);
                let views = rates.map(|(fps, poll)| view(&tape, fps, poll, false));
                for (readout, frames) in results.iter_mut().zip(&views) {
                    readout.record(frames);
                    if fixed {
                        assert!(frames.iter().any(|f| f.z > 10.35), "missing jump");
                        let returning = frames.iter().find(|f| f.source > 5000).unwrap();
                        assert!(returning.x < route(3430).pos[0] - 4., "missing turn");
                    }
                }
                for (a, b) in [(0, 1), (1, 0), (2, 3), (3, 2), (4, 5)] {
                    pair_peak = pair_peak.max(paired_gap(&views[a], &views[b]));
                }
            }
        }
        println!(
            "{profile} maximum matched viewer gap cm={:.3}",
            pair_peak * 100.
        );
        for ((fps, poll), mut metrics) in rates.into_iter().zip(results) {
            metrics.print(profile, fps, poll, Pause::None, peak);
            assert!(metrics.back_m <= 0.05, "backstep on {profile} at {fps} fps");
            if fixed {
                assert!(peak < 0.001 && metrics.target_peak_m < 0.01 && pair_peak < 0.01);
                assert_eq!(metrics.bad_jump_counts, 0);
            }
        }
    }
}

#[test]
fn isolate_a_pause_on_each_clock() {
    for pause in [
        Pause::None,
        Pause::Sender,
        Pause::Brake,
        Pause::Server,
        Pause::Viewer,
    ] {
        let tape = publish(CLEAN, CLEAN, pause, 42, 0);
        let reference = view(&tape, 60, 60, false);
        let mut m = Readout::default();
        let observer = view(&tape, 30, 30, pause == Pause::Viewer);
        m.record(&observer);
        m.print("clean", 30, 30, pause, tape.relay_peak_m);
        println!(
            "send gap={}ms publication gap={}ms matched gap={:.2}cm",
            tape.max_send_gap_ms,
            tape.max_tick_gap_ms,
            paired_gap(&observer, &reference) * 100.
        );
        println!(
            "first stop (capture, intake ms)={:?}, first relay overshoot (source ms, capture ms, projection ms, excess cm)={:?}, max cm={:.2}",
            tape.first_stop,
            tape.first_overshoot,
            tape.max_overshoot_m * 100.
        );
        assert_eq!(
            tape.max_send_gap_ms >= 180,
            matches!(pause, Pause::Sender | Pause::Brake)
        );
        assert_eq!(tape.max_tick_gap_ms >= 180, pause == Pause::Server);
        assert_eq!(m.max_frame_gap >= 180, pause == Pause::Viewer);
        if pause != Pause::Sender {
            assert!(tape.relay_peak_m < 0.001);
        }
        let (capture, intake) = tape.first_stop.unwrap();
        assert_eq!(capture, intake);
        if pause != Pause::Brake {
            assert!(tape.first_overshoot.is_none());
        } else {
            assert!(capture >= 3580);
            assert!(
                tape.max_overshoot_m <= 0.309,
                "projection exceeded 120 ms from the last stride at 3366 ms"
            );
        }
        if pause == Pause::Viewer {
            let mut other = Readout::default();
            other.record(&reference);
            assert!(other.target_peak_m < 0.01);
        }
    }
}

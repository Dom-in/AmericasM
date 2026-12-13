//! The script tick has a working clock, a later pose read and a still later send.
//! Keep all three on the same virtual clock. A blocked tick cannot start another read.
use super::{CLEAN, Pause, publish, view};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Stall {
    BeforeRead,
    AfterRead,
    AfterReadWithCaptureStamp,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Sample {
    pub read: u64,
    pub sent: u64,
    pub stamp: u64,
    pub relay: Option<(u64, u64, f32)>,
}

pub(super) fn schedule(pause: Pause, ms: u64) -> Option<(u64, u64)> {
    if let Pause::Read(at, stall) = pause {
        if ms == at {
            let sent = ms + 180;
            let read = if stall == Stall::BeforeRead { sent } else { ms };
            return Some((read, sent));
        }
        if (at..at + 180).contains(&ms) {
            return None;
        }
    }
    Some((ms, ms))
}

#[test]
fn age_at_the_relay_distinguishes_a_blocked_read_from_a_stale_send() {
    for at in [2200, 3400] {
        for phase in [0, 10, 20, 30] {
            for stall in [
                Stall::BeforeRead,
                Stall::AfterRead,
                Stall::AfterReadWithCaptureStamp,
            ] {
                let tape = publish(CLEAN, CLEAN, Pause::Read(at, stall), 42, phase);
                let delayed = tape.delayed.unwrap();
                let frames = view(&tape, 30, 30, false);
                let peak = frames
                    .iter()
                    .filter(|f| (at..at + 400).contains(&f.source))
                    .map(|f| (f.x - super::route(f.source).pos[0]).abs() * 100.)
                    .fold(0_f32, f32::max);
                println!(
                    "stall={stall:?} at={at} phase={phase} {delayed:?} target_peak_cm={peak:.2}"
                );
                assert_eq!(delayed.sent, at + 180);
                assert_eq!(
                    delayed.sent - delayed.read,
                    if stall == Stall::BeforeRead { 0 } else { 180 }
                );
                assert_eq!(
                    delayed.stamp,
                    if stall == Stall::AfterReadWithCaptureStamp {
                        delayed.read
                    } else {
                        delayed.sent
                    }
                );
                if phase < 20 {
                    // The next fresh frame supersedes the stale sample before publication.
                    assert!(delayed.relay.is_none());
                } else {
                    let (tick, age, residual_cm) = delayed.relay.unwrap();
                    assert_eq!(tick, at + 160 + phase);
                    assert_eq!(age, (tick - delayed.stamp).min(120));
                    if at == 2200 {
                        let missing = tick - delayed.read - age;
                        assert!((residual_cm + missing as f32 * 0.55).abs() < 0.01);
                    }
                }
            }
        }
    }
}

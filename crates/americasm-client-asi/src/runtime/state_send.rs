use std::time::{Duration, Instant};

const PERIOD: Duration = Duration::from_nanos(1_000_000_000 / 30);

/// One fresh pose per script tick at most. Keep the fractional frame left
/// over at the deadline, otherwise 31–59 FPS sends only every second frame.
pub(super) struct StateSendPacer {
    next: Instant,
    sent: Instant,
}

impl StateSendPacer {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            next: now + PERIOD,
            sent: now,
        }
    }

    pub(super) fn due(&mut self, now: Instant) -> bool {
        if now < self.next || now.saturating_duration_since(self.sent) < PERIOD / 2 {
            return false;
        }
        self.sent = now;
        // A stall cannot be paid back by sending the same pose several times.
        self.next = if now.duration_since(self.next) >= PERIOD {
            now + PERIOD
        } else {
            self.next + PERIOD
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_send_uses_the_available_frames_up_to_30_hz() {
        let start = Instant::now();
        let mut worst = 0;
        for fps in [15_u32, 21, 29, 30, 31, 35, 40, 45, 50, 59, 60, 75, 120, 144] {
            let mut pacer = StateSendPacer::new(start);
            let mut sent = 0_u32;
            for frame in 1..=10 * fps {
                let t = start + Duration::from_secs_f64(f64::from(frame) / f64::from(fps));
                sent += u32::from(pacer.due(t));
            }
            println!("{fps} fps: {sent} sends in 10 s");
            worst = worst.max(sent.abs_diff(fps.min(30) * 10));
        }
        assert!(worst <= 1, "largest deviation in ten seconds was {worst}");
    }

    #[test]
    fn state_send_never_bursts_or_replays_a_stalled_frame() {
        let start = Instant::now();
        let mut pacer = StateSendPacer::new(start);
        let mut previous = start;
        let mut t = start;
        for ms in [65, 2, 1, 7, 5, 28, 17, 24, 1320, 3, 5, 32, 1, 5, 10, 20] {
            t += Duration::from_millis(ms);
            if pacer.due(t) {
                assert!(t.duration_since(previous) >= Duration::from_millis(16));
                previous = t;
            }
            assert!(!pacer.due(t));
        }
        assert!(t.duration_since(previous) < Duration::from_millis(34));
    }
}

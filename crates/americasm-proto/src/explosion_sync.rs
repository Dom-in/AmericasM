//! Explosions seen by one player, shown to every player near them.
//!
//! The game has no event for "an explosion happened", only questions: is there an explosion in
//! this sphere, in this box, of this type here. So each game asks every frame whether one is near
//! it, narrows down where by halving boxes ([`locate`]), and reports it once ([`SeenExplosions`]).
//! The server checks the report and passes it to the players near it ([`RelayGuard`]), whose
//! games show the fire, sound and shake without damage (hits between players already travel on
//! their own).
//!
//! Everything here is pure; the game client asks the natives and shows the result.

use crate::codec::CodecError;

/// Reliable NetEvent carrying one [`ExplosionReport`] (client to server, then server to clients).
pub const EVENT_EXPLOSION: &str = "__americasm:explosion";

/// How far around the player the game is asked for explosions.
pub const SCAN_RADIUS_M: f32 = 250.0;
/// Boxes are halved down to this size to find where one is.
pub const LEAF_M: f32 = 2.0;
/// Most box questions in one frame.
pub const LOCATE_BUDGET: usize = 256;
/// The same spot again within this distance and time is the same explosion.
pub const SAME_M: f32 = 4.0;
pub const SAME_MS: u64 = 1_500;
/// An explosion this game showed for someone else is not reported back, within this distance
/// and time.
pub const THEIRS_M: f32 = 8.0;
pub const THEIRS_MS: u64 = 3_000;
/// Explosion types asked at a found spot (the game's own list starts at 0, grenade).
pub const KIND_COUNT: i32 = 83;
/// Shown when the type couldn't be told: a plain blast.
pub const KIND_FALLBACK: i32 = 2;

/// [`ExplosionReport::flags`]: a car of the reporter's blew up there.
pub const FLAG_VEHICLE: u8 = 1 << 0;

/// Server: a report farther than this from its sender is refused.
pub const RELAY_MAX_FROM_SENDER_M: f32 = 400.0;
/// Server: reports per second per player, and the burst allowed.
pub const RELAY_RATE_PER_S: f32 = 8.0;
pub const RELAY_BURST: f32 = 16.0;
/// Server: players this close to an explosion are told.
pub const RELAY_RADIUS_M: f32 = 400.0;

const REPORT_LEN: usize = 17;

/// One explosion: where, its type (`-1`: not known) and [`FLAG_VEHICLE`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExplosionReport {
    pub pos: [f32; 3],
    pub kind: i32,
    pub flags: u8,
}

impl ExplosionReport {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(REPORT_LEN);
        for v in self.pos {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.kind.to_le_bytes());
        out.push(self.flags);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, CodecError> {
        if bytes.len() < REPORT_LEN {
            return Err(CodecError::Truncated {
                needed: REPORT_LEN,
                remaining: bytes.len(),
            });
        }
        if bytes.len() > REPORT_LEN {
            return Err(CodecError::TrailingBytes(bytes.len() - REPORT_LEN));
        }
        let f = |i: usize| f32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        let pos = [f(0), f(4), f(8)];
        if pos.iter().any(|v| !v.is_finite()) {
            return Err(CodecError::NonFiniteFloat);
        }
        let kind = i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        Ok(Self {
            pos,
            kind,
            flags: bytes[16] & FLAG_VEHICLE,
        })
    }

    /// The type to show: the reported one when it is in the game's list, else a plain blast.
    pub fn kind_to_show(&self) -> i32 {
        if (0..KIND_COUNT).contains(&self.kind) {
            self.kind
        } else {
            KIND_FALLBACK
        }
    }
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum()
}

/// Finds where explosions are inside the cube of half-size `radius` around `center`, asking
/// `in_box(min, max)` at most `budget` times. Each box that holds one is halved along its
/// longest side until it is `leaf` wide; the centres of those boxes come back, one per
/// explosion (leaves closer than [`SAME_M`] count as one).
pub fn locate(
    center: [f32; 3],
    radius: f32,
    leaf: f32,
    budget: usize,
    mut in_box: impl FnMut([f32; 3], [f32; 3]) -> bool,
) -> Vec<[f32; 3]> {
    let mut found: Vec<[f32; 3]> = Vec::new();
    let mut stack = vec![(
        [center[0] - radius, center[1] - radius, center[2] - radius],
        [center[0] + radius, center[1] + radius, center[2] + radius],
    )];
    let mut asked = 0usize;
    while let Some((lo, hi)) = stack.pop() {
        if asked >= budget {
            break;
        }
        asked += 1;
        if !in_box(lo, hi) {
            continue;
        }
        let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        let axis = (0..3)
            .max_by(|&a, &b| size[a].total_cmp(&size[b]))
            .unwrap_or(0);
        if size[axis] <= leaf {
            let mid = [
                (lo[0] + hi[0]) * 0.5,
                (lo[1] + hi[1]) * 0.5,
                (lo[2] + hi[2]) * 0.5,
            ];
            if found.iter().all(|&p| dist2(p, mid) > SAME_M * SAME_M) {
                found.push(mid);
            }
            continue;
        }
        let cut = (lo[axis] + hi[axis]) * 0.5;
        let mut hi_a = hi;
        hi_a[axis] = cut;
        let mut lo_b = lo;
        lo_b[axis] = cut;
        stack.push((lo_b, hi));
        stack.push((lo, hi_a));
    }
    found
}

/// Explosions this game has seen lately: its own (reported) and others' (shown here).
#[derive(Clone, Debug, Default)]
pub struct SeenExplosions {
    seen: Vec<(u64, [f32; 3], bool)>,
}

impl SeenExplosions {
    fn forget(&mut self, now_ms: u64) {
        self.seen.retain(|&(t, _, theirs)| {
            now_ms.saturating_sub(t) <= if theirs { THEIRS_MS } else { SAME_MS }
        });
    }

    /// An explosion shown here for another player (or made here, as a copy of a car blown up):
    /// not ours to report.
    pub fn note_theirs(&mut self, pos: [f32; 3], now_ms: u64) {
        self.forget(now_ms);
        self.seen.push((now_ms, pos, true));
    }

    /// True when an explosion found at `pos` is new and ours: report it. It is remembered either
    /// way.
    pub fn should_report(&mut self, pos: [f32; 3], now_ms: u64) -> bool {
        self.forget(now_ms);
        let known = self.seen.iter().any(|&(_, p, theirs)| {
            let r = if theirs { THEIRS_M } else { SAME_M };
            dist2(p, pos) <= r * r
        });
        if let Some(own) = self
            .seen
            .iter_mut()
            .find(|(_, p, theirs)| !*theirs && dist2(*p, pos) <= SAME_M * SAME_M)
        {
            own.0 = now_ms;
        } else if !known {
            self.seen.push((now_ms, pos, false));
        }
        !known
    }
}

/// Server side: whether a report is passed on.
#[derive(Clone, Debug, Default)]
pub struct RelayGuard {
    /// Per player: tokens left and when they were last topped up.
    buckets: std::collections::HashMap<u16, (f32, u64)>,
    recent: Vec<(u64, [f32; 3])>,
}

impl RelayGuard {
    /// True when `report` from player `sender` (standing at `sender_pos`) should be passed on.
    /// Refuses one far from its sender, one over the rate, and one another player already
    /// reported (two games that both saw it).
    pub fn admit(
        &mut self,
        sender: u16,
        sender_pos: [f32; 3],
        report: &ExplosionReport,
        now_ms: u64,
    ) -> bool {
        if dist2(sender_pos, report.pos) > RELAY_MAX_FROM_SENDER_M * RELAY_MAX_FROM_SENDER_M {
            return false;
        }
        let (tokens, at) = self.buckets.entry(sender).or_insert((RELAY_BURST, now_ms));
        let dt = now_ms.saturating_sub(*at) as f32 / 1000.0;
        *tokens = (*tokens + dt * RELAY_RATE_PER_S).min(RELAY_BURST);
        *at = now_ms;
        if *tokens < 1.0 {
            return false;
        }
        *tokens -= 1.0;
        self.recent
            .retain(|&(t, _)| now_ms.saturating_sub(t) <= SAME_MS);
        if self
            .recent
            .iter()
            .any(|&(_, p)| dist2(p, report.pos) <= SAME_M * SAME_M)
        {
            return false;
        }
        self.recent.push((now_ms, report.pos));
        true
    }

    /// Forgets a player who left.
    pub fn forget_player(&mut self, sender: u16) {
        self.buckets.remove(&sender);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(p: [f32; 3], lo: [f32; 3], hi: [f32; 3]) -> bool {
        (0..3).all(|k| lo[k] <= p[k] && p[k] <= hi[k])
    }

    #[test]
    fn report_round_trips_and_rejects_bad_input() {
        let r = ExplosionReport {
            pos: [1.5, -20.0, 30.25],
            kind: 7,
            flags: FLAG_VEHICLE,
        };
        let wire = r.encode();
        assert_eq!(wire.len(), 17);
        assert_eq!(ExplosionReport::decode(&wire).unwrap(), r);
        assert!(ExplosionReport::decode(&wire[..16]).is_err());
        let mut long = wire.clone();
        long.push(0);
        assert!(ExplosionReport::decode(&long).is_err());
        let mut nan = wire.clone();
        nan[0..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(ExplosionReport::decode(&nan).is_err());
        let mut odd = wire;
        odd[16] = 0xFF;
        assert_eq!(ExplosionReport::decode(&odd).unwrap().flags, FLAG_VEHICLE);
    }

    #[test]
    fn unknown_kinds_show_as_a_plain_blast() {
        let mut r = ExplosionReport {
            pos: [0.0; 3],
            kind: -1,
            flags: 0,
        };
        assert_eq!(r.kind_to_show(), KIND_FALLBACK);
        r.kind = 500;
        assert_eq!(r.kind_to_show(), KIND_FALLBACK);
        r.kind = 0;
        assert_eq!(r.kind_to_show(), 0);
    }

    #[test]
    fn one_explosion_is_found_within_two_metres_in_budget() {
        let blast = [123.4, -87.6, 12.3];
        let mut asked = 0;
        let found = locate(
            [100.0, -100.0, 10.0],
            SCAN_RADIUS_M,
            LEAF_M,
            LOCATE_BUDGET,
            |lo, hi| {
                asked += 1;
                inside(blast, lo, hi)
            },
        );
        assert_eq!(found.len(), 1);
        assert!(dist2(found[0], blast).sqrt() <= LEAF_M);
        assert!(asked <= 64, "asked {asked}");
    }

    #[test]
    fn two_explosions_far_apart_are_two() {
        let a = [10.0, 10.0, 0.0];
        let b = [-150.0, 90.0, 5.0];
        let found = locate([0.0; 3], SCAN_RADIUS_M, LEAF_M, LOCATE_BUDGET, |lo, hi| {
            inside(a, lo, hi) || inside(b, lo, hi)
        });
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn an_empty_world_costs_one_question() {
        let mut asked = 0;
        let found = locate([0.0; 3], SCAN_RADIUS_M, LEAF_M, LOCATE_BUDGET, |_, _| {
            asked += 1;
            false
        });
        assert!(found.is_empty());
        assert_eq!(asked, 1);
    }

    #[test]
    fn the_budget_is_kept() {
        let mut asked = 0;
        let _ = locate([0.0; 3], SCAN_RADIUS_M, LEAF_M, 10, |_, _| {
            asked += 1;
            true
        });
        assert_eq!(asked, 10);
    }

    #[test]
    fn an_explosion_is_reported_once_while_it_burns() {
        let mut seen = SeenExplosions::default();
        let p = [5.0, 5.0, 0.0];
        assert!(seen.should_report(p, 0));
        assert!(!seen.should_report([6.0, 5.0, 0.0], 500));
        assert!(!seen.should_report(p, 1_900));
        assert!(seen.should_report(p, 1_900 + SAME_MS + 1));
        assert!(seen.should_report([50.0, 5.0, 0.0], 3_500));
    }

    #[test]
    fn one_shown_for_someone_else_is_not_reported_back() {
        let mut seen = SeenExplosions::default();
        seen.note_theirs([0.0; 3], 0);
        assert!(!seen.should_report([6.0, 0.0, 0.0], 100));
        assert!(!seen.should_report([0.0; 3], THEIRS_MS));
        assert!(seen.should_report([0.0; 3], THEIRS_MS + SAME_MS + 2));
    }

    #[test]
    fn server_refuses_far_reports_floods_and_doubles() {
        let mut g = RelayGuard::default();
        let at = |x: f32| ExplosionReport {
            pos: [x, 0.0, 0.0],
            kind: 2,
            flags: 0,
        };
        assert!(!g.admit(1, [0.0; 3], &at(500.0), 0));
        assert!(g.admit(1, [0.0; 3], &at(10.0), 0));
        assert!(
            !g.admit(2, [0.0; 3], &at(12.0), 100),
            "second game, same blast"
        );
        let mut passed = 0;
        for i in 0..40 {
            if g.admit(3, [0.0; 3], &at(20.0 + 10.0 * i as f32), 200) {
                passed += 1;
            }
        }
        assert_eq!(passed, RELAY_BURST as usize);
        assert!(g.admit(3, [0.0; 3], &at(-100.0), 200 + 1_000));
    }
}

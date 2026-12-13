//! Jumps, falls, vaults and climbs of the local player, sent as `player_flags` with its state.
//!
//! Read every tick from the ped's motion component (`ped_comp_motion_data`, the object the
//! game keeps the ped's movement in), on build b99f876b:
//!
//! - Jumps, from the game's own jump state. Traced in game on five jumps, the same each time:
//!   `+0x1708` goes 0 -> 2 one frame after the jump press and back to 0 on the landing frame
//!   (wind-up included), and `+0x1b8c` is 1 from lift-off to the same landing frame. The height
//!   hardly shows a jump (about 0.15 m, starting about 1 s after the press at 6 fps), so the
//!   height is not used for jumps.
//! - Vaults and climbs, from the action request: when one starts the game fills flags
//!   (`+0x1b10`) for a frame or two, with the point it aims at (the top of the fence or ledge)
//!   at `+0x1730`. Between actions they are zero; a plain jump does not set them. Under 1.3 m
//!   above the feet is a vault, higher a climb.
//! - Falls, from the physics vertical speed: down faster than 4 m/s with no jump first, until
//!   the speed settles.
//!
//! A teleport or a respawn puts the ped a little above the ground and drops it: after one (and
//! after any move over 4 m in a tick) nothing is read for 1 s.
//!
//! `AMERICASM_ACTION_TRACE=1` logs every change of the three raw values.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use americasm_proto::player_flags;

/// In the motion component: the jump state, a set of bits. Bit [`MOTION_JUMP_STATE_ON`] is on for
/// the whole jump; other bits can be on at the same time (in game: 8 standing, 10 jumping).
pub const MOTION_JUMP_STATE_OFF: usize = 0x1708;
/// The bit of [`MOTION_JUMP_STATE_OFF`] that is on while jumping.
pub const MOTION_JUMP_STATE_ON: u32 = 2;
/// In the motion component: "in the air" (u32: 1 from lift-off to landing, else 0).
pub const MOTION_IN_AIR_OFF: usize = 0x1b8c;
/// In the motion component: the action request's flags (u32, 0 between actions).
pub const MOTION_REQUEST_FLAGS_OFF: usize = 0x1b10;
/// In the motion component: the world point the request aims at (3 x f32).
pub const MOTION_REQUEST_TARGET_OFF: usize = 0x1730;

/// Downward speed (m/s) that is a fall when no jump came first.
pub const FALL_DOWN_MPS: f32 = -4.0;
/// A fall is over once the vertical speed is under this (m/s) ...
const FALL_LANDED_MPS: f32 = 0.5;
/// ... and it is at least this old.
const FALL_MIN: Duration = Duration::from_millis(250);
/// The longest a jump or a fall lasts, in case its end is missed.
const JUMP_MAX: Duration = Duration::from_secs(10);
const FALL_MAX: Duration = Duration::from_secs(20);
/// How long a vault or climb is shown.
pub const CLIMB_FOR: Duration = Duration::from_millis(1200);
/// A request aiming lower than this above the ped's origin (m) is a vault, higher a climb.
pub const VAULT_BELOW_M: f32 = 1.3;
/// Farther than this (m) between two readings is a teleport, not a move.
const TELEPORT_M: f32 = 4.0;
/// After a teleport or a respawn, nothing is read for this long.
pub const SETTLE: Duration = Duration::from_secs(1);

/// One tick's raw values from the motion component.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MotionReading {
    pub jump_state: u32,
    pub in_air: u32,
    pub request: u32,
    /// Where the request aims, in the world (zero when it has none).
    pub target: [f32; 3],
}

impl MotionReading {
    pub fn jumping(&self) -> bool {
        self.jump_state & MOTION_JUMP_STATE_ON != 0
    }
}

/// What started or ended this tick, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalActionEvent {
    Jump,
    Fall,
    Vault,
    Climb,
    Land,
}

impl LocalActionEvent {
    pub fn name(self) -> &'static str {
        match self {
            Self::Jump => "jump",
            Self::Fall => "fall",
            Self::Vault => "vault",
            Self::Climb => "climb",
            Self::Land => "land",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Air {
    Ground,
    Jump(Instant),
    Fall(Instant),
    Vault(Instant),
    Climb(Instant),
}

/// The local player's movement state, tick by tick.
#[derive(Clone, Debug)]
pub struct LocalActionTracker {
    air: Air,
    jumping: bool,
    request: bool,
    last_pos: Option<[f32; 3]>,
    settle_until: Option<Instant>,
}

impl Default for LocalActionTracker {
    fn default() -> Self {
        Self {
            air: Air::Ground,
            jumping: false,
            request: false,
            last_pos: None,
            settle_until: None,
        }
    }
}

/// How high above `pos` (m) a request's point is; `None` when it has none (zero, not finite or
/// far away).
pub fn aim_height(target: [f32; 3], pos: [f32; 3]) -> Option<f32> {
    let usable = target.iter().all(|v| v.is_finite())
        && target.iter().any(|v| *v != 0.0)
        && (0..3).all(|i| (target[i] - pos[i]).abs() < 10.0);
    usable.then(|| target[2] - pos[2])
}

impl LocalActionTracker {
    /// The ped was put somewhere (a respawn, a revive, a teleport): it settles first.
    pub fn settle(&mut self, now: Instant) {
        self.settle_until = Some(now + SETTLE);
        self.air = Air::Ground;
        // The next sample belongs to the new location, even after a gap in readings.
        self.last_pos = None;
    }

    /// Takes one tick. `reading` is `None` when the motion component is not there; `on_foot` is
    /// false in a car or while dead (then nothing is in progress). Returns what started or
    /// ended in this tick. Calling it twice in a tick with the same values changes nothing.
    pub fn step(
        &mut self,
        reading: Option<MotionReading>,
        pos: [f32; 3],
        vz: f32,
        on_foot: bool,
        now: Instant,
    ) -> Option<LocalActionEvent> {
        if !pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let teleported = self.last_pos.is_some_and(|p| {
            let d2: f32 = (0..3).map(|i| (pos[i] - p[i]).powi(2)).sum();
            d2 > TELEPORT_M * TELEPORT_M
        });
        if on_foot && teleported {
            self.settle(now);
        }
        self.last_pos = on_foot.then_some(pos);
        let r = reading.unwrap_or_default();
        let new_jump = r.jumping() && !self.jumping;
        self.jumping = r.jumping();
        let request = r.request != 0;
        let new_request = request && !self.request;
        self.request = request;
        if !on_foot || reading.is_none() {
            let was = self.air;
            self.air = Air::Ground;
            return (was != Air::Ground).then_some(LocalActionEvent::Land);
        }
        if self.settle_until.is_some_and(|t| now < t) {
            self.air = Air::Ground;
            return None;
        }
        self.settle_until = None;
        let vz = if vz.is_finite() { vz } else { 0.0 };
        if new_request {
            return Some(match aim_height(r.target, pos) {
                Some(h) if h < VAULT_BELOW_M => {
                    self.air = Air::Vault(now);
                    LocalActionEvent::Vault
                }
                _ => {
                    self.air = Air::Climb(now);
                    LocalActionEvent::Climb
                }
            });
        }
        match self.air {
            Air::Ground | Air::Fall(_) if new_jump => {
                self.air = Air::Jump(now);
                Some(LocalActionEvent::Jump)
            }
            Air::Ground => {
                if vz < FALL_DOWN_MPS {
                    self.air = Air::Fall(now);
                    return Some(LocalActionEvent::Fall);
                }
                None
            }
            Air::Jump(since) => {
                let ended = !r.jumping() && r.in_air == 0;
                if ended || now.saturating_duration_since(since) >= JUMP_MAX {
                    self.air = Air::Ground;
                    return Some(LocalActionEvent::Land);
                }
                None
            }
            Air::Fall(since) => {
                let age = now.saturating_duration_since(since);
                if (age >= FALL_MIN && vz.abs() < FALL_LANDED_MPS) || age >= FALL_MAX {
                    self.air = Air::Ground;
                    return Some(LocalActionEvent::Land);
                }
                None
            }
            Air::Vault(since) | Air::Climb(since) => {
                if now.saturating_duration_since(since) >= CLIMB_FOR {
                    self.air = Air::Ground;
                }
                None
            }
        }
    }

    /// The `player_flags` for now.
    pub fn flags(&self) -> u32 {
        match self.air {
            Air::Ground => 0,
            Air::Jump(_) => player_flags::JUMPING,
            Air::Fall(_) => player_flags::FALLING,
            Air::Vault(_) => player_flags::VAULTING,
            Air::Climb(_) => player_flags::CLIMBING,
        }
    }
}

struct Watch {
    tracker: LocalActionTracker,
    last_raw: Option<MotionReading>,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

fn tracing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("AMERICASM_ACTION_TRACE").is_ok_and(|v| v.trim() == "1"))
}

fn with<R>(f: impl FnOnce(&mut Watch) -> R) -> R {
    let mut g = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| Watch {
        tracker: LocalActionTracker::default(),
        last_raw: None,
    }))
}

/// The game or a script put the local player somewhere (a respawn, a revive, a teleport): the
/// drop onto the ground that follows is no jump or fall.
pub fn settle(now: Instant) {
    with(|w| w.tracker.settle(now));
}

/// Reads the motion component of the ped with `ped_handle`; `None` when there is none or it
/// cannot be read.
///
/// # Safety
/// Main script tick thread; `motion_rva` is the resolved `ped_comp_motion_data`.
pub unsafe fn read_motion(
    base: usize,
    motion_rva: usize,
    ped_handle: u32,
) -> Option<MotionReading> {
    let motion =
        unsafe { crate::locomotion::engine_get_ped_comp(base, motion_rva, ped_handle) }? as usize;
    let u32_at = |off: usize| -> Option<u32> {
        let at = motion + off;
        crate::discovery::is_readable_range(at, 4)
            // SAFETY: 4 readable bytes at `at`.
            .then(|| unsafe { (at as *const u32).read_unaligned() })
    };
    let f32_at = |off: usize| u32_at(off).map(f32::from_bits);
    Some(MotionReading {
        jump_state: u32_at(MOTION_JUMP_STATE_OFF)?,
        in_air: u32_at(MOTION_IN_AIR_OFF)?,
        request: u32_at(MOTION_REQUEST_FLAGS_OFF)?,
        target: [
            f32_at(MOTION_REQUEST_TARGET_OFF)?,
            f32_at(MOTION_REQUEST_TARGET_OFF + 4)?,
            f32_at(MOTION_REQUEST_TARGET_OFF + 8)?,
        ],
    })
}

/// Every tick, with the local ped's motion reading: the `player_flags` movement bits to send.
pub fn observe(
    reading: Option<MotionReading>,
    pos: [f32; 3],
    vz: f32,
    on_foot: bool,
    now: Instant,
) -> u32 {
    with(|w| {
        if tracing() && reading != w.last_raw {
            if let Some(r) = reading {
                crate::diag_log::log(
                    "local_action_trace",
                    &format!(
                        "jump_state={} in_air={} request=0x{:x} aim={:?} z={:.2} vz={:.2} on_foot={on_foot}",
                        r.jump_state,
                        r.in_air,
                        r.request,
                        aim_height(r.target, pos),
                        pos[2],
                        vz
                    ),
                );
            } else {
                crate::diag_log::log("local_action_trace", "no motion component");
            }
            w.last_raw = reading;
        }
        if let Some(ev) = w.tracker.step(reading, pos, vz, on_foot, now) {
            crate::diag_log::log(
                "local_action",
                &format!(
                    "{} at [{:.1},{:.1},{:.2}] vz={vz:.2} request=0x{:x} aim={:?}",
                    ev.name(),
                    pos[0],
                    pos[1],
                    pos[2],
                    reading.map_or(0, |r| r.request),
                    reading.and_then(|r| aim_height(r.target, pos)),
                ),
            );
        }
        w.tracker.flags()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 160 ms a tick (6 fps, as in game).
    const DT: Duration = Duration::from_millis(160);

    struct Run {
        t: LocalActionTracker,
        now: Instant,
    }

    impl Run {
        /// A tracker past its first second.
        fn ready(z: f32) -> Self {
            let mut r = Self {
                t: LocalActionTracker::default(),
                now: Instant::now(),
            };
            for _ in 0..10 {
                r.tick(z, 0.0, MotionReading::default());
            }
            r
        }

        fn tick(&mut self, z: f32, vz: f32, m: MotionReading) -> Option<LocalActionEvent> {
            self.now += DT;
            self.t.step(Some(m), [0.0, 0.0, z], vz, true, self.now)
        }
    }

    fn m(jump_state: u32, in_air: u32) -> MotionReading {
        MotionReading {
            jump_state,
            in_air,
            ..Default::default()
        }
    }

    #[test]
    fn a_jump_is_the_games_jump_state() {
        let mut r = Run::ready(4.9);
        // The trace: the state on a tick after the press, a wind-up, lift-off, landing.
        let mut got = Vec::new();
        let mut frames = vec![m(0, 0)];
        frames.extend([m(2, 0); 6]);
        frames.extend([m(2, 1); 9]);
        frames.extend([m(0, 0); 3]);
        for (i, f) in frames.into_iter().enumerate() {
            if let Some(e) = r.tick(4.9, 0.0, f) {
                got.push((i, e));
            }
            if (1..16).contains(&i) {
                assert_eq!(r.t.flags(), player_flags::JUMPING, "tick {i}");
            }
        }
        assert_eq!(
            got,
            [(1, LocalActionEvent::Jump), (16, LocalActionEvent::Land)]
        );
        assert_eq!(r.t.flags(), 0);
    }

    #[test]
    fn the_jump_bit_counts_whatever_else_is_set() {
        // In game on b99f876b: 8 while standing after a respawn, 10 through the jump.
        let mut r = Run::ready(66.7);
        assert_eq!(r.tick(66.7, 0.0, m(8, 0)), None);
        assert_eq!(r.tick(66.7, 0.0, m(10, 0)), Some(LocalActionEvent::Jump));
        assert_eq!(r.tick(67.1, 0.2, m(10, 1)), None);
        assert_eq!(r.t.flags(), player_flags::JUMPING);
        assert_eq!(r.tick(66.8, -0.5, m(8, 0)), Some(LocalActionEvent::Land));
        assert_eq!(r.t.flags(), 0);
    }

    #[test]
    fn two_readings_in_one_tick_change_nothing() {
        let mut r = Run::ready(4.9);
        assert_eq!(r.tick(4.9, 0.0, m(2, 0)), Some(LocalActionEvent::Jump));
        let again = r.t.step(Some(m(2, 0)), [0.0, 0.0, 4.9], 0.0, true, r.now);
        assert_eq!(again, None);
        assert_eq!(r.t.flags(), player_flags::JUMPING);
    }

    #[test]
    fn walking_off_a_roof_is_a_fall_and_jumping_off_is_a_jump() {
        let mut r = Run::ready(20.0);
        assert_eq!(r.tick(19.0, -6.0, m(0, 1)), Some(LocalActionEvent::Fall));
        assert_eq!(r.t.flags(), player_flags::FALLING);
        for z in [16.0, 13.0, 10.0, 7.0] {
            assert_eq!(r.tick(z, -12.0, m(0, 1)), None);
        }
        assert_eq!(r.tick(5.0, 0.1, m(0, 0)), Some(LocalActionEvent::Land));
        assert_eq!(r.t.flags(), 0);
        // With the jump state: one jump, no fall in it.
        let mut r = Run::ready(20.0);
        assert_eq!(r.tick(20.0, 0.0, m(2, 0)), Some(LocalActionEvent::Jump));
        assert_eq!(r.tick(19.0, -8.0, m(2, 1)), None);
        assert_eq!(r.tick(17.0, -9.0, m(2, 1)), None);
        assert_eq!(r.tick(15.0, 0.0, m(0, 0)), Some(LocalActionEvent::Land));
    }

    #[test]
    fn respawn_without_intermediate_readings_settles_only_once() {
        let mut r = Run::ready(4.9);
        r.t.settle(r.now);
        r.now += SETTLE;
        assert_eq!(r.tick(60.0, 0.0, m(2, 0)), Some(LocalActionEvent::Jump));
    }

    #[test]
    fn vehicle_travel_does_not_suppress_jump_on_exit() {
        let mut r = Run::ready(4.9);
        r.t.step(Some(m(0, 0)), [0.0, 0.0, 20.0], 0.0, false, r.now);
        assert_eq!(r.tick(30.0, 0.0, m(2, 0)), Some(LocalActionEvent::Jump));
    }

    #[test]
    fn a_teleport_or_respawn_settles_first() {
        let mut r = Run::ready(4.9);
        // Put 50 m away, then dropped: no fall, even the jump state is not read.
        assert_eq!(r.tick(60.0, -8.0, m(0, 1)), None);
        assert_eq!(r.tick(59.0, -8.0, m(2, 1)), None);
        assert_eq!(r.t.flags(), 0);
        let mut r = Run::ready(4.9);
        r.t.settle(r.now);
        assert_eq!(r.tick(6.4, -6.0, m(0, 1)), None);
        for _ in 0..6 {
            r.tick(4.9, 0.0, m(0, 0));
        }
        assert_eq!(r.tick(4.9, 0.0, m(2, 0)), Some(LocalActionEvent::Jump));
    }

    #[test]
    fn a_request_is_a_vault_or_a_climb_once() {
        let mut r = Run::ready(10.0);
        let req = |flags, z| MotionReading {
            request: flags,
            target: [0.5, 0.0, z],
            ..Default::default()
        };
        assert_eq!(
            r.tick(10.0, 0.0, req(0x140, 10.9)),
            Some(LocalActionEvent::Vault)
        );
        assert_eq!(r.tick(10.0, 0.0, req(0x140, 10.9)), None);
        assert_eq!(r.t.flags(), player_flags::VAULTING);
        for _ in 0..8 {
            r.tick(10.0, 0.0, m(0, 0));
        }
        assert_eq!(r.t.flags(), 0);
        assert_eq!(
            r.tick(10.0, 0.0, req(0x160, 12.1)),
            Some(LocalActionEvent::Climb)
        );
        assert_eq!(r.t.flags(), player_flags::CLIMBING);
    }

    #[test]
    fn nothing_in_a_car_or_while_dead() {
        let mut r = Run::ready(4.9);
        assert_eq!(r.tick(4.9, 0.0, m(2, 0)), Some(LocalActionEvent::Jump));
        r.now += DT;
        let got = r.t.step(Some(m(2, 1)), [0.0, 0.0, 4.9], 0.0, false, r.now);
        assert_eq!(got, Some(LocalActionEvent::Land));
        assert_eq!(r.t.flags(), 0);
        r.now += DT;
        assert_eq!(
            r.t.step(Some(m(2, 1)), [0.0, 0.0, 4.9], -9.0, false, r.now),
            None
        );
        assert_eq!(r.t.flags(), 0);
    }

    #[test]
    fn aim_is_relative_and_checked() {
        assert_eq!(aim_height([1.0, 2.0, 11.5], [1.0, 2.5, 10.0]), Some(1.5));
        for t in [[0.0; 3], [f32::NAN, 0.0, 0.0], [500.0, 0.0, 0.0]] {
            assert_eq!(aim_height(t, [1.0; 3]), None);
        }
    }
}

//! Other players' jumps, played on their peds.
//!
//! Remote peds are walked by move tasks, so a jump on the sender's screen showed here only as a
//! small rise and drop of the network height, with no jump. This module decides when a remote
//! player starts a jump (plain logic, tested in `tests/remote_actions_tests.rs`) and plays it.
//!
//! A jump starts on the rising edge of the sender's `player_flags::JUMPING`. Senders that never
//! set any `player_flags::ACTIONS` bit (older clients) start one when the network vertical speed
//! first goes over [`JUMP_START_VZ_MPS`].
//!
//! It is played the way the game plays the local player's jump: the game's jump request is
//! written into the ped's motion component (`ped_comp_motion_data`), and the ped's own
//! behaviour code then makes and runs a real jump task for it (wind-up, lift-off, in-air pose,
//! landing on this client's ground). Traced on build b99f876b, from the local player's jumps:
//!
//! - `+0x1bd0` (u32) is the kind of request waiting: `0xffffffff` for none, 2 for a jump. The
//!   game sets it back to none once it has taken the request.
//! - `+0x1be0` holds the request (0xc4 bytes): flags, an entity handle (`0x1ffff`: none), the
//!   point the jump starts from and the point 1.09 m ahead it aims at (both on the ground), that
//!   distance, and a few fixed values. See [`jump_request`].
//!
//! Tried first and dropped: an upward speed on the ped (the move task pins it to the ground, so
//! nothing showed) and writing the jump state (`+0x1708`, `+0x1b8c`; that crashes the game).
//! In game a request turned into a jump task in about 0.4 s and the ped left the ground about
//! 1 s after it, like a local jump press.

use std::time::{Duration, Instant};

use americasm_proto::player_flags;

/// Upward network speed (m/s) that starts a jump when the sender sends no jumping flag. Stairs
/// and slopes stay well below it. Same value as the height rules' jump speed in `world_sync`.
pub const JUMP_START_VZ_MPS: f32 = 2.5;

/// Shortest time between two jumps of one player. A jump lasts longer than this, so one jump
/// is never played twice, while quick hops in a row still each play.
pub const JUMP_MIN_GAP: Duration = Duration::from_millis(450);

/// In the motion component: the kind of request waiting (u32).
pub const MOTION_REQUEST_KIND_OFF: usize = 0x1bd0;
/// [`MOTION_REQUEST_KIND_OFF`] with no request waiting.
pub const REQUEST_NONE: u32 = 0xffff_ffff;
/// [`MOTION_REQUEST_KIND_OFF`] for a jump.
pub const REQUEST_JUMP: u32 = 2;
/// In the motion component: the request itself ([`REQUEST_LEN`] bytes).
pub const MOTION_REQUEST_OFF: usize = 0x1be0;
/// Size of the request in bytes.
pub const REQUEST_LEN: usize = 0xc4;

/// How far ahead of the ped a jump aims (m), as the game sets it for a standing jump.
pub const JUMP_AHEAD_M: f32 = 1.094;
/// The ped's position is this far (m) above its feet; the request's points are on the ground.
pub const PED_ORIGIN_ABOVE_FEET_M: f32 = 0.95;

/// Something a remote ped should start playing this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteAction {
    Jump,
}

impl RemoteAction {
    /// Short name for logs.
    pub fn name(self) -> &'static str {
        match self {
            Self::Jump => "jump",
        }
    }
}

/// What the network says about a remote player this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RemoteMotion {
    /// The sender's `PlayerState::flags`.
    pub flags: u32,
    /// Network velocity (m/s).
    pub vel: [f32; 3],
    /// In a car, dead or downed: no actions.
    pub busy: bool,
}

/// The game's jump request for a ped at `pos` (its origin, as the engine gives it) facing
/// `heading` (radians, 0 = +y, counter-clockwise), as the bytes written at
/// [`MOTION_REQUEST_OFF`].
pub fn jump_request(pos: [f32; 3], heading: f32) -> [u8; REQUEST_LEN] {
    let mut out = [0u8; REQUEST_LEN];
    let mut put = |off: usize, v: u32| out[off..off + 4].copy_from_slice(&v.to_le_bytes());
    // Flags as the game sets them for a jump from standing or walking.
    put(0x00, 0x1_0000);
    // No entity to jump onto.
    put(0x04, 0x1_ffff);
    let (sin, cos) = heading.sin_cos();
    let ground = pos[2] - PED_ORIGIN_ABOVE_FEET_M;
    let from = [pos[0], pos[1], ground];
    let to = [
        pos[0] - sin * JUMP_AHEAD_M,
        pos[1] + cos * JUMP_AHEAD_M,
        ground,
    ];
    for i in 0..3 {
        put(0x50 + i * 4, from[i].to_bits());
        put(0x60 + i * 4, to[i].to_bits());
    }
    put(0x6c, JUMP_AHEAD_M.to_bits());
    put(0xa0, 0x200);
    // A time window the game fills with (0, 1e8).
    put(0xb0, 0.0f32.to_bits());
    put(0xb4, 1.0e8f32.to_bits());
    put(0xc0, (-1.0f32).to_bits());
    out
}

/// Plays a jump on a remote ped: writes the game's jump request into its motion component
/// (`motion`, from `ped_comp_motion_data`). Writes nothing and returns false when the ped already
/// has a request waiting, or the numbers are not finite.
///
/// # Safety
/// `motion` must be the live motion component of a ped, on the game's main thread.
pub unsafe fn play_jump(motion: usize, pos: [f32; 3], heading: f32) -> bool {
    if !pos.iter().all(|v| v.is_finite()) || !heading.is_finite() {
        return false;
    }
    if !crate::discovery::is_readable_range(motion + MOTION_REQUEST_KIND_OFF, 4)
        || !crate::discovery::is_readable_range(motion + MOTION_REQUEST_OFF, REQUEST_LEN)
    {
        return false;
    }
    let kind = (motion + MOTION_REQUEST_KIND_OFF) as *mut u32;
    if unsafe { kind.read_unaligned() } != REQUEST_NONE {
        return false;
    }
    let request = jump_request(pos, heading);
    unsafe {
        std::ptr::copy_nonoverlapping(
            request.as_ptr(),
            (motion + MOTION_REQUEST_OFF) as *mut u8,
            REQUEST_LEN,
        );
        kind.write_unaligned(REQUEST_JUMP);
    }
    true
}

/// Per remote player: turns network state into actions to start.
#[derive(Clone, Copy, Debug, Default)]
pub struct RemoteActions {
    /// Whether the jump signal was on last frame.
    was_on: bool,
    /// The sender sends movement flags: the speed rule is off for good.
    sender_flags: bool,
    /// When the last jump started.
    last_jump: Option<Instant>,
    /// Jumps started so far.
    jumps: u32,
}

impl RemoteActions {
    /// Jumps started for this player so far.
    pub fn jumps(&self) -> u32 {
        self.jumps
    }

    /// Call once per frame. Returns the action to start now, if any.
    pub fn step(&mut self, m: RemoteMotion, now: Instant) -> Option<RemoteAction> {
        let vz = finite_or_zero(m.vel[2]);
        self.sender_flags |= m.flags & player_flags::ACTIONS != 0;
        let on = if self.sender_flags {
            m.flags & player_flags::JUMPING != 0
        } else {
            vz > JUMP_START_VZ_MPS
        };
        let rising = on && !self.was_on;
        self.was_on = on;
        if !rising || m.busy {
            return None;
        }
        if self
            .last_jump
            .is_some_and(|t| now.saturating_duration_since(t) < JUMP_MIN_GAP)
        {
            return None;
        }
        self.last_jump = Some(now);
        self.jumps = self.jumps.saturating_add(1);
        Some(RemoteAction::Jump)
    }
}

fn finite_or_zero(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// Logs the first starts, then every 50th.
pub fn log_start(player: u16, action: RemoteAction, count: u32, at: [f32; 3], played: bool) {
    if count <= 20 || count.is_multiple_of(50) {
        crate::diag_log::log(
            "remote_action",
            &format!(
                "pid={player} {} n={count} played={played} at=[{:.1},{:.1},{:.2}]",
                action.name(),
                at[0],
                at[1],
                at[2]
            ),
        );
    }
}

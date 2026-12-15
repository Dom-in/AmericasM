//! Pure-Rust remote ped height/jump tracking, ground-Z preservation, emote lifecycle,
//! forward-walk progress metric, and guard-slot metadata.
//!
//! Strictly a LEAF module (zero `unsafe`, zero FFI, zero sibling `world_sync` dependencies).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use americasm_proto::{
    AnimSync, DEFAULT_SNAPSHOT_INTERVAL_MS, PlayerId, PlayerState, RemotePlayer, player_flags,
};

/// Maximum Z difference (m) within which on-foot remote peds preserve the local engine's ground Z.
pub const GROUND_Z_PRESERVE_THRESHOLD_M: f32 = 2.5;

/// A remote walker whose network height stays this far (m) from where the engine holds it is moved
/// to the network height: a car roof or a ledge its copy did not climb (v10.17).
pub const PED_HEIGHT_OFF_M: f32 = 0.45;
/// How long the height must stay off before the ped is moved.
const PED_HEIGHT_OFF_FOR: Duration = Duration::from_millis(400);
/// A second move up this soon after the last one means this client has no surface there (the
/// engine dropped the ped again) ...
const PED_HEIGHT_NO_SURFACE_WINDOW: Duration = Duration::from_secs(2);
/// ... and the ped stays on this client's ground that long. Holding it in the air instead was
/// tried (live 2026-12-10): the engine plays its fall and lands it in a ragdoll.
const PED_HEIGHT_NO_SURFACE_HOLD: Duration = Duration::from_secs(10);
/// A move down (the copy stands on something the sender does not) at most this often: the engine
/// pushes a ped out of whatever it is placed in.
const PED_HEIGHT_DOWN_EVERY: Duration = Duration::from_secs(2);
/// Upward speed (m/s) that marks a jump. Walking up stairs stays well below it. A jump's height
/// is not copied (written heights made the engine play a fall and a ragdoll landing, live
/// 2026-12-10). Draw a short arc from local ground instead.
pub const PED_JUMP_UP_SPEED_MPS: f32 = 2.5;
/// A jump counts as landed once its vertical speed is this small (m/s) again ...
const PED_JUMP_LANDED_VZ_MPS: f32 = 0.5;
/// ... after it fell faster than this (m/s), or once it is this old (a jump onto a ledge barely
/// falls).
const PED_JUMP_FELL_VZ_MPS: f32 = -1.0;
const PED_JUMP_LEDGE_AFTER: Duration = Duration::from_millis(800);
/// The first frames of a jump can still read a small speed: never landed sooner.
const PED_JUMP_MIN: Duration = Duration::from_millis(250);
/// The longest a jump lasts.
const PED_JUMP_MAX: Duration = Duration::from_millis(1500);
/// Flagged senders own the whole action, including the stationary wind-up.
pub const PED_SENDER_JUMP_FLAGS: u32 = player_flags::JUMPING | player_flags::VAULTING;
const PED_SENDER_JUMP_MAX: Duration = Duration::from_secs(10);
/// A placed height is written only when the engine has the ped further off than this (m).
pub(crate) const PED_HEIGHT_WRITE_EPS_M: f32 = 0.03;

/// Component slots the engine uses without checking in the calls we make on remote peds (atlas
/// 16.2, vimp item 4): task giving (0x03, 0x40), clearing tasks (0x12), clothing (0x07), health
/// (0x18) and the task part behind knock-outs and ragdolls (0x46).
pub const PED_GUARD_SLOTS: [(usize, &str); 6] = [
    (0x03, "task"),
    (0x07, "clothing"),
    (0x12, "clear_tasks"),
    (0x18, "health"),
    (0x40, "config"),
    (0x46, "task_part"),
];
/// How often (ticks) each remote ped's guard components are checked.
pub(crate) const PED_GUARD_EVERY: u64 = 15;

/// A body missing guard components is rebuilt once its player is this close to us (m) ...
pub(crate) const STRANDED_PED_NEAR_M: f32 = 100.0;
/// ... while the body stands this far from the player's network position (m) ...
pub(crate) const STRANDED_PED_OFF_M: f32 = 40.0;
/// ... and the body is at least this old, so a body that keeps losing them is not rebuilt every tick.
pub(crate) const STRANDED_PED_MIN_AGE: Duration = Duration::from_secs(5);

/// Whether a remote body that lacks guard components should be removed and spawned again.
///
/// The engine strips those components from far, simplified peds, and no engine call is made on a
/// ped that lacks them, so nothing moves it. When its player comes back near us, the body is still
/// where it was simplified, far away, so the components never come back: we see the player's
/// nametag with no body (issue #113), and a car the player drives shows with nobody in it (#112).
/// Removing it lets the normal spawn path build a new body at the player's position.
pub(crate) fn is_stranded_simplified_ped(
    missing_comps: u8,
    age: Duration,
    engine_pos: Option<[f32; 3]>,
    net_pos: [f32; 3],
    local_pos: [f32; 3],
) -> bool {
    let dist = |a: [f32; 3], b: [f32; 3]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    let Some(engine_pos) = engine_pos else {
        return false;
    };
    missing_comps != 0
        && age >= STRANDED_PED_MIN_AGE
        && dist(net_pos, local_pos) <= STRANDED_PED_NEAR_M
        && dist(engine_pos, net_pos) >= STRANDED_PED_OFF_M
}

/// Bounded queue depth for pending `AnimSync` play/stop commands.
pub(crate) const MAX_PENDING_ANIMS: usize = 256;

/// Preserves host engine's grounded Z within `2.5 m` so remote on-foot avatars stay planted on
/// sidewalks, curbs, and slopes without floating or sinking. Returns `(resolved_z, snapped)`.
#[inline]
pub fn resolve_on_foot_ground_z(live_z: f32, net_z: f32) -> (f32, bool) {
    if !live_z.is_finite() || !net_z.is_finite() {
        return (if net_z.is_finite() { net_z } else { 0.0 }, true);
    }
    if (live_z - net_z).abs() <= GROUND_Z_PRESERVE_THRESHOLD_M {
        (live_z, false)
    } else {
        (net_z, true)
    }
}

/// How a remote walker's height is drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PedHeightAction {
    /// Keep the height the engine gives it, so its feet stay on this client's ground.
    Ground,
    /// Move it to the network height once (the height stayed off).
    Place,
    /// More than [`GROUND_Z_PRESERVE_THRESHOLD_M`] off: snap there (a teleport, a fall).
    Snap,
}

/// Height rules for one remote walker (v10.17). The engine keeps a ped on the ground it stands
/// on here, and our ground rule kept that height up to 2.5 m away from the network one, so a
/// player standing on a car roof was drawn on the ground beside it.
#[derive(Clone, Copy, Debug, Default)]
pub struct PedHeightFollow {
    off_since: Option<Instant>,
    last_up_place: Option<Instant>,
    last_down_place: Option<Instant>,
    /// No surface on this client where the sender stands: no move up until then.
    up_blocked_until: Option<Instant>,
    pub(crate) jump: Option<RemoteJump>,
    sender_flags: bool,
    sender_jump_since: Option<Instant>,
    sender_jumping: bool,
    last_height: Option<(f32, Instant)>,
    rise_origin: Option<PedRise>,
    early_ascent: Option<(f32, Instant, Instant)>,
}

#[derive(Clone, Copy, Debug)]
struct PedRise {
    origin_z: f32,
    started: Instant,
    first_rise: Instant,
    launch_speed: f32,
    last_speed: f32,
    packet_only: bool,
}

/// Look at completed segments only. An interpolated draw frame may
/// straddle the fastest part of takeoff even with every packet present.
pub(crate) fn recent_takeoff(
    peer: &RemotePlayer,
    render_ms: u64,
    interval_ms: u64,
) -> Option<f32> {
    let mut before = None;
    let mut previous = None;
    let mut latest = None;
    for (_, stamp, state) in peer.snapshots_iter() {
        if stamp > render_ms {
            break;
        }
        before = previous;
        previous = latest;
        latest = Some((stamp, state));
    }
    let (a_ms, a) = previous?;
    let (b_ms, b) = latest?;
    let span = b_ms.checked_sub(a_ms)?;
    let on_foot = |st: &PlayerState| {
        st.player_id == peer.player_id
            && st.ped_model == b.ped_model
            && !st.veh_net_id.is_valid()
            && st.flags & (player_flags::IN_VEHICLE | player_flags::DEAD) == 0
            && st.vel[2].abs() < PED_JUMP_LANDED_VZ_MPS
    };
    if span != interval_ms
        || !(4..=150).contains(&span)
        || render_ms - b_ms >= span
        || !on_foot(a)
        || !on_foot(b)
    {
        return None;
    }
    let speed = (b.pos[2] - a.pos[2]) * 1000. / span as f32;
    if (3.0..=6.5).contains(&speed) {
        return Some(speed);
    }

    // Each compact endpoint rounds by up to half a position increment.
    // Accept a borderline rise only after another full, slower climb.
    // A flat or steady ramp cannot supply this confirmation.
    const HEIGHT_INCREMENT_M: f32 = 1.0 / 2048.0;
    let (prev_ms, prev) = before?;
    if a_ms.checked_sub(prev_ms)? != span || !on_foot(prev) {
        return None;
    }
    let rise = a.pos[2] - prev.pos[2];
    let initial_speed = rise * 1000. / span as f32;
    (rise + HEIGHT_INCREMENT_M >= 3.0 * span as f32 / 1000.
        && initial_speed < 3.0
        && speed >= PED_JUMP_UP_SPEED_MPS
        && initial_speed - speed > 0.1)
        .then_some(initial_speed)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RemoteJump {
    pub(crate) started: Instant,
    fell: bool,
    ground_z: f32,
    pub(crate) speed: f32,
}

impl PedHeightFollow {
    // Movement tasks keep the remote ped grounded even after a velocity impulse.
    // Draw one short arc relative to its local ground, never chase airborne
    // packet heights. Return control on a new surface or a stale frame.
    pub(crate) fn visual_jump_z(&self, engine_z: f32, now: Instant) -> Option<f32> {
        let jump = self.jump?;
        let t = now.saturating_duration_since(jump.started).as_secs_f32();
        if t > 0.7 || !(-0.3..=0.8).contains(&(engine_z - jump.ground_z)) {
            return None;
        }
        let rise = jump.speed.clamp(3.0, 4.0) * t * (1.0 - t / 0.6).max(0.0);
        Some(jump.ground_z + rise)
    }

    pub fn is_jumping(&self) -> bool {
        self.sender_jumping || self.jump.is_some()
    }

    pub fn has_sender_flags(&self) -> bool {
        self.sender_flags
    }

    /// Use the same capability signal as RemoteActions. Once observed, never
    /// turn an elevator, a stair or a lost transition into a second jump.
    pub fn set_sender_flags(&mut self, flags: u32, now: Instant) {
        self.sender_flags |= flags & player_flags::ACTIONS != 0;
        if !self.sender_flags {
            return;
        }
        self.jump = None;
        if flags & PED_SENDER_JUMP_FLAGS == 0 {
            self.sender_jump_since = None;
            self.sender_jumping = false;
        } else {
            let since = *self.sender_jump_since.get_or_insert(now);
            self.sender_jumping = now.saturating_duration_since(since) < PED_SENDER_JUMP_MAX;
        }
    }

    /// Whether moves up are held off because this client has no surface there.
    pub fn up_blocked(&self, now: Instant) -> bool {
        self.up_blocked_until.is_some_and(|t| now < t)
    }

    /// The height to draw the ped at this frame and how. `engine_z` is where the engine has it,
    /// `net_z` / `net_vz` the network height and vertical speed.
    pub fn step(
        &mut self,
        engine_z: f32,
        net_z: f32,
        net_vz: f32,
        now: Instant,
    ) -> (f32, PedHeightAction) {
        self.step_at_interval(engine_z, net_z, net_vz, now, DEFAULT_SNAPSHOT_INTERVAL_MS)
    }

    pub(crate) fn step_at_interval(
        &mut self,
        engine_z: f32,
        net_z: f32,
        net_vz: f32,
        now: Instant,
        interval_ms: u64,
    ) -> (f32, PedHeightAction) {
        self.step_with_takeoff(engine_z, net_z, net_vz, now, interval_ms, || None)
    }

    pub(crate) fn step_with_takeoff(
        &mut self,
        engine_z: f32,
        net_z: f32,
        net_vz: f32,
        now: Instant,
        interval_ms: u64,
        takeoff: impl FnOnce() -> Option<f32>,
    ) -> (f32, PedHeightAction) {
        let (ground_z, snapped) = resolve_on_foot_ground_z(engine_z, net_z);
        if snapped {
            *self = Self {
                sender_flags: self.sender_flags,
                ..Self::default()
            };
            return (ground_z, PedHeightAction::Snap);
        }
        if self.sender_flags {
            if self.sender_jumping {
                self.off_since = None;
                return (engine_z, PedHeightAction::Ground);
            }
            return self.follow_surface(engine_z, net_z, now);
        }
        // Some physics reads do not report the upward velocity. Require a
        // sustained rise over multiple samples, never a single step up a curb.
        let previous = self.last_height.replace((net_z, now));
        let early = self.early_ascent.take();
        let rising = previous.and_then(|(z, time)| {
            let dt = now.saturating_duration_since(time).as_secs_f32();
            if !(0.004..=0.15).contains(&dt) {
                return None;
            }
            let speed = (net_z - z) / dt;
            // A missing takeoff packet can compress two ticks of ascent into
            // one. Keep that steep segment as evidence, never as a launch.
            let min = if self.rise_origin.is_some() { 1.7 } else { 3.0 };
            // The first interpolated segment can be shallower than takeoff, and
            // a borderline rounded takeoff can dip below 2.5 m/s on the frame
            // where the second confirming packet arrives. Keep the lead-in across
            // continuous >= 1.7 m/s ascent once started at >= 2.5 m/s.
            let takeoff_min = if early.is_some() {
                1.7
            } else {
                PED_JUMP_UP_SPEED_MPS
            };
            if self.rise_origin.is_none() && (takeoff_min..min).contains(&speed) {
                self.early_ascent = early
                    .or_else(|| (speed >= PED_JUMP_UP_SPEED_MPS).then_some((z, time, now)));
                if net_vz.abs() < PED_JUMP_LANDED_VZ_MPS
                    && let Some(measured) = takeoff()
                {
                    return Some((z, time, measured, true));
                }
            }
            if !(min..=10.0).contains(&speed) {
                return None;
            }
            self.early_ascent = early;
            Some((z, time, speed, false))
        });
        let inferred = match rising {
            Some((z, time, speed, packet_only)) => {
                let rise = self.rise_origin.get_or_insert(PedRise {
                    origin_z: z,
                    started: time,
                    first_rise: now,
                    launch_speed: speed.min(4.0),
                    last_speed: speed,
                    packet_only,
                });
                if speed >= 3.0 && !packet_only {
                    rise.packet_only = false;
                }
                // A single interpolated step can span several render frames.
                // Require a full tick between the first and last rising segments,
                // and a sustained jump pace rather than a curb followed by a ramp.
                // Keep the 40 ms evidence window on faster servers and before
                // receiving a clock. A slower server can stretch a single step.
                let tick = Duration::from_millis(interval_ms.max(DEFAULT_SNAPSHOT_INTERVAL_MS));
                // Count the lead-in only once clear of local ground.
                // The steep segment and >= 22 cm continuous climb stay mandatory.
                let (origin_z, started, first) = early
                    .filter(|&(_, _, first_at)| {
                        net_z - engine_z > PED_HEIGHT_OFF_M
                            && rise.first_rise.saturating_duration_since(first_at) <= tick * 5
                    })
                    .unwrap_or((rise.origin_z, rise.started, rise.first_rise));
                let height = net_z - origin_z;
                // Near the apex, require deceleration to distinguish a
                // slowing jump from a steady uphill pace.
                let slowing = now.saturating_duration_since(first) >= tick * 2
                    && rise.last_speed - speed > 0.1
                    // A late first read omits the fastest part of takeoff.
                    // An avatar already clear of local ground can still qualify.
                    && (net_z - engine_z > PED_HEIGHT_OFF_M
                        || height >= 3.0 * now.saturating_duration_since(started).as_secs_f32());
                rise.last_speed = speed;
                let sustained = time.saturating_duration_since(first) >= tick
                    && (speed > PED_JUMP_UP_SPEED_MPS || slowing);
                // A long first frame can already cover the entire takeoff. The
                // next rise must carry the ped beyond the ground tolerance.
                let long_frame = rise.first_rise.duration_since(rise.started) >= tick * 2
                    && height > PED_HEIGHT_OFF_M;
                (z > origin_z
                    && speed <= 6.5
                    && height >= 0.22
                    && (sustained || long_frame)
                    && (!rise.packet_only || net_z - engine_z > PED_HEIGHT_OFF_M))
                    .then_some(rise.launch_speed)
            }
            None => {
                self.rise_origin = None;
                None
            }
        };
        let vz = if net_vz.is_finite() { net_vz } else { 0.0 };
        let launch = if vz > PED_JUMP_UP_SPEED_MPS && vz <= 6.5 {
            Some(vz)
        } else if vz.abs() < PED_JUMP_LANDED_VZ_MPS {
            inferred
        } else {
            None
        };
        if let Some(speed) = launch
            && self.jump.is_none()
            && (-0.2..=0.85).contains(&(net_z - engine_z))
        {
            self.jump = Some(RemoteJump {
                started: now,
                fell: false,
                ground_z: engine_z,
                speed,
            });
        }
        if let Some(jump) = self.jump.as_mut() {
            if vz < PED_JUMP_FELL_VZ_MPS {
                jump.fell = true;
            }
            let age = now.saturating_duration_since(jump.started);
            let landed = age >= PED_JUMP_MIN
                && vz.abs() < PED_JUMP_LANDED_VZ_MPS
                && (jump.fell || age >= PED_JUMP_LEDGE_AFTER);
            if landed || age >= PED_JUMP_MAX {
                self.jump = None;
            }
            self.off_since = None;
            return (engine_z, PedHeightAction::Ground);
        }

        self.follow_surface(engine_z, net_z, now)
    }

    fn follow_surface(
        &mut self,
        engine_z: f32,
        net_z: f32,
        now: Instant,
    ) -> (f32, PedHeightAction) {
        let off = net_z - engine_z;
        if off.abs() <= PED_HEIGHT_OFF_M {
            self.off_since = None;
            return (engine_z, PedHeightAction::Ground);
        }
        let since = *self.off_since.get_or_insert(now);
        if now.saturating_duration_since(since) < PED_HEIGHT_OFF_FOR {
            return (engine_z, PedHeightAction::Ground);
        }
        if off > 0.0 {
            self.off_since = None;
            if self.up_blocked(now) {
                return (engine_z, PedHeightAction::Ground);
            }
            let again = self
                .last_up_place
                .is_some_and(|t| now.saturating_duration_since(t) < PED_HEIGHT_NO_SURFACE_WINDOW);
            if again {
                self.up_blocked_until = Some(now + PED_HEIGHT_NO_SURFACE_HOLD);
                return (engine_z, PedHeightAction::Ground);
            }
            self.last_up_place = Some(now);
            return (net_z, PedHeightAction::Place);
        }
        let due = self
            .last_down_place
            .is_none_or(|t| now.saturating_duration_since(t) >= PED_HEIGHT_DOWN_EVERY);
        if due {
            self.off_since = None;
            self.last_down_place = Some(now);
            return (net_z, PedHeightAction::Place);
        }
        (engine_z, PedHeightAction::Ground)
    }
}

/// The names of the guard components in `missing`, for the log.
pub fn ped_guard_slot_names(missing: u8) -> String {
    PED_GUARD_SLOTS
        .iter()
        .enumerate()
        .filter(|(bit, _)| missing & (1 << bit) != 0)
        .map(|(_, (_, name))| *name)
        .collect::<Vec<_>>()
        .join(",")
}

/// Engine-walk share for one frame: how far the engine moved the ped along the direction its
/// network position moved since our last write, and how far that network position moved (m).
/// Only forward progress counts, so collision push-back out of a wall the network path runs
/// through no longer reads as walking.
pub(crate) fn engine_walk_step(
    last_written: [f32; 3],
    engine_pos: [f32; 3],
    last_net: [f32; 3],
    net_pos: [f32; 3],
) -> (f32, f32) {
    let net = [net_pos[0] - last_net[0], net_pos[1] - last_net[1]];
    let eng = [
        engine_pos[0] - last_written[0],
        engine_pos[1] - last_written[1],
    ];
    let net_step = net[0].hypot(net[1]);
    if !net_step.is_finite() || net_step < 1e-4 {
        return (0.0, 0.0);
    }
    let forward = ((eng[0] * net[0] + eng[1] * net[1]) / net_step).max(0.0);
    (if forward.is_finite() { forward } else { 0.0 }, net_step)
}

/// Maximum time a persistent (looping/hold) remote emote waits for its target avatar to finish
/// streaming in before expiring (S12).
pub(crate) const MAX_DEFERRED_EMOTE_AGE: Duration = Duration::from_secs(15);

/// True when an `AnimSync` persists until explicitly stopped (RAGE9 loop `0x20`, legacy loop
/// `0x01`, or play-once-and-hold without the one-shot auto-blend-out flag `0x8000`).
#[inline]
pub(crate) fn is_persistent_emote_flags(flags: u32) -> bool {
    (flags & 0x20) != 0 || (flags & 0x01) != 0 || (flags & 0x8000) == 0
}

/// Bounded per-player emote lifecycle tracker (`pending_anims`, `active_anims`,
/// `deferred_remote_anims`, and `interrupted_emotes`) extracted from `StandaloneWorldSync`.
#[derive(Debug, Default)]
pub(crate) struct RemoteEmoteTracker {
    pending_anims: Vec<AnimSync>,
    active_anims: HashMap<PlayerId, AnimSync>,
    deferred_remote_anims: HashMap<PlayerId, (AnimSync, Instant)>,
    interrupted_emotes: Vec<PlayerId>,
}

impl RemoteEmoteTracker {
    #[inline]
    pub(crate) fn active_flags(&self, player: PlayerId) -> Option<u32> {
        self.active_anims.get(&player).map(|a| a.flags)
    }

    #[inline]
    pub(crate) fn active_anim(&self, player: PlayerId) -> Option<&AnimSync> {
        self.active_anims.get(&player)
    }

    #[inline]
    pub(crate) fn contains_active(&self, player: PlayerId) -> bool {
        self.active_anims.contains_key(&player)
    }

    pub(crate) fn queue_anim_sync(&mut self, anim: AnimSync) {
        if self.pending_anims.len() >= MAX_PENDING_ANIMS {
            self.pending_anims.remove(0);
        }
        self.pending_anims.push(anim);
    }

    /// Retires queued plays for `player_id` and records a native stop if an emote was active.
    pub(crate) fn interrupt_emote(&mut self, player_id: PlayerId) {
        self.pending_anims.retain(|a| a.player_id != player_id);
        self.deferred_remote_anims.remove(&player_id);
        if self.active_anims.remove(&player_id).is_some() {
            self.interrupted_emotes.push(player_id);
        }
    }

    /// Drops all pending, active, deferred, and interrupted emote records for `player_id` (used on
    /// departure, remote respawn, and local ped recreation).
    pub(crate) fn clear_ped_emotes(&mut self, player_id: PlayerId) {
        self.pending_anims.retain(|a| a.player_id != player_id);
        self.active_anims.remove(&player_id);
        self.deferred_remote_anims.remove(&player_id);
        self.interrupted_emotes.retain(|&id| id != player_id);
    }

    pub(crate) fn drain_interrupted(&mut self) -> std::vec::Drain<'_, PlayerId> {
        self.interrupted_emotes.drain(..)
    }

    pub(crate) fn take_pending(&mut self) -> Vec<AnimSync> {
        std::mem::take(&mut self.pending_anims)
    }

    /// Records the play or stop transition in `active_anims`, returning `true` if `anim` is a stop.
    pub(crate) fn apply_anim_state(&mut self, anim: &AnimSync) -> bool {
        let is_stop = anim.dict_hash == 0 || anim.clip_hash == 0;
        self.deferred_remote_anims.remove(&anim.player_id);
        if is_stop {
            self.active_anims.remove(&anim.player_id);
        } else {
            self.active_anims.insert(anim.player_id, anim.clone());
        }
        is_stop
    }

    /// Defers a persistent remote emote while the target player's avatar is still streaming in (S12).
    pub(crate) fn defer_remote_anim(&mut self, anim: AnimSync, now: Instant) {
        if anim.dict_hash == 0 || anim.clip_hash == 0 || !is_persistent_emote_flags(anim.flags) {
            return;
        }
        self.deferred_remote_anims
            .insert(anim.player_id, (anim, now));
    }

    /// Drains deferred persistent emotes whose target avatar is now ready to play them.
    pub(crate) fn take_ready_deferred(&mut self, mut is_ready: impl FnMut(PlayerId) -> bool) -> Vec<AnimSync> {
        let ready_pids: Vec<PlayerId> = self
            .deferred_remote_anims
            .keys()
            .copied()
            .filter(|&pid| is_ready(pid))
            .collect();
        let mut out = Vec::with_capacity(ready_pids.len());
        for pid in ready_pids {
            if let Some((anim, _)) = self.deferred_remote_anims.remove(&pid) {
                out.push(anim);
            }
        }
        out
    }

    pub(crate) fn retain_live_with_deadline(
        &mut self,
        now: Instant,
        mut keep_active: impl FnMut(PlayerId) -> bool,
        mut keep_deferred_peer: impl FnMut(PlayerId) -> bool,
    ) {
        self.deferred_remote_anims.retain(|&pid, &mut (_, queued_at)| {
            keep_deferred_peer(pid)
                && now.saturating_duration_since(queued_at) < MAX_DEFERRED_EMOTE_AGE
        });
        let deferred = &self.deferred_remote_anims;
        self.active_anims
            .retain(|&pid, _| keep_active(pid) || deferred.contains_key(&pid));
    }

    pub(crate) fn clear(&mut self) {
        self.pending_anims.clear();
        self.active_anims.clear();
        self.deferred_remote_anims.clear();
        self.interrupted_emotes.clear();
    }

    #[cfg(test)]
    pub(crate) fn state_for_test(&mut self) -> (&[AnimSync], &mut HashMap<PlayerId, AnimSync>) {
        (&self.pending_anims, &mut self.active_anims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplified_body_left_far_away_is_rebuilt_when_its_player_comes_near() {
        let me = [0.0, 0.0, 30.0];
        let near = [5.0, 0.0, 30.0];
        let left_behind = [250.0, 0.0, 30.0];
        let old = Duration::from_secs(60);
        let check = is_stranded_simplified_ped;
        // The reported case: nametag next to us, body 245 m away where it was simplified.
        assert!(check(1 << 2, old, Some(left_behind), near, me));
        // A body with all its components is moved by the normal path.
        assert!(!check(0, old, Some(left_behind), near, me));
        // Player still far away: the simplified body is expected, leave it.
        assert!(!check(1, old, Some(left_behind), [240.0, 0.0, 30.0], me));
        // Body already where the player is: nothing to fix.
        assert!(!check(1, old, Some([8.0, 0.0, 30.0]), near, me));
        // Just spawned: give it time, so a body that keeps losing components is not rebuilt every tick.
        let young = Duration::from_secs(1);
        assert!(!check(1, young, Some(left_behind), near, me));
        // Unreadable engine position: do nothing.
        assert!(!check(1, old, None, near, me));
    }

    #[test]
    fn explicit_jump_does_not_add_a_second_arc_or_rearm_on_a_stale_flag() {
        let start = Instant::now();
        let mut h = PedHeightFollow::default();
        for ms in [0, 100, 350, 800, 10_000, 10_500] {
            let at = start + Duration::from_millis(ms);
            h.set_sender_flags(player_flags::JUMPING, at);
            h.step_with_takeoff(1.0, 1.2, 3.5, at, 40, || panic!("duplicate inference"));
            assert_eq!(h.is_jumping(), ms < 10_000);
            assert_eq!(h.visual_jump_z(1.0, at), None);
        }
        let landed = start + Duration::from_secs(11);
        h.set_sender_flags(0, landed);
        h.step(1.0, 1.1, 3.5, landed);
        assert!(!h.is_jumping());
        h.set_sender_flags(player_flags::VAULTING, landed + Duration::from_secs(1));
        assert!(h.is_jumping());
    }

    fn sample_anim(pid: u16, dict: u32, clip: u32) -> AnimSync {
        AnimSync {
            player_id: PlayerId(pid),
            dict_hash: dict,
            clip_hash: clip,
            phase: 0.0,
            speed: 1.0,
            flags: 0x20_0000,
        }
    }

    #[test]
    fn remote_emote_tracker_interrupt_vs_clear_and_bounded_queue() {
        let mut tracker = RemoteEmoteTracker::default();
        let p1 = PlayerId(1);
        let p2 = PlayerId(2);

        // Interrupt queues a native stop only when active_anims held an emote.
        let a1 = sample_anim(1, 0x11, 0x22);
        tracker.apply_anim_state(&a1);
        tracker.queue_anim_sync(sample_anim(1, 0x33, 0x44));
        tracker.interrupt_emote(p1);
        assert!(tracker.active_anim(p1).is_none());
        assert_eq!(tracker.drain_interrupted().collect::<Vec<_>>(), vec![p1]);
        assert!(tracker.take_pending().is_empty());

        // Clear removes pending, active, AND any queued interrupt without firing a native stop.
        tracker.apply_anim_state(&sample_anim(2, 0x55, 0x66));
        tracker.interrupt_emote(p2);
        tracker.clear_ped_emotes(p2);
        assert!(tracker.drain_interrupted().next().is_none());

        // Queue stays bounded at MAX_PENDING_ANIMS (256), evicting oldest entries first.
        for i in 0..(MAX_PENDING_ANIMS as u16 + 10) {
            tracker.queue_anim_sync(sample_anim(i + 100, 1, u32::from(i) + 1));
        }
        let pending = tracker.take_pending();
        assert_eq!(pending.len(), MAX_PENDING_ANIMS);
        assert_eq!(pending[0].clip_hash, 11);
    }

    #[test]
    fn s12_deferred_persistent_emote_survives_avatar_streaming_and_expires_after_deadline() {
        let mut tracker = RemoteEmoteTracker::default();
        let pid = PlayerId(9);
        let now = Instant::now();
        // Persistent looping emote (0x20) arrives while remote avatar is still streaming in.
        let mut loop_anim = sample_anim(9, 0x1111, 0x2222);
        loop_anim.flags = 0x20;
        tracker.queue_anim_sync(loop_anim.clone());
        let drained = tracker.take_pending();
        for a in drained {
            assert!(!tracker.apply_anim_state(&a));
            tracker.defer_remote_anim(a, now);
        }
        // Avatar is not spawned yet, but peer is still in `remote_players`: must NOT erase active!
        tracker.retain_live_with_deadline(now + Duration::from_secs(2), |_| false, |p| p == pid);
        assert_eq!(tracker.active_anim(pid), Some(&loop_anim));
        // Avatar finishes streaming in at t+3s -> deferred emote drains and plays.
        let ready = tracker.take_ready_deferred(|p| p == pid);
        assert_eq!(ready, vec![loop_anim.clone()]);

        // Deferred emote expires past MAX_DEFERRED_EMOTE_AGE (15 s) if avatar never loads.
        tracker.apply_anim_state(&loop_anim);
        tracker.defer_remote_anim(loop_anim.clone(), now);
        tracker.retain_live_with_deadline(
            now + MAX_DEFERRED_EMOTE_AGE + Duration::from_secs(1),
            |_| false,
            |p| p == pid,
        );
        assert!(tracker.active_anim(pid).is_none());
        assert!(tracker.take_ready_deferred(|_| true).is_empty());

        // One-shot auto-blend-out gesture (0x8000 without 0x20/0x01) is NOT deferred.
        let mut one_shot = sample_anim(9, 0x3333, 0x4444);
        one_shot.flags = 0x208000;
        assert!(!is_persistent_emote_flags(one_shot.flags));
        tracker.apply_anim_state(&one_shot);
        tracker.defer_remote_anim(one_shot, now);
        assert!(tracker.take_ready_deferred(|_| true).is_empty());

        // Hold-at-end emote (`flags = 0`, e.g., sit / crossarms) IS persistent and deferred.
        let mut sit = sample_anim(9, 0x5555, 0x6666);
        sit.flags = 0;
        assert!(is_persistent_emote_flags(sit.flags));
        tracker.apply_anim_state(&sit);
        tracker.defer_remote_anim(sit.clone(), now);
        // Interrupt / peer leave clears deferred emote cleanly.
        tracker.clear_ped_emotes(pid);
        assert!(tracker.take_ready_deferred(|_| true).is_empty());
        assert!(tracker.active_anim(pid).is_none());
    }
}

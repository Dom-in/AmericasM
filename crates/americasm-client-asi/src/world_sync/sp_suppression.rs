//! Centralized RAGE9 single-player (SP) interference suppression layer for `world_sync`.
//!
//! Strictly acyclic dependency DAG:
//! - Depends ONLY on [`super::local_state`], [`super::vehicle_seats`], `crate::discovery`,
//!   `crate::diag_log`, `crate::runtime::game_window_is_foreground`, `americasm_proto`, and
//!   `americasm_state_bags`.
//! - NEVER imports `StandaloneWorldSync`, `RemoteAvatar`, `RemoteVehicle`, `remote_ped`, or
//!   `VehPoseWrite`.
//!
//! Internally split into two layers:
//! - **Section I — Pure SP Suppression Policies & State Machines (Safe Rust):** zero raw pointer
//!   dereferences, trivially unit-testable offline.
//! - **Section II — AOB-Verified RAGE9 Suppression Executors (`unsafe`):** main script tick thread
//!   only, every memory touch guarded by `is_plausible_user_ptr`, `is_readable_range` /
//!   `is_writable_range`, handle validation, and vtable RVA checks.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use americasm_proto::{
    BagTarget, BagValue, NetEntityId, PlayerId, PlayerState, StateBagStore, player_flags,
    vehicle_flags,
};

use crate::discovery::{
    ResolvedCombatVehicleSync, ResolvedExtendedSync, is_readable_range, is_writable_range,
};

use super::local_state::{
    Comp46TargetPtr, Comp47SeatState, Comp47VehiclePtr, LocalVehicleSnapshot, MIN_USER_ADDR,
    PedSeatState, is_plausible_user_ptr,
};
use super::vehicle_seats::{SeatChangeFence, VEH_SEAT_COUNT, occupied_for_yield, seat_of_handle};

// ===========================================================================
// Section I — Pure SP Suppression Policies & State Machines (Safe Rust)
// ===========================================================================

// ---------------------------------------------------------------------------
// 1. Remote-Ped AI, Event-Group, Config-Flag & Hit-Reaction Suppression
// ---------------------------------------------------------------------------

/// Explicit neutral relationship group (`REL_NO_RELATIONSHIP`).
pub(crate) const REL_GROUP_NO_RELATIONSHIP_HASH: u32 = 0x252f_f97d;
/// Civilian male relationship group (`REL_GROUP_CIVMALE`) used for PvP-enabled remote player peds
/// so players can target and damage each other cleanly without SP friendly-fire weapon lowering.
pub const REL_GROUP_CIVMALE_HASH: u32 = 0x02b8_fa80;

/// Authoritative PvP & ragdoll target state for a remote player ped.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct RemotePedPvpPlan {
    pub relationship_group: u32,
    pub can_be_damaged: bool,
    pub invincible: bool,
    /// `false` while alive to eliminate shooter-only ragdoll desync; `true` only when downed.
    pub can_ragdoll: bool,
}

/// Computes the exact PvP state plan for a remote player ped:
/// - Moves PvP-enabled remote peds into [`REL_GROUP_CIVMALE_HASH`] (`0x02B8FA80`) with
///   `can_be_damaged = true` and `invincible = false`.
/// - Disables client-side ragdoll (`can_ragdoll = false`) while alive so bullets/bumps never cause
///   shooter-only ragdoll desync, re-enabling ragdoll only when server-authoritative `downed = true`.
#[inline]
pub const fn plan_remote_ped_pvp(pvp_enabled: bool, downed: bool) -> RemotePedPvpPlan {
    RemotePedPvpPlan {
        relationship_group: if pvp_enabled {
            REL_GROUP_CIVMALE_HASH
        } else {
            REL_GROUP_NO_RELATIONSHIP_HASH
        },
        can_be_damaged: pvp_enabled && !downed,
        invincible: !pvp_enabled || downed,
        can_ragdoll: downed,
    }
}
/// Base offset of the `CPedConfigFlags` bitfield inside `comp40` (`ped_comp_config_flags`).
pub(crate) const PED_CONFIG_FLAGS_BASE_OFF: usize = 0x10;
/// Upper bound on `CPedConfigFlags` bit indices touched through `set_ped_config_flag_bit`.
pub(crate) const PED_CONFIG_FLAGS_MAX_INDEX: u16 = 512;
/// `CPedConfigFlags` flag 121 (`CanAttackFriendly`: `byte [comp40 + 0x1f] |= 0x02`).
pub(crate) const PED_CONFIG_FLAG_CAN_ATTACK_FRIENDLY: u16 = 121;
/// `CPedEventGroup` combat/damage reaction exempt bit (`[comp1a + 0xd60] |= 0x02`).
pub(crate) const EVENT_GROUP_COMBAT_REACTION_EXEMPT_OFF: usize = 0xd60;
pub(crate) const EVENT_GROUP_COMBAT_REACTION_EXEMPT_BIT: u8 = 0x02;
/// `CPedIntelligence::m_TaskTreePed` offset (`[intel + 0x650]`) & `m_Tasks[6]` (`[tree + 0x20]`).
pub(crate) const INTEL_TASK_TREE_PED_OFF: usize = 0x650;
pub(crate) const TASK_TREE_TASKS_ARRAY_OFF: usize = 0x20;
pub const TASK_TREE_SLOT_COUNT: usize = 6;

/// Ped entity handle type tag (`CPed` handles match `(h & 0x003e_0000) == 0x0006_0000`).
const PED_HANDLE_TYPE_MASK: u32 = 0x003e_0000;
const PED_HANDLE_TYPE_PED: u32 = 0x0006_0000;

/// Maximum squared drift (`3.0 m`) within which remote locomotion yields to an active
/// Priority 0 (`PhysicalResponse` / ragdoll) or Priority 1 (`EventResponseTemp` / hit flinch) task.
pub const HIT_REACTION_YIELD_MAX_DRIFT_SQ: f32 = 3.0 * 3.0;

#[inline]
fn is_valid_ped_handle(ped_handle: u32) -> bool {
    ped_handle != 0 && (ped_handle & PED_HANDLE_TYPE_MASK) == PED_HANDLE_TYPE_PED
}

/// Returns `true` when locomotion writes should yield to an active Priority 0 (`PhysicalResponse` /
/// ragdoll) or Priority 1 (`EventResponseTemp` / melee hit flinch) task (`< 3.0 m` drift, non-warp).
#[inline]
pub fn should_yield_for_hit_reaction(
    has_reaction_task: bool,
    pos_delta_sq: f32,
    force_snap: bool,
) -> bool {
    has_reaction_task
        && !force_snap
        && pos_delta_sq.is_finite()
        && pos_delta_sq < HIT_REACTION_YIELD_MAX_DRIFT_SQ
}

// ---------------------------------------------------------------------------
// 2. Seated Remote-Driver Priority-1 Forced-Exit Guard
// ---------------------------------------------------------------------------

/// Returns `true` when `CTaskTreePed::m_Tasks` has an active Priority-1 forced-exit /
/// event-response task while Priority-0 physical response / ragdoll is inactive.
#[inline]
pub fn should_clear_seated_driver_eject_task(
    slots: &[Option<usize>; TASK_TREE_SLOT_COUNT],
) -> bool {
    slots[0].is_none() && slots[1].is_some()
}

// ---------------------------------------------------------------------------
// 3. Ordinary Shared-Vehicle Boarding Redirect (SP Carjack Suppression)
// ---------------------------------------------------------------------------

/// Highest passenger seat index targeted by engine-intent passenger boarding redirect (`1..=3`).
pub const PASSENGER_REDIRECT_MAX_SEAT: i8 = 3;
/// Cooldown applied after voluntary vehicle exit or a passenger redirect warp on the same car.
pub const PASSENGER_REDIRECT_COOLDOWN: Duration = Duration::from_millis(1200);

/// Per-client rising-edge and cooldown tracker for redirecting ordinary `Y`/`F` carjack attempts
/// on a remote-driven vehicle into a verified free passenger seat (`1..=3`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassengerRedirectState {
    last_local_ped: Option<(usize, u32)>,
    prev_local_veh_ptr: Option<usize>,
    prev_comp46_alt_ptr: Option<usize>,
    last_exited_veh: Option<(usize, Instant)>,
    last_redirect: Option<(usize, Instant)>,
}

impl PassengerRedirectState {
    /// Strict typed entry point driven directly from [`LocalVehicleSnapshot`].
    ///
    /// Fails closed (`None`) without mutating `prev_local_veh_ptr` or arming `last_exited_veh`
    /// whenever `comp47` is [`Comp47SeatState::Unknown`]. Returns `Some(Comp46TargetPtr)` strictly
    /// on a 2-frame on-foot rising edge of `comp46+0xda0`.
    pub fn observe_snapshot(
        &mut self,
        local_ped: usize,
        local_handle: u32,
        snap: LocalVehicleSnapshot,
        now: Instant,
    ) -> Option<Comp46TargetPtr> {
        let comp47_veh = snap.comp47_resolved_vehicle()?;
        let target = snap.comp46.target();
        let rising = self.observe_and_rising_target(
            local_ped,
            local_handle,
            comp47_veh.map(Comp47VehiclePtr::as_raw),
            target.map(|t| t.as_raw()),
            now,
        )?;
        target.map(|t| t.ptr()).filter(|p| p.as_raw() == rising)
    }

    /// Updates state unconditionally every tick (in-car and on-foot) and returns
    /// `Some(target_ped_ptr)` strictly on a 2-frame on-foot rising edge of `comp46+0xda0`.
    pub fn observe_and_rising_target(
        &mut self,
        local_ped: usize,
        local_handle: u32,
        local_veh_ptr: Option<usize>,
        comp46_alt_ptr: Option<usize>,
        now: Instant,
    ) -> Option<usize> {
        let ped_id = (local_ped, local_handle);
        if self.last_local_ped != Some(ped_id) {
            self.reset();
            self.last_local_ped = Some(ped_id);
            self.prev_local_veh_ptr = local_veh_ptr;
            self.prev_comp46_alt_ptr = comp46_alt_ptr;
            return None;
        }
        if let Some(exited) = self.prev_local_veh_ptr
            && local_veh_ptr != Some(exited)
        {
            self.last_exited_veh = Some((exited, now));
        }
        let was_on_foot = self.prev_local_veh_ptr.is_none();
        let prev_alt = self.prev_comp46_alt_ptr;
        self.prev_local_veh_ptr = local_veh_ptr;
        self.prev_comp46_alt_ptr = comp46_alt_ptr;
        if was_on_foot
            && local_veh_ptr.is_none()
            && comp46_alt_ptr.is_some()
            && comp46_alt_ptr != prev_alt
        {
            comp46_alt_ptr
        } else {
            None
        }
    }

    /// Returns `true` when `veh_ptr` is outside both the voluntary-exit and recent-redirect
    /// cooldown windows (`PASSENGER_REDIRECT_COOLDOWN`).
    pub fn can_redirect_vehicle(&self, veh_ptr: usize, now: Instant) -> bool {
        let in_exit_cooldown = self.last_exited_veh.is_some_and(|(v, at)| {
            v == veh_ptr && now.saturating_duration_since(at) < PASSENGER_REDIRECT_COOLDOWN
        });
        let in_redirect_cooldown = self.last_redirect.is_some_and(|(v, at)| {
            v == veh_ptr && now.saturating_duration_since(at) < PASSENGER_REDIRECT_COOLDOWN
        });
        !in_exit_cooldown && !in_redirect_cooldown
    }

    pub fn record_redirect(&mut self, veh_ptr: usize, now: Instant) {
        self.last_redirect = Some((veh_ptr, now));
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Maps live `comp47` seat state to `Some(Option<veh_ptr>)`, failing closed (`None`) on `Unknown`.
#[cfg(test)]
#[inline]
pub(crate) fn comp47_vehicle_ptr(state: PedSeatState) -> Option<Option<usize>> {
    Comp47SeatState::from_ped_seat_state(state)
        .vehicle_ptr()
        .map(|veh| veh.map(Comp47VehiclePtr::as_raw))
}

/// Returns `true` when post-warp `comp47` seat state confirms entry into `veh_ptr`.
#[inline]
pub(crate) fn passenger_redirect_entered_vehicle(after: PedSeatState, veh_ptr: usize) -> bool {
    Comp47SeatState::from_ped_seat_state(after).is_in_vehicle(veh_ptr)
}

/// World/pause gate for passenger boarding redirect. Intentionally excludes NUI keyboard focus
/// (`nui_focus`) because `comp46+0xda0` is already a live engine boarding transition accepted by
/// RAGE9 (e.g. gamepad `Y` while a non-blocking welcome HUD holds NUI focus).
#[inline]
pub fn passenger_redirect_world_allows(
    creator_lit: bool,
    pending_local_swap: bool,
    own_veh_place: bool,
    game_paused: bool,
) -> bool {
    !creator_lit && !pending_local_swap && !own_veh_place && !game_paused
}

/// Fail-closed combat/ragdoll/aiming/death gate for passenger boarding redirect.
#[inline]
pub fn local_ped_tasks_allow_passenger_redirect(
    slots: Option<&[Option<usize>; TASK_TREE_SLOT_COUNT]>,
    dead_or_downed: bool,
    is_aiming: bool,
) -> bool {
    if dead_or_downed || is_aiming {
        return false;
    }
    slots.is_some_and(|s| s[0].is_none() && s[1].is_none() && s[2].is_none())
}

/// Picks the first verified free passenger seat (`1..=PASSENGER_REDIRECT_MAX_SEAT`) on an
/// unlocked vehicle whose learned `driver_entry` currently holds `driver_handle` and does not
/// already contain `local_handle`. Never returns seat `0`.
pub fn select_passenger_redirect_seat(
    veh_flags: u16,
    bag_locked: bool,
    seats: &[u32; VEH_SEAT_COUNT],
    driver_entry: Option<i8>,
    driver_handle: u32,
    local_handle: u32,
    server_held_seats: &[i8],
) -> Option<i8> {
    if (veh_flags & vehicle_flags::LOCKED) != 0 || bag_locked {
        return None;
    }
    let driver_slot = driver_entry?;
    if seat_of_handle(seats, driver_handle) != Some(driver_slot) {
        return None;
    }
    if seat_of_handle(seats, local_handle).is_some() {
        return None;
    }
    let occupied = occupied_for_yield(seats, Some(driver_slot));
    (1..=PASSENGER_REDIRECT_MAX_SEAT)
        .filter(|s| !server_held_seats.contains(s))
        .find(|&s| occupied.get(usize::from(s as u8)) == Some(&false))
}

pub(crate) fn passenger_redirect_fence_clear(
    fence: &SeatChangeFence,
    local_ped: usize,
    veh_ptr: usize,
    driver_ped: usize,
) -> bool {
    !fence.holds(local_ped)
        && !fence.holds(veh_ptr)
        && !fence.holds(driver_ped)
        && !fence.is_parked(veh_ptr)
}

pub(crate) fn is_server_confirmed_remote_driver(
    remote_players: &[(PlayerId, PlayerState)],
    driver_pid: PlayerId,
    vid: NetEntityId,
) -> bool {
    remote_players.iter().any(|&(pid, ref st)| {
        pid == driver_pid
            && (st.flags & player_flags::IN_VEHICLE) != 0
            && st.veh_net_id == vid
            && st.seat_idx == 0
    })
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) fn is_local_aiming_rmb() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    const VK_RBUTTON: i32 = 0x02;
    crate::runtime::game_window_is_foreground()
        && (unsafe { GetAsyncKeyState(VK_RBUTTON) } as u16 & 0x8000) != 0
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub(crate) fn is_local_aiming_rmb() -> bool {
    false
}

/// World-level safety flags evaluated by Gate 1 of [`plan_passenger_redirect`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PassengerRedirectWorldGate {
    pub creator_lit: bool,
    pub pending_local_swap: bool,
    pub own_veh_place: bool,
    pub game_paused: bool,
}

/// Pure, ECS-decoupled candidate data evaluated by [`plan_passenger_redirect`].
#[derive(Clone, Copy)]
pub(crate) struct PassengerRedirectCandidate<'a> {
    pub local_ped: usize,
    pub local_handle: u32,
    pub driver_pid: PlayerId,
    pub driver_ped: usize,
    pub driver_handle: u32,
    pub vid: NetEntityId,
    pub veh_ptr: usize,
    pub veh_flags: u16,
    pub bag_locked: Option<bool>,
    pub seats: &'a [u32; VEH_SEAT_COUNT],
    pub driver_entry: Option<i8>,
    pub remote_players: &'a [(PlayerId, PlayerState)],
    pub veh_seat_occupants: &'a [(i8, PlayerId)],
    pub local_tasks: Option<&'a [Option<usize>; TASK_TREE_SLOT_COUNT]>,
    pub dead_or_downed: bool,
    pub is_aiming: bool,
}

impl PassengerRedirectCandidate<'_> {
    pub(crate) fn confirmed_entry(
        &self,
        after: PedSeatState,
        requested: i8,
        entries: Option<&[u32; VEH_SEAT_COUNT]>,
    ) -> bool {
        let (Some(entries), Some(driver)) = (entries, self.driver_entry) else {
            return false;
        };
        passenger_redirect_entered_vehicle(after, self.veh_ptr)
            && (1..=PASSENGER_REDIRECT_MAX_SEAT).contains(&requested)
            && seat_of_handle(entries, self.driver_handle) == Some(driver)
            && seat_of_handle(entries, self.local_handle).is_some_and(|idx| {
                super::vehicle_seats::observed_seat_number(idx, driver) == requested
            })
    }
}

/// Pure 8-gate policy planner for redirecting an ordinary on-foot `comp46+0xda0` carjack rising
/// edge into a verified free passenger seat (`1..=PASSENGER_REDIRECT_MAX_SEAT`).
///
/// Decoupled from `StandaloneWorldSync` / `RemoteAvatar` / `RemoteVehicle` so every gate can be
/// exercised deterministically offline without engine memory.
pub(crate) fn plan_passenger_redirect(
    state: &PassengerRedirectState,
    fence: &SeatChangeFence,
    world: PassengerRedirectWorldGate,
    cand: &PassengerRedirectCandidate<'_>,
    now: Instant,
) -> Option<i8> {
    // Gate 1: world / pause / swap state clean.
    if !passenger_redirect_world_allows(
        world.creator_lit,
        world.pending_local_swap,
        world.own_veh_place,
        world.game_paused,
    ) {
        return None;
    }
    // Gates 3 & 4: local ped alive, not aiming, and task slots 0..=2 idle.
    if !local_ped_tasks_allow_passenger_redirect(
        cand.local_tasks,
        cand.dead_or_downed,
        cand.is_aiming,
    ) {
        return None;
    }
    // Gate 5: server authoritatively confirms driver_pid in seat 0 of vid.
    if !is_server_confirmed_remote_driver(cand.remote_players, cand.driver_pid, cand.vid) {
        return None;
    }
    // Gate 6: vehicle cooldown and seat-change fences clear.
    if !state.can_redirect_vehicle(cand.veh_ptr, now)
        || !passenger_redirect_fence_clear(fence, cand.local_ped, cand.veh_ptr, cand.driver_ped)
    {
        return None;
    }
    // Gate 7: merge server-held seats from both player states and vehicle snapshot, then pick
    // the first verified free passenger seat 1..=3 on an unlocked car.
    let mut server_held: Vec<i8> = cand
        .remote_players
        .iter()
        .filter(|(_, st)| (st.flags & player_flags::IN_VEHICLE) != 0 && st.veh_net_id == cand.vid)
        .map(|(_, st)| st.seat_idx)
        .collect();
    for &(seat_idx, _) in cand.veh_seat_occupants {
        if !server_held.contains(&seat_idx) {
            server_held.push(seat_idx);
        }
    }
    select_passenger_redirect_seat(
        // Resolve the authoritative lock once, exactly as the native visuals do.
        effective_vehicle_visual_flags(cand.veh_flags, cand.bag_locked),
        false,
        cand.seats,
        cand.driver_entry,
        cand.driver_handle,
        cand.local_handle,
        &server_held,
    )
}

// ---------------------------------------------------------------------------
// 4. Contended Seat Recovery Deferral (Non-Proximity)
// ---------------------------------------------------------------------------

/// Upper bound on deferring remote-driver recovery while a verified local entry transition runs.
pub const CONTENDED_ENTRY_DEFER_MAX: Duration = Duration::from_millis(1500);

/// Bounded, non-proximity deferral state for remote-driver recovery while the local ped
/// executes a verified engine vehicle-entry transition. Bare distance alone must never
/// activate this guard; once `CONTENDED_ENTRY_DEFER_MAX` elapses, recovery resumes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContendedSeatDeferral {
    started_at: Option<Instant>,
}

impl ContendedSeatDeferral {
    /// Returns `true` only while `local_entry_active` is verified by engine state (never
    /// bare proximity) and the deferral has stayed within [`CONTENDED_ENTRY_DEFER_MAX`].
    pub fn should_defer(&mut self, local_entry_active: bool, now: Instant) -> bool {
        if !local_entry_active {
            self.started_at = None;
            return false;
        }
        let started = *self.started_at.get_or_insert(now);
        now.saturating_duration_since(started) < CONTENDED_ENTRY_DEFER_MAX
    }

    /// Typed convenience wrapper over [`LocalVehicleSnapshot::is_entering_or_contending`]:
    /// only seat `0` (remote driver) may be deferred; passenger seats `1..=3` never defer.
    #[inline]
    pub fn should_defer_for_snapshot(
        &mut self,
        seat_idx: i8,
        local_snap: &LocalVehicleSnapshot,
        veh_ptr: usize,
        driver_ped_ptr: usize,
        now: Instant,
    ) -> bool {
        seat_idx == 0
            && self.should_defer(
                local_snap.is_entering_or_contending(veh_ptr, driver_ped_ptr),
                now,
            )
    }

    pub fn reset(&mut self) {
        self.started_at = None;
    }
}

// ---------------------------------------------------------------------------
// 5. Parked-Car Orientation Drift, Visual Lock & `car_physics=off` Suppression
// ---------------------------------------------------------------------------

/// Minimum squared distance (`4 m`) from the local player to BOTH the target
/// and live vehicle positions before a parked angle recovery may run.
pub(crate) const VEH_PARKED_ANGLE_MIN_LOCAL_DIST_SQ: f32 = 4.0 * 4.0;

/// Maximum valid absolute world coordinate (matches `world_sync::MAX_WORLD_COORD_ABS`).
const PARKED_WORLD_COORD_ABS_MAX: f32 = 20_000.0;

#[inline]
fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

#[inline]
fn dist_sq_3d(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

#[inline]
fn quat_norm_sq(q: [f32; 4]) -> f32 {
    q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]
}

#[inline]
fn quat_angle_between_rad_local(a: [f32; 4], b: [f32; 4]) -> f32 {
    let normalize = |q: [f32; 4]| {
        let n2 = quat_norm_sq(q);
        if !n2.is_finite() || n2 < 1e-12 {
            [0.0, 0.0, 0.0, 1.0]
        } else {
            let inv = n2.sqrt().recip();
            [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv]
        }
    };
    let qa = normalize(a);
    let qb = normalize(b);
    let dot = (qa[0] * qb[0] + qa[1] * qb[1] + qa[2] * qb[2] + qa[3] * qb[3])
        .abs()
        .clamp(0.0, 1.0);
    2.0 * dot.acos()
}

#[inline]
pub(crate) fn parked_angle_eligible(
    moving: bool,
    dead_reckoned: bool,
    is_local_vehicle: bool,
    local_is_occupant: bool,
    local_pos: [f32; 3],
    target_pos: [f32; 3],
    readback: Option<[f32; 3]>,
) -> bool {
    !moving
        && !dead_reckoned
        && !is_local_vehicle
        && !local_is_occupant
        && dist_sq_3d(local_pos, target_pos) > VEH_PARKED_ANGLE_MIN_LOCAL_DIST_SQ
        && readback.is_some_and(|live| {
            live.iter()
                .all(|v| v.is_finite() && v.abs() <= PARKED_WORLD_COORD_ABS_MAX)
                && dist_sq_3d(local_pos, live) > VEH_PARKED_ANGLE_MIN_LOCAL_DIST_SQ
        })
}

/// Bounded parked-vehicle orientation recovery core (decoupled from `VehPoseWrite` to keep
/// `sp_suppression` strictly acyclic): checks live engine rotation at most every 100 ms when
/// parked (`is_skip`) and requires two consecutive valid readings > 90 deg from target within
/// 250 ms before returning `true` (requesting at most one `Resync` until the next motion reset).
#[derive(Default, Debug)]
pub(crate) struct ParkedAngleCore {
    last_check: Option<Instant>,
    far: bool,
    attempted: bool,
}

impl ParkedAngleCore {
    pub(crate) fn refine_skip(
        &mut self,
        is_skip: bool,
        is_motion_reset: bool,
        now: Instant,
        eligible: bool,
        target: [f32; 4],
        current: impl FnOnce() -> Option<[f32; 4]>,
    ) -> bool {
        if is_motion_reset {
            *self = Self::default();
            return false;
        }
        if !is_skip || !eligible {
            self.last_check = None;
            self.far = false;
            return false;
        }
        let age = self
            .last_check
            .map(|last| now.saturating_duration_since(last));
        if self.attempted || age.is_some_and(|gap| gap < Duration::from_millis(100)) {
            return false;
        }
        self.last_check = Some(now);
        let valid = |q| (0.90..=1.10).contains(&quat_norm_sq(q));
        let far = valid(target)
            && current().is_some_and(|live| {
                valid(live)
                    && quat_angle_between_rad_local(live, target) > std::f32::consts::FRAC_PI_2
            });
        if far && self.far && age.is_some_and(|gap| gap <= Duration::from_millis(250)) {
            self.attempted = true;
            return true;
        }
        self.far = far;
        false
    }
}

/// Merges authoritative `veh:locked` state bag into `VehicleVisuals::flags` so native RAGE9 door
/// lock state stays synchronized even on Lua-locked parked cars.
#[inline]
pub fn effective_vehicle_visual_flags(flags: u16, bag_locked: Option<bool>) -> u16 {
    match bag_locked {
        Some(true) => flags | vehicle_flags::LOCKED,
        Some(false) => flags & !vehicle_flags::LOCKED,
        None => flags,
    }
}

/// How remote cars' physics bodies are driven (the `car_physics` switch, v10.20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarPhysicsMode {
    /// Pose writes only: the body sleeps and the wheels never turn.
    Off,
    /// After each pose write a moving remote car's body is woken and handed its network velocity
    /// and spin, so the engine's own physics turns its wheels and reacts to hits (vimp item 1).
    Wake,
}

pub(crate) fn parse_car_physics_mode(s: &str) -> Option<CarPhysicsMode> {
    match s.trim().to_ascii_lowercase().as_str() {
        "wake" | "on" => Some(CarPhysicsMode::Wake),
        "off" => Some(CarPhysicsMode::Off),
        _ => None,
    }
}

/// The `car_physics` switch: the replicated convar, else `AMERICASM_CAR_PHYSICS` (a test
/// override read once), else off.
pub(crate) fn car_physics_mode(state_bags: &StateBagStore) -> CarPhysicsMode {
    if let Some(BagValue::Str(s)) = state_bags.get(BagTarget::Global, "__convar:car_physics")
        && let Some(mode) = parse_car_physics_mode(s)
    {
        return mode;
    }
    static ENV: OnceLock<Option<CarPhysicsMode>> = OnceLock::new();
    ENV.get_or_init(|| {
        std::env::var("AMERICASM_CAR_PHYSICS")
            .ok()
            .and_then(|s| parse_car_physics_mode(&s))
    })
    .unwrap_or(CarPhysicsMode::Off)
}

/// A car's physics body as the engine keeps it: the physical component, the body, its level
/// state (`+0x156`: 1 active, 2 asleep, 3 fixed) and its collider (`+0x20`, set only while
/// active; it holds the body's velocity at `+0xD0`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CarBody {
    pub(crate) comp: usize,
    pub(crate) body: usize,
    pub(crate) state: u8,
    pub(crate) collider: usize,
}

pub(crate) const CAR_BODY_STATE_OFF: usize = 0x156;
/// A body's own collision filter: what it collides with (include flags, u32).
pub(crate) const CAR_BODY_INCLUDE_FLAGS_OFF: usize = 0x100;
/// Include bits an awake remote car must not have: movable props (13), plants and palms (19)
/// and a special prop group (26). Roads, buildings, cars and peds stay in.
pub(crate) const REMOTE_CAR_SKIP_INCLUDE: u32 = (1 << 13) | (1 << 19) | (1 << 26);
pub(crate) const CAR_BODY_COLLIDER_OFF: usize = 0x20;
pub(crate) const CAR_COLLIDER_VEL_OFF: usize = 0xD0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CarProtection {
    Unchecked,
    Refused,
    Applied,
}

/// Maximum distance from the local player for near-tier active vehicle physics drive (metres).
pub const NEAR_TIER_PHYSICS_RADIUS_M: f32 = 60.0;
/// Position error threshold above which a remote car warps directly instead of velocity-driving.
pub const CAR_DRIVE_WARP_DIST_M: f32 = 20.0;
/// Target speed threshold below which a remote car is considered parked/standing (m/s).
pub const CAR_PARKED_SPEED_MPS: f32 = 0.3;
/// Tight resting position tolerance when parked & closely aligned (metres).
pub const CAR_PARKED_CLOSE_ERR_M: f32 = 0.5;
/// Tight resting heading tolerance when parked & closely aligned (radians).
pub const CAR_PARKED_CLOSE_YAW_RAD: f32 = 0.12;
/// Wider parked resting position tolerance (metres) preventing standing burnouts/wiggles.
pub const CAR_PARKED_REST_ERR_M: f32 = 1.5;
/// Heading tolerance for standing classification (radians).
pub const CAR_PARKED_REST_YAW_RAD: f32 = 0.3;
/// Duration a standing car may stay blocked without closing error by >= 0.1 m before resting.
pub const CAR_PARKED_BLOCKED_HOLD: Duration = Duration::from_millis(1500);
/// Maximum horizontal creep speed when closing a parked gap (m/s) so cars never shove players.
pub const CAR_PARKED_CREEP_MAX_MPS: f32 = 2.0;
/// Proportional position-error closure gain (1/s -> closes gap over ~0.5 s).
pub const CAR_DRIVE_GAP_GAIN: f32 = 2.0;
/// Maximum vertical correction velocity (m/s).
pub const CAR_DRIVE_Z_CLAMP_MPS: f32 = 2.0;
/// Proportional yaw-error closure gain (1/s).
pub const CAR_DRIVE_YAW_GAIN: f32 = 4.0;
/// Maximum angular yaw drive rate (rad/s).
pub const CAR_DRIVE_YAW_MAX_RAD_S: f32 = 4.0;
/// Maximum heading error (radians) driven purely by angular velocity before blending heading.
pub const CAR_DRIVE_ANG_VEL_MAX_ERR_RAD: f32 = 0.6;

/// Wraps an angle difference (radians) into `[-PI, PI]`.
#[inline]
pub fn wrap_angle_pi(mut a: f32) -> f32 {
    if !a.is_finite() {
        return 0.0;
    }
    while a > std::f32::consts::PI {
        a -= std::f32::consts::TAU;
    }
    while a < -std::f32::consts::PI {
        a += std::f32::consts::TAU;
    }
    a
}

/// Inputs for one tick of [`NearVehicleDriveState::compute`].
#[derive(Clone, Copy, Debug)]
pub struct NearVehicleDriveInput {
    pub cur_pos: [f32; 3],
    pub target_pos: [f32; 3],
    pub cur_heading: f32,
    pub target_heading: f32,
    pub target_vel: [f32; 3],
    pub dist_to_local_m: f32,
    pub now: Instant,
}

/// Pure output of [`NearVehicleDriveState::compute`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NearVehicleDriveCmd {
    /// Car is outside the near-tier `60 m` physics bubble: keep pose-only sync.
    OutOfNearTier,
    /// Car is parked within rest tolerance or blocked for `>= 1.5 s`: release drive force cleanly
    /// so parked cars never spin tires, wiggle, or shove players.
    Rest {
        blocked: bool,
        /// The car stands within [`CAR_PARKED_CLOSE_ERR_M`] and [`CAR_PARKED_CLOSE_YAW_RAD`] of
        /// its target: its own physics holds it, and no pose is written.
        settled: bool,
    },
    /// Error exceeds `20 m`: warp directly to target pose.
    Warp { pos: [f32; 3], heading: f32 },
    /// Active near-tier physics drive: velocity + proportional gap closure + angular-velocity yaw
    /// steering (preserving forward speed).
    Drive {
        /// True once on initial drive start so the engine turns on and handbrake releases.
        ensure_engine_on_handbrake_off: bool,
        lin_vel: [f32; 3],
        /// Smooth angular-velocity Z (rad/s) when `|heading_err| < 0.6 rad`.
        ang_vel_z: Option<f32>,
        /// Fallback partial heading step when `|heading_err| >= 0.6 rad`.
        fallback_heading: Option<f32>,
    },
}

/// Per-vehicle near-tier (`<= 60 m`) physics drive state with parked/blocked rest hysteresis.
#[derive(Clone, Copy, Debug, Default)]
pub struct NearVehicleDriveState {
    started: bool,
    last_target_heading: Option<(f32, Instant)>,
    stuck_since: Option<(f32, Instant)>,
    rest_ticks: u64,
    blocked_ticks: u64,
}

impl NearVehicleDriveState {
    #[inline]
    pub const fn rest_ticks(&self) -> u64 {
        self.rest_ticks
    }

    #[inline]
    pub const fn blocked_ticks(&self) -> u64 {
        self.blocked_ticks
    }

    #[inline]
    pub const fn is_started(&self) -> bool {
        self.started
    }

    /// Computes the physics-drive command for one frame on a remote vehicle.
    pub fn compute(&mut self, input: NearVehicleDriveInput) -> NearVehicleDriveCmd {
        if !input.dist_to_local_m.is_finite() || input.dist_to_local_m > NEAR_TIER_PHYSICS_RADIUS_M
        {
            self.stuck_since = None;
            return NearVehicleDriveCmd::OutOfNearTier;
        }
        let dx = input.target_pos[0] - input.cur_pos[0];
        let dy = input.target_pos[1] - input.cur_pos[1];
        let dz = input.target_pos[2] - input.cur_pos[2];
        let err = (dx * dx + dy * dy + dz * dz).sqrt();
        if !err.is_finite() {
            return NearVehicleDriveCmd::Rest {
                blocked: false,
                settled: false,
            };
        }
        if err > CAR_DRIVE_WARP_DIST_M {
            self.stuck_since = None;
            self.last_target_heading = Some((input.target_heading, input.now));
            return NearVehicleDriveCmd::Warp {
                pos: input.target_pos,
                heading: input.target_heading,
            };
        }

        let their_speed = (input.target_vel[0] * input.target_vel[0]
            + input.target_vel[1] * input.target_vel[1]
            + input.target_vel[2] * input.target_vel[2])
            .sqrt();
        let herr = wrap_angle_pi(input.target_heading - input.cur_heading);
        let standing =
            their_speed < CAR_PARKED_SPEED_MPS && herr.abs() < CAR_PARKED_REST_YAW_RAD;

        let blocked = if standing {
            match self.stuck_since {
                Some((best_err, since)) => {
                    if err < best_err - 0.1 {
                        self.stuck_since = Some((err, input.now));
                        false
                    } else {
                        input.now.saturating_duration_since(since) >= CAR_PARKED_BLOCKED_HOLD
                    }
                }
                None => {
                    self.stuck_since = Some((err, input.now));
                    false
                }
            }
        } else {
            self.stuck_since = None;
            false
        };

        let settled = their_speed < CAR_PARKED_SPEED_MPS
            && err < CAR_PARKED_CLOSE_ERR_M
            && herr.abs() < CAR_PARKED_CLOSE_YAW_RAD;
        if settled || (standing && (err < CAR_PARKED_REST_ERR_M || blocked)) {
            self.rest_ticks = self.rest_ticks.saturating_add(1);
            if blocked {
                self.blocked_ticks = self.blocked_ticks.saturating_add(1);
            }
            self.last_target_heading = Some((input.target_heading, input.now));
            return NearVehicleDriveCmd::Rest { blocked, settled };
        }

        let ensure_engine_on_handbrake_off = !self.started;
        self.started = true;

        let mut vx = input.target_vel[0] + dx * CAR_DRIVE_GAP_GAIN;
        let mut vy = input.target_vel[1] + dy * CAR_DRIVE_GAP_GAIN;
        let vz = input.target_vel[2] + dz.clamp(-CAR_DRIVE_Z_CLAMP_MPS, CAR_DRIVE_Z_CLAMP_MPS);

        // When target stands still, creep gently (<= 2 m/s) so parked cars never shove players.
        let horiz_speed = (vx * vx + vy * vy).sqrt();
        if their_speed < CAR_PARKED_SPEED_MPS && horiz_speed > CAR_PARKED_CREEP_MAX_MPS {
            let scale = CAR_PARKED_CREEP_MAX_MPS / horiz_speed;
            vx *= scale;
            vy *= scale;
        }

        let turn_rate = self
            .last_target_heading
            .map_or(0.0, |(prev_h, prev_t)| {
                let dt = input.now.saturating_duration_since(prev_t).as_secs_f32().max(0.01);
                wrap_angle_pi(input.target_heading - prev_h) / dt
            });
        self.last_target_heading = Some((input.target_heading, input.now));
        let yaw_rate =
            (turn_rate + herr * CAR_DRIVE_YAW_GAIN).clamp(-CAR_DRIVE_YAW_MAX_RAD_S, CAR_DRIVE_YAW_MAX_RAD_S);

        let (ang_vel_z, fallback_heading) = if herr.abs() < CAR_DRIVE_ANG_VEL_MAX_ERR_RAD {
            (Some(yaw_rate), None)
        } else {
            (None, Some(input.cur_heading + herr * 0.5))
        };

        NearVehicleDriveCmd::Drive {
            ensure_engine_on_handbrake_off,
            lin_vel: [vx, vy, vz],
            ang_vel_z,
            fallback_heading,
        }
    }
}

/// What happened when a remote car was handed its network motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CarFeed {
    /// Body awake, velocity and spin set.
    Fed,
    /// Protection was unavailable or the engine declined the wake.
    Refused,
    /// No body or a missing signature.
    NoBody,
}

// ---------------------------------------------------------------------------
// 6. Wardrobe Wake Policy & SP Ambient Vehicle Suppression
// ---------------------------------------------------------------------------

static BLOCK_AMBIENT_VEHICLES: AtomicBool = AtomicBool::new(false);

thread_local! {
    static IN_MP_VEHICLE_SPAWN: Cell<bool> = const { Cell::new(false) };
}

/// Enables or disables blocking of local random engine vehicle spawns
/// (`CVehicleFactory::CreateVehicle + 8`).
pub fn set_block_ambient_vehicles(block: bool) {
    BLOCK_AMBIENT_VEHICLES.store(block, Ordering::Release);
}

/// Returns `true` when the ambient vehicle gate hook should suppress a non-MP vehicle spawn.
#[inline]
pub fn should_block_ambient_vehicle_spawn() -> bool {
    BLOCK_AMBIENT_VEHICLES.load(Ordering::Acquire) && !IN_MP_VEHICLE_SPAWN.with(Cell::get)
}

/// RAII scope guard temporarily lifting the ambient vehicle spawn gate on the current thread
/// while `world_sync` executes an authorized multiplayer `CreateVehicle` call.
pub(crate) struct MpVehSpawnGuard;

impl MpVehSpawnGuard {
    pub(crate) fn enter() -> Self {
        IN_MP_VEHICLE_SPAWN.with(|c| c.set(true));
        Self
    }
}

impl Drop for MpVehSpawnGuard {
    fn drop(&mut self) {
        IN_MP_VEHICLE_SPAWN.with(|c| c.set(false));
    }
}

/// The local player's last cars kept safe from every removal.
pub const RECENT_LOCAL_VEHICLES: usize = 8;

/// Puts `handle` first in the local player's recent cars, keeping [`RECENT_LOCAL_VEHICLES`].
pub fn note_recent_local_vehicle(ring: &mut VecDeque<u32>, handle: u32) {
    if handle == 0 || ring.front() == Some(&handle) {
        return;
    }
    ring.retain(|&h| h != handle);
    ring.push_front(handle);
    ring.truncate(RECENT_LOCAL_VEHICLES);
}

/// Returns `true` when an untracked local vehicle in `VEH_POOL` is safe to sweep by OneSync
/// non-population-owner cleanup. Protects the active local vehicle, recently-exited local cars
/// (5 s grace), tracked server vehicles, and recently-promoted ambient cars.
#[allow(clippy::too_many_arguments)]
pub fn should_sweep_ambient_vehicle(
    veh_ptr: usize,
    local_veh_ptr: Option<usize>,
    last_local_veh: Option<(usize, Instant)>,
    is_tracked_remote: bool,
    is_recently_promoted: bool,
    is_recent_local: bool,
    dist_sq_to_local: f32,
    now: Instant,
) -> bool {
    const LOCAL_EXIT_SWEEP_GRACE: Duration = Duration::from_secs(5);
    if local_veh_ptr == Some(veh_ptr)
        || is_tracked_remote
        || is_recently_promoted
        || is_recent_local
    {
        return false;
    }
    if let Some((last_ptr, exited_at)) = last_local_veh
        && last_ptr == veh_ptr
        && now.saturating_duration_since(exited_at) < LOCAL_EXIT_SWEEP_GRACE
    {
        return false;
    }
    dist_sq_to_local <= 220.0 * 220.0
}

/// Decodes a wardrobe manager ped key into a valid remote [`PlayerId`].
#[inline]
pub(crate) fn decode_wardrobe_remote_player_id(key: u64) -> Option<PlayerId> {
    let raw = u16::try_from(key).ok()?;
    let pid = PlayerId(raw);
    pid.is_valid().then_some(pid)
}

/// All 15 safety guards required before sending a primary walking/idle wake task to a remote ped
/// right after wardrobe appearance equip (so driving, seat transfers, emotes, jumps, downed
/// states, and running strides are never interrupted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WardrobeWakeEligibility {
    pub pid_valid: bool,
    pub ped_ptr_matches: bool,
    pub missing_comps_zero: bool,
    pub downed: bool,
    pub waiting_for_car: bool,
    pub seated_veh_some: bool,
    pub seat_try_some: bool,
    pub exit_retry_some: bool,
    pub seat_fence_holds: bool,
    pub emote_active: bool,
    pub height_jumping: bool,
    pub loco_active_move_task: bool,
    pub loco_gait_idle: bool,
    pub loco_settling_xy_some: bool,
    pub entity_valid: bool,
}

/// Returns `true` iff every single guard in [`WardrobeWakeEligibility`] allows waking the ped.
#[inline]
pub(crate) fn should_wake_ped_after_wardrobe_equip(e: &WardrobeWakeEligibility) -> bool {
    e.pid_valid
        && e.ped_ptr_matches
        && e.missing_comps_zero
        && !e.downed
        && !e.waiting_for_car
        && !e.seated_veh_some
        && !e.seat_try_some
        && !e.exit_retry_some
        && !e.seat_fence_holds
        && !e.emote_active
        && !e.height_jumping
        && !e.loco_active_move_task
        && e.loco_gait_idle
        && !e.loco_settling_xy_some
        && e.entity_valid
}

// ===========================================================================
// Section II — AOB-Verified RAGE9 Suppression Executors (`unsafe`)
// ===========================================================================

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Vec4Aligned([f32; 4]);

#[inline]
fn read_u8_safe(addr: usize) -> Option<u8> {
    if addr < MIN_USER_ADDR || !is_readable_range(addr, 1) {
        return None;
    }
    Some(unsafe { (addr as *const u8).read_unaligned() })
}

#[inline]
fn read_usize_safe(addr: usize) -> Option<usize> {
    if addr < MIN_USER_ADDR || !is_readable_range(addr, 8) {
        return None;
    }
    Some(unsafe { (addr as *const usize).read_unaligned() })
}

#[inline]
fn write_u8_safe(addr: usize, val: u8) -> bool {
    if addr < MIN_USER_ADDR || !is_writable_range(addr, 1) {
        return false;
    }
    unsafe { (addr as *mut u8).write_unaligned(val) };
    true
}

/// Sets or clears a verified `CPedConfigFlags` bit in `comp40` (`[comp40 + 0x10 + idx/8]`)
/// via the AOB-resolved `ped_comp_config_flags` getter.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `ped_handle` and verified `flag_index`.
pub unsafe fn set_ped_config_flag_bit(
    base: usize,
    ext: &ResolvedExtendedSync,
    ped_handle: u32,
    flag_index: u16,
    enable: bool,
) -> bool {
    let Some(getter_rva) = ext.ped_comp_config_flags else {
        return false;
    };
    if flag_index >= PED_CONFIG_FLAGS_MAX_INDEX
        || !is_plausible_user_ptr(base)
        || !is_valid_ped_handle(ped_handle)
    {
        return false;
    }
    type GetFlagsFn = unsafe extern "C" fn(u32) -> *mut u8;
    let get_flags: GetFlagsFn = unsafe { std::mem::transmute(base + getter_rva) };
    let comp40 = unsafe { get_flags(ped_handle) } as usize;
    if !is_plausible_user_ptr(comp40) {
        return false;
    }
    let byte_off = PED_CONFIG_FLAGS_BASE_OFF + usize::from(flag_index / 8);
    let bit_mask = 1u8 << (flag_index % 8);
    let addr = comp40 + byte_off;
    let Some(cur) = read_u8_safe(addr) else {
        return false;
    };
    let next = if enable {
        cur | bit_mask
    } else {
        cur & !bit_mask
    };
    write_u8_safe(addr, next)
}

/// Enables `CPedConfigFlags` flag 121 (`CanAttackFriendly`: `byte [comp40 + 0x1f] |= 0x02`)
/// using the AOB-resolved `ped_comp_config_flags` getter so melee lock-on works on remote peds.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `ped_handle`.
pub(crate) unsafe fn enable_ped_can_attack_friendly(
    base: usize,
    ext: &ResolvedExtendedSync,
    ped_handle: u32,
) -> bool {
    // SAFETY: caller upholds main-thread and live-handle invariants for verified flag 121.
    unsafe {
        set_ped_config_flag_bit(
            base,
            ext,
            ped_handle,
            PED_CONFIG_FLAG_CAN_ATTACK_FRIENDLY,
            true,
        )
    }
}

/// Suppresses ambient AI wandering/fleeing on a remote ped while exempting melee/damage hit
/// reactions (`[comp1a + 0xd60] |= 0x02`) using strictly AOB-resolved symbols.
///
/// Clears ONLY task priorities `[1, 2, 3]` (never Priority `0` physical/ragdoll or Priority `5`
/// primary seated/movement tasks).
///
/// # Safety
/// Must run on the main script tick thread with a valid live `ped_handle`.
pub(crate) unsafe fn configure_remote_ped_combat_ai(
    base: usize,
    ext: &ResolvedExtendedSync,
    ped_handle: u32,
) -> bool {
    let (Some(ev_group_rva), Some(set_block_rva), Some(flush_rva)) = (
        ext.ped_comp_event_group,
        ext.set_blocking_non_temp_events,
        ext.flush_all_events,
    ) else {
        return false;
    };
    if !is_plausible_user_ptr(base) || !is_valid_ped_handle(ped_handle) {
        return false;
    }
    type GetCompFn = unsafe extern "C" fn(u32) -> *mut u8;
    type SetBlockingFn = unsafe extern "C" fn(*mut u8, u8);
    type FlushFn = unsafe extern "C" fn(*mut u8);

    let get_comp1a: GetCompFn = unsafe { std::mem::transmute(base + ev_group_rva) };
    let comp1a = unsafe { get_comp1a(ped_handle) };
    if !is_plausible_user_ptr(comp1a as usize) {
        return false;
    }
    let set_blocking: SetBlockingFn = unsafe { std::mem::transmute(base + set_block_rva) };
    let flush: FlushFn = unsafe { std::mem::transmute(base + flush_rva) };
    unsafe {
        set_blocking(comp1a, 1);
        let exempt_addr = (comp1a as usize) + EVENT_GROUP_COMBAT_REACTION_EXEMPT_OFF;
        if let Some(cur) = read_u8_safe(exempt_addr) {
            let _ = write_u8_safe(exempt_addr, cur | EVENT_GROUP_COMBAT_REACTION_EXEMPT_BIT);
        }
        flush(comp1a);
    }

    if let (Some(intel_rva), Some(tree_vt_rva), Some(clear_rva)) = (
        ext.ped_comp_intelligence,
        ext.vtable_task_tree_ped,
        ext.clear_task_at_priority,
    ) {
        let get_intel: GetCompFn = unsafe { std::mem::transmute(base + intel_rva) };
        let intel = unsafe { get_intel(ped_handle) } as usize;
        if is_plausible_user_ptr(intel)
            && let Some(tree) = read_usize_safe(intel + INTEL_TASK_TREE_PED_OFF)
            && is_plausible_user_ptr(tree)
            && read_usize_safe(tree).is_some_and(|vt| vt.wrapping_sub(base) == tree_vt_rva)
        {
            type ClearPrioFn = unsafe extern "C" fn(*mut u8, u32);
            let clear_prio: ClearPrioFn = unsafe { std::mem::transmute(base + clear_rva) };
            for prio in [1u32, 2u32, 3u32] {
                unsafe { clear_prio(tree as *mut u8, prio) };
            }
        }
    }
    true
}

/// Reads the vtable RVAs (relative to `base`) of all 6 `CTaskTreePed::m_Tasks[0..6]` priority
/// slots for `ped_handle`. Returns `None` if `ped_comp_intelligence` / `vtable_task_tree_ped`
/// are unresolved or the task tree fails vtable verification.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `ped_handle`.
pub unsafe fn read_ped_task_tree_vtables(
    base: usize,
    ext: &ResolvedExtendedSync,
    ped_handle: u32,
) -> Option<[Option<usize>; TASK_TREE_SLOT_COUNT]> {
    let (Some(intel_rva), Some(tree_vt_rva)) =
        (ext.ped_comp_intelligence, ext.vtable_task_tree_ped)
    else {
        return None;
    };
    if !is_plausible_user_ptr(base) || !is_valid_ped_handle(ped_handle) {
        return None;
    }
    type GetCompFn = unsafe extern "C" fn(u32) -> *mut u8;
    let get_intel: GetCompFn = unsafe { std::mem::transmute(base + intel_rva) };
    let intel = unsafe { get_intel(ped_handle) } as usize;
    if !is_plausible_user_ptr(intel) {
        return None;
    }
    let tree = read_usize_safe(intel + INTEL_TASK_TREE_PED_OFF)?;
    if !is_plausible_user_ptr(tree)
        || !read_usize_safe(tree).is_some_and(|vt| vt.wrapping_sub(base) == tree_vt_rva)
    {
        return None;
    }
    let mut out = [None; TASK_TREE_SLOT_COUNT];
    for (slot, dest) in out.iter_mut().enumerate() {
        let task = read_usize_safe(tree + TASK_TREE_TASKS_ARRAY_OFF + slot * 8).unwrap_or(0);
        if is_plausible_user_ptr(task)
            && let Some(vt) = read_usize_safe(task)
            && is_plausible_user_ptr(vt)
        {
            *dest = Some(vt.wrapping_sub(base));
        }
    }
    Some(out)
}

/// Clears a Priority-1 forced-exit task (`CTaskTreePed::m_Tasks[1]`) from a confirmed seated
/// remote driver without touching Priority 0 (ragdoll/death) or Priority 5 (seated driving).
/// Flushes pending `comp1a` events when AOB-resolved so the jack event does not immediately
/// re-queue Priority 1. Returns the cleared Priority-1 task vtable RVA if a clear ran.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `ped_handle`.
pub unsafe fn clear_seated_driver_eject_task(
    base: usize,
    ext: &ResolvedExtendedSync,
    ped_handle: u32,
) -> Option<usize> {
    let slots = unsafe { read_ped_task_tree_vtables(base, ext, ped_handle) }?;
    if !should_clear_seated_driver_eject_task(&slots) {
        return None;
    }
    let (Some(intel_rva), Some(tree_vt_rva), Some(clear_rva)) = (
        ext.ped_comp_intelligence,
        ext.vtable_task_tree_ped,
        ext.clear_task_at_priority,
    ) else {
        return None;
    };
    type GetCompFn = unsafe extern "C" fn(u32) -> *mut u8;
    type ClearPrioFn = unsafe extern "C" fn(*mut u8, u32);
    type FlushFn = unsafe extern "C" fn(*mut u8);

    let get_intel: GetCompFn = unsafe { std::mem::transmute(base + intel_rva) };
    let intel = unsafe { get_intel(ped_handle) } as usize;
    if !is_plausible_user_ptr(intel) {
        return None;
    }
    let tree = read_usize_safe(intel + INTEL_TASK_TREE_PED_OFF)?;
    if !is_plausible_user_ptr(tree)
        || !read_usize_safe(tree).is_some_and(|vt| vt.wrapping_sub(base) == tree_vt_rva)
    {
        return None;
    }
    if let (Some(ev_group_rva), Some(flush_rva)) = (ext.ped_comp_event_group, ext.flush_all_events)
    {
        let get_comp1a: GetCompFn = unsafe { std::mem::transmute(base + ev_group_rva) };
        let comp1a = unsafe { get_comp1a(ped_handle) };
        if is_plausible_user_ptr(comp1a as usize) {
            let flush: FlushFn = unsafe { std::mem::transmute(base + flush_rva) };
            unsafe { flush(comp1a) };
        }
    }
    let clear_prio: ClearPrioFn = unsafe { std::mem::transmute(base + clear_rva) };
    unsafe { clear_prio(tree as *mut u8, 1) };
    slots[1]
}

/// Returns `true` when `ped_handle` has an active Priority 0 (`PhysicalResponse` / ragdoll) or
/// Priority 1 (`EventResponseTemp` / melee hit flinch) task via AOB-resolved `CTaskTreePed`.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `ped_handle`.
pub(crate) unsafe fn has_active_hit_reaction_or_ragdoll(
    base: usize,
    ext: &ResolvedExtendedSync,
    ped_handle: u32,
) -> bool {
    let (Some(intel_rva), Some(tree_vt_rva)) =
        (ext.ped_comp_intelligence, ext.vtable_task_tree_ped)
    else {
        return false;
    };
    if !is_plausible_user_ptr(base) || !is_valid_ped_handle(ped_handle) {
        return false;
    }
    type GetCompFn = unsafe extern "C" fn(u32) -> *mut u8;
    let get_intel: GetCompFn = unsafe { std::mem::transmute(base + intel_rva) };
    let intel = unsafe { get_intel(ped_handle) } as usize;
    if !is_plausible_user_ptr(intel) {
        return false;
    }
    let Some(tree) = read_usize_safe(intel + INTEL_TASK_TREE_PED_OFF) else {
        return false;
    };
    if !is_plausible_user_ptr(tree)
        || !read_usize_safe(tree).is_some_and(|vt| vt.wrapping_sub(base) == tree_vt_rva)
    {
        return false;
    }
    let prio0 = read_usize_safe(tree + TASK_TREE_TASKS_ARRAY_OFF).unwrap_or(0);
    let prio1 = read_usize_safe(tree + TASK_TREE_TASKS_ARRAY_OFF + 8).unwrap_or(0);
    is_plausible_user_ptr(prio0) || is_plausible_user_ptr(prio1)
}

/// Reads a remote car's physical component, rigid body, level state, and collider pointer.
///
/// # Safety
/// Script thread; `cv.physical_comp_by_id` is the verified lookup of the running image.
pub(crate) unsafe fn read_car_body(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    handle: u32,
) -> Option<CarBody> {
    let rva = cv.physical_comp_by_id?;
    type CompFn = unsafe extern "C" fn(u32) -> usize;
    let lookup: CompFn = unsafe { std::mem::transmute(base + rva) };
    let comp = unsafe { lookup(handle) };
    if !is_plausible_user_ptr(comp) {
        return None;
    }
    let inst = read_usize_safe(comp + 8)? & !0xF;
    if !is_plausible_user_ptr(inst) {
        return None;
    }
    let body = read_usize_safe(inst + 0x38)?;
    if !is_plausible_user_ptr(body) {
        return None;
    }
    Some(CarBody {
        comp,
        body,
        state: read_u8_safe(body + CAR_BODY_STATE_OFF)?,
        collider: read_usize_safe(body + CAR_BODY_COLLIDER_OFF).unwrap_or(0),
    })
}

/// The velocity an awake body's collider holds.
pub(crate) fn collider_velocity(collider: usize) -> Option<[f32; 3]> {
    if !is_plausible_user_ptr(collider) || !is_readable_range(collider + CAR_COLLIDER_VEL_OFF, 12) {
        return None;
    }
    // SAFETY: 12 bytes checked readable just above.
    Some(unsafe { std::ptr::read_unaligned((collider + CAR_COLLIDER_VEL_OFF) as *const [f32; 3]) })
}

/// Takes props and plants out of a remote car body's own collision filter, so an awake copy
/// cannot knock palms and poles over. Returns the include flags before, when the body is found.
/// The model's shared filter (`[body+8]`) is left alone.
///
/// # Safety
/// Script thread; `cv.physical_comp_by_id` is the verified lookup of the running image.
pub(crate) unsafe fn trim_remote_car_filter(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    handle: u32,
) -> Option<u32> {
    let body = unsafe { read_car_body(base, cv, handle) }?.body;
    let at = body + CAR_BODY_INCLUDE_FLAGS_OFF;
    if !is_readable_range(at, 4) || !is_writable_range(at, 4) {
        return None;
    }
    // SAFETY: 4 bytes of the live body, checked readable and writable just above.
    let before = unsafe { (at as *const u32).read_volatile() };
    if before & REMOTE_CAR_SKIP_INCLUDE != 0 {
        // SAFETY: same field as the read above.
        unsafe { (at as *mut u32).write_volatile(before & !REMOTE_CAR_SKIP_INCLUDE) };
    }
    Some(before)
}

/// Wakes a remote car's body the way the engine does before a velocity change
/// (`phys_activate_get_collider`), and only when it is awake sets its velocity and spin through
/// the setters behind the velocity natives: a velocity given to a sleeping body is dropped.
///
/// # Safety
/// Script thread, live remote car, verified RVAs.
pub(crate) unsafe fn wake_and_feed_car(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    handle: u32,
    vel: [f32; 3],
    ang_vel: [f32; 3],
) -> (CarFeed, Option<CarBody>) {
    let (Some(wake), Some(reason), Some(set_vel), Some(set_spin)) = (
        cv.phys_activate_get_collider,
        cv.phys_activate_reason_default,
        cv.physical_set_velocity,
        cv.physical_set_angular_velocity,
    ) else {
        return (CarFeed::NoBody, None);
    };
    let Some(before) = (unsafe { read_car_body(base, cv, handle) }) else {
        return (CarFeed::NoBody, None);
    };
    type WakeFn = unsafe extern "C" fn(usize, usize) -> usize;
    let wake: WakeFn = unsafe { std::mem::transmute(base + wake) };
    let collider = unsafe { wake(before.body, base + reason) };
    if !is_plausible_user_ptr(collider) {
        return (CarFeed::Refused, Some(before));
    }
    type SetVecFn = unsafe extern "C" fn(usize, *const Vec4Aligned);
    let v = Vec4Aligned([
        sanitize_f32(vel[0]),
        sanitize_f32(vel[1]),
        sanitize_f32(vel[2]),
        0.0,
    ]);
    let w = Vec4Aligned([
        sanitize_f32(ang_vel[0]),
        sanitize_f32(ang_vel[1]),
        sanitize_f32(ang_vel[2]),
        0.0,
    ]);
    unsafe {
        let f: SetVecFn = std::mem::transmute(base + set_vel);
        f(before.comp, &v);
        let g: SetVecFn = std::mem::transmute(base + set_spin);
        g(before.comp, &w);
    }
    (CarFeed::Fed, Some(before))
}

/// `car_physics = wake` for one moving remote car this frame, decoupled from `RemoteVehicle` via
/// explicit state references and `apply_damage_proof` callback.
///
/// # Safety
/// Script thread, live remote car, verified RVAs.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn drive_car_physics_guarded(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    vid: NetEntityId,
    handle: u32,
    damage_proof: &mut CarProtection,
    physics_fed_at: &mut Option<Instant>,
    physics_checked: &mut bool,
    vel: [f32; 3],
    ang_vel: [f32; 3],
    now: Instant,
    apply_damage_proof: impl FnOnce() -> bool,
) -> CarFeed {
    if *damage_proof == CarProtection::Unchecked {
        // The current health setter rejects vehicles. Keep the interpolated
        // pose instead of waking a copy that can take damage on this client.
        let applied = apply_damage_proof();
        *damage_proof = if applied {
            CarProtection::Applied
        } else {
            CarProtection::Refused
        };
        crate::diag_log::log(
            "car_damage_proof",
            &format!("vid={} on={applied} wake={:?}", vid.0, *damage_proof),
        );
    }
    if *damage_proof != CarProtection::Applied {
        return CarFeed::Refused;
    }
    let (feed, before) = unsafe { wake_and_feed_car(base, cv, handle, vel, ang_vel) };
    // Every frame: the engine may rebuild the filter when the body changes level state.
    let include_before = unsafe { trim_remote_car_filter(base, cv, handle) };
    match *physics_fed_at {
        None if feed != CarFeed::NoBody => {
            *physics_fed_at = Some(now);
            crate::diag_log::log(
                "car_physics_wake",
                &format!(
                    "vid={} state_before={} collider_before=0x{:X} include_before={} result={:?} vel=[{:.1},{:.1},{:.1}]",
                    vid.0,
                    before.map_or(0, |b| b.state),
                    before.map_or(0, |b| b.collider),
                    include_before.map_or_else(|| "?".to_owned(), |f| format!("0x{f:08X}")),
                    feed,
                    vel[0],
                    vel[1],
                    vel[2],
                ),
            );
        }
        Some(t)
            if !*physics_checked && now.saturating_duration_since(t) >= Duration::from_secs(1) =>
        {
            *physics_checked = true;
            let after = unsafe { read_car_body(base, cv, handle) };
            let body_vel = after.and_then(|b| collider_velocity(b.collider));
            crate::diag_log::log(
                "car_physics_check",
                &format!(
                    "vid={} state={} collider=0x{:X} vel_net=[{:.1},{:.1},{:.1}] vel_body={} last={:?}",
                    vid.0,
                    after.map_or(0, |b| b.state),
                    after.map_or(0, |b| b.collider),
                    vel[0],
                    vel[1],
                    vel[2],
                    body_vel.map_or_else(
                        || "none".to_owned(),
                        |r| format!("[{:.1},{:.1},{:.1}]", r[0], r[1], r[2])
                    ),
                    feed,
                ),
            );
        }
        _ => {}
    }
    feed
}

// ===========================================================================
// Focused Unit Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::any::TypeId;
    use std::sync::atomic::{AtomicPtr, AtomicU8, AtomicUsize};

    use super::super::local_state::{
        Comp46InteractionState, ENTITY_TYPE_PED, ENTITY_TYPE_VEHICLE, PED_IN_VEHICLE_BIT,
    };
    use super::super::vehicle_seats::{HANDLE_INDEX_MASK, seat_entry_of_handle};

    const PED: usize = 0x10_0000;
    const COMP47: usize = 0x20_0000;
    const VEH: usize = 0x30_0000;
    const DRIVER_PED: usize = 0x40_0000;

    #[test]
    fn typed_snapshot_prevents_comp46_fallback_pollution_and_fails_closed_on_unknown() {
        assert_ne!(
            TypeId::of::<Comp47SeatState>(),
            TypeId::of::<Comp46InteractionState>()
        );
        let t0 = Instant::now();
        let mut redirect = PassengerRedirectState::default();

        // Tick 0: seated in VEH via comp47.
        let seated = LocalVehicleSnapshot::new(
            Comp47SeatState::classify(COMP47, PED as u64, PED, PED_IN_VEHICLE_BIT, VEH as u64),
            Comp46InteractionState::empty(),
        );
        assert_eq!(redirect.observe_snapshot(PED, 0x0006_0001, seated, t0), None);

        // Tick 1: transient Comp47SeatState::Unknown must fail closed WITHOUT mutating
        // `prev_local_veh_ptr` or arming the 1200 ms voluntary-exit cooldown.
        let unknown = LocalVehicleSnapshot::new(
            Comp47SeatState::Unknown,
            Comp46InteractionState::classify(1, DRIVER_PED as u64, Some(ENTITY_TYPE_PED)),
        );
        assert_eq!(
            redirect.observe_snapshot(PED, 0x0006_0001, unknown, t0 + Duration::from_millis(16)),
            None
        );
        assert!(redirect.can_redirect_vehicle(VEH, t0 + Duration::from_millis(16)));

        // Tick 2: on foot approaching VEH via comp46 (regression for world_sync.rs:5327).
        let approach_veh = LocalVehicleSnapshot::new(
            Comp47SeatState::OnFoot,
            Comp46InteractionState::classify(1, VEH as u64, Some(ENTITY_TYPE_VEHICLE)),
        );
        let mut deferral = ContendedSeatDeferral::default();
        assert!(deferral.should_defer_for_snapshot(
            0,
            &approach_veh,
            VEH,
            DRIVER_PED,
            t0 + Duration::from_millis(50)
        ));
        // Passenger seat 1 is never deferred.
        assert!(!deferral.should_defer_for_snapshot(
            1,
            &approach_veh,
            VEH,
            DRIVER_PED,
            t0 + Duration::from_millis(50)
        ));

        // After exit cooldown expires, an on-foot rising edge onto DRIVER_PED fires cleanly.
        let t_after_cd = t0 + PASSENGER_REDIRECT_COOLDOWN + Duration::from_millis(100);
        let _ = redirect.observe_snapshot(PED, 0x0006_0001, approach_veh, t_after_cd);
        let target_driver = LocalVehicleSnapshot::new(
            Comp47SeatState::OnFoot,
            Comp46InteractionState::classify(1, DRIVER_PED as u64, Some(ENTITY_TYPE_PED)),
        );
        let rising = redirect.observe_snapshot(
            PED,
            0x0006_0001,
            target_driver,
            t_after_cd + Duration::from_millis(16),
        );
        assert_eq!(rising.map(Comp46TargetPtr::as_raw), Some(DRIVER_PED));
    }

    #[test]
    fn plan_passenger_redirect_enforces_all_eight_gates_and_54d91dc_non_zero_driver_slot() {
        let t0 = Instant::now();
        let vid = NetEntityId(42);
        let driver_pid = PlayerId(7);
        let driver_h = PED_HANDLE_TYPE_PED | 0x11;
        let local_h = PED_HANDLE_TYPE_PED | 0x22;
        let pass1_h = PED_HANDLE_TYPE_PED | 0x33;

        // Non-zero 54d91dc driver slot (`driver_entry = Some(2)`): seat 0 -> slot 2, seat 1 -> slot 3.
        let mut seats = [HANDLE_INDEX_MASK; VEH_SEAT_COUNT];
        seats[2] = seat_entry_of_handle(driver_h);

        let driver_state = PlayerState {
            flags: player_flags::IN_VEHICLE,
            veh_net_id: vid,
            seat_idx: 0,
            ..Default::default()
        };
        let remote_players = [(driver_pid, driver_state)];
        let idle_tasks = [None; TASK_TREE_SLOT_COUNT];
        let mut redirect = PassengerRedirectState::default();
        let mut fence = SeatChangeFence::default();
        let world = PassengerRedirectWorldGate::default();

        let base_cand = PassengerRedirectCandidate {
            local_ped: PED,
            local_handle: local_h,
            driver_pid,
            driver_ped: DRIVER_PED,
            driver_handle: driver_h,
            vid,
            veh_ptr: VEH,
            veh_flags: 0,
            bag_locked: None,
            seats: &seats,
            driver_entry: Some(2),
            remote_players: &remote_players,
            veh_seat_occupants: &[],
            local_tasks: Some(&idle_tasks),
            dead_or_downed: false,
            is_aiming: false,
        };

        // Clean unlocked 4-seater with driver in raw slot 2 -> selects front passenger seat 1.
        assert_eq!(
            plan_passenger_redirect(&redirect, &fence, world, &base_cand, t0),
            Some(1)
        );

        // An authoritative unlock must clear a stale locked visual or snapshot bit.
        assert_eq!(
            plan_passenger_redirect(
                &redirect,
                &fence,
                world,
                &PassengerRedirectCandidate {
                    veh_flags: vehicle_flags::LOCKED,
                    bag_locked: Some(false),
                    ..base_cand
                },
                t0
            ),
            Some(1)
        );

        // Entering a different seat in the right car cannot arm the success cooldown.
        let after = PedSeatState::InVehicle { veh: VEH, comp: 0x1000 };
        let mut landed = seats;
        landed[3] = seat_entry_of_handle(local_h);
        assert!(base_cand.confirmed_entry(after, 1, Some(&landed)));
        assert!(!base_cand.confirmed_entry(after, 2, Some(&landed)));
        assert!(!base_cand.confirmed_entry(after, 1, None));
        assert!(!base_cand.confirmed_entry(after, 1, Some(&seats)));
        landed[2] = HANDLE_INDEX_MASK;
        assert!(!base_cand.confirmed_entry(after, 1, Some(&landed)));

        // Front passenger occupied (raw slot 3 = driver_slot + 1) -> skips to rear seat 2.
        let mut seats_front_taken = seats;
        seats_front_taken[3] = seat_entry_of_handle(pass1_h);
        assert_eq!(
            plan_passenger_redirect(
                &redirect,
                &fence,
                world,
                &PassengerRedirectCandidate {
                    seats: &seats_front_taken,
                    ..base_cand
                },
                t0
            ),
            Some(2)
        );

        // Server-held occupant list claims seats 1 and 2 -> picks seat 3.
        let held_1_2 = [(1, PlayerId(8)), (2, PlayerId(9))];
        assert_eq!(
            plan_passenger_redirect(
                &redirect,
                &fence,
                world,
                &PassengerRedirectCandidate {
                    veh_seat_occupants: &held_1_2,
                    ..base_cand
                },
                t0
            ),
            Some(3)
        );

        // Gate 1 (paused), Gate 3 (aiming), Gate 4 (slot 1 combat task), Gate 7 (locked flag/bag).
        let paused_world = PassengerRedirectWorldGate {
            game_paused: true,
            ..world
        };
        assert_eq!(
            plan_passenger_redirect(&redirect, &fence, paused_world, &base_cand, t0),
            None
        );
        assert_eq!(
            plan_passenger_redirect(
                &redirect,
                &fence,
                world,
                &PassengerRedirectCandidate {
                    is_aiming: true,
                    ..base_cand
                },
                t0
            ),
            None
        );
        let mut busy_tasks = idle_tasks;
        busy_tasks[1] = Some(0x1234);
        assert_eq!(
            plan_passenger_redirect(
                &redirect,
                &fence,
                world,
                &PassengerRedirectCandidate {
                    local_tasks: Some(&busy_tasks),
                    ..base_cand
                },
                t0
            ),
            None
        );
        assert_eq!(
            plan_passenger_redirect(
                &redirect,
                &fence,
                world,
                &PassengerRedirectCandidate {
                    veh_flags: vehicle_flags::LOCKED,
                    ..base_cand
                },
                t0
            ),
            None
        );
        assert_eq!(
            plan_passenger_redirect(
                &redirect,
                &fence,
                world,
                &PassengerRedirectCandidate {
                    bag_locked: Some(true),
                    ..base_cand
                },
                t0
            ),
            None
        );

        // Gate 6: active seat fence or redirect cooldown blocks.
        fence.record(DRIVER_PED, VEH, 1, t0);
        assert_eq!(
            plan_passenger_redirect(&redirect, &fence, world, &base_cand, t0),
            None
        );
        fence.clear();
        redirect.record_redirect(VEH, t0);
        assert_eq!(
            plan_passenger_redirect(
                &redirect,
                &fence,
                world,
                &base_cand,
                t0 + Duration::from_millis(200)
            ),
            None
        );
    }

    #[test]
    fn configure_remote_ped_combat_ai_clears_only_priorities_1_to_3_never_0_or_5_and_sets_exempt_bit()
    {
        static COMP1A_PTR: AtomicPtr<u8> = AtomicPtr::new(std::ptr::null_mut());
        static INTEL_PTR: AtomicPtr<u8> = AtomicPtr::new(std::ptr::null_mut());
        static BLOCKING_VAL: AtomicU8 = AtomicU8::new(0);
        static FLUSH_COUNT: AtomicUsize = AtomicUsize::new(0);
        static CLEAR_MASK: AtomicUsize = AtomicUsize::new(0);
        static CLEAR_COUNT: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "C" fn mock_get_comp1a(_h: u32) -> *mut u8 {
            COMP1A_PTR.load(Ordering::Relaxed)
        }
        unsafe extern "C" fn mock_get_intel(_h: u32) -> *mut u8 {
            INTEL_PTR.load(Ordering::Relaxed)
        }
        unsafe extern "C" fn mock_set_blocking(_comp1a: *mut u8, val: u8) {
            BLOCKING_VAL.store(val, Ordering::Relaxed);
        }
        unsafe extern "C" fn mock_flush(_comp1a: *mut u8) {
            FLUSH_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe extern "C" fn mock_clear_prio(_tree: *mut u8, prio: u32) {
            CLEAR_COUNT.fetch_add(1, Ordering::Relaxed);
            if prio < 16 {
                CLEAR_MASK.fetch_or(1usize << prio, Ordering::Relaxed);
            }
        }

        let base = [
            mock_get_comp1a as *const () as usize,
            mock_get_intel as *const () as usize,
            mock_set_blocking as *const () as usize,
            mock_flush as *const () as usize,
            mock_clear_prio as *const () as usize,
        ]
        .into_iter()
        .min()
        .unwrap();

        let mut comp1a = vec![0u8; EVENT_GROUP_COMBAT_REACTION_EXEMPT_OFF + 16];
        let mut tree = [0usize; 12];
        tree[0] = base.wrapping_add(0x4321);
        let mut intel = vec![0u8; INTEL_TASK_TREE_PED_OFF + 16];
        intel[INTEL_TASK_TREE_PED_OFF..INTEL_TASK_TREE_PED_OFF + 8]
            .copy_from_slice(&(tree.as_ptr() as usize).to_ne_bytes());

        COMP1A_PTR.store(comp1a.as_mut_ptr(), Ordering::Relaxed);
        INTEL_PTR.store(intel.as_mut_ptr(), Ordering::Relaxed);
        BLOCKING_VAL.store(0, Ordering::Relaxed);
        FLUSH_COUNT.store(0, Ordering::Relaxed);
        CLEAR_MASK.store(0, Ordering::Relaxed);
        CLEAR_COUNT.store(0, Ordering::Relaxed);

        let ext = ResolvedExtendedSync {
            ped_comp_event_group: Some(mock_get_comp1a as *const () as usize - base),
            set_blocking_non_temp_events: Some(mock_set_blocking as *const () as usize - base),
            flush_all_events: Some(mock_flush as *const () as usize - base),
            ped_comp_intelligence: Some(mock_get_intel as *const () as usize - base),
            vtable_task_tree_ped: Some(0x4321),
            clear_task_at_priority: Some(mock_clear_prio as *const () as usize - base),
            ..Default::default()
        };

        let ped_h = PED_HANDLE_TYPE_PED | 0x07;
        assert!(unsafe { configure_remote_ped_combat_ai(base, &ext, ped_h) });
        assert_eq!(BLOCKING_VAL.load(Ordering::Relaxed), 1);
        assert_eq!(
            comp1a[EVENT_GROUP_COMBAT_REACTION_EXEMPT_OFF] & EVENT_GROUP_COMBAT_REACTION_EXEMPT_BIT,
            EVENT_GROUP_COMBAT_REACTION_EXEMPT_BIT
        );
        assert_eq!(FLUSH_COUNT.load(Ordering::Relaxed), 1);
        assert_eq!(CLEAR_COUNT.load(Ordering::Relaxed), 3);
        // Strictly bits 1, 2, 3 — NEVER priority 0 (ragdoll/death) or priority 5 (driving).
        assert_eq!(CLEAR_MASK.load(Ordering::Relaxed), (1 << 1) | (1 << 2) | (1 << 3));
    }

    #[test]
    fn car_physics_mode_defaults_to_off_and_guarded_wake_caches_refusal() {
        let mut bags = StateBagStore::new();
        assert_eq!(car_physics_mode(&bags), CarPhysicsMode::Off);
        bags.apply_authoritative_if_changed(
            BagTarget::Global,
            "__convar:car_physics",
            BagValue::Str("wake".to_owned()),
            true,
        );
        assert_eq!(car_physics_mode(&bags), CarPhysicsMode::Wake);
        bags.apply_authoritative_if_changed(
            BagTarget::Global,
            "__convar:car_physics",
            BagValue::Str("off".to_owned()),
            true,
        );
        assert_eq!(car_physics_mode(&bags), CarPhysicsMode::Off);

        // Guarded wake tries `apply_damage_proof` at most once and caches `Refused` permanently.
        let cv = ResolvedCombatVehicleSync::default();
        let mut proof = CarProtection::Unchecked;
        let mut fed_at = None;
        let mut checked = false;
        let mut attempts = 0usize;
        let now = Instant::now();

        let r1 = unsafe {
            drive_car_physics_guarded(
                0x1000_0000,
                &cv,
                NetEntityId(10),
                0x0002_0001,
                &mut proof,
                &mut fed_at,
                &mut checked,
                [10.0, 0.0, 0.0],
                [0.0; 3],
                now,
                || {
                    attempts += 1;
                    false
                },
            )
        };
        assert_eq!(r1, CarFeed::Refused);
        assert_eq!(proof, CarProtection::Refused);
        assert_eq!(attempts, 1);

        let r2 = unsafe {
            drive_car_physics_guarded(
                0x1000_0000,
                &cv,
                NetEntityId(10),
                0x0002_0001,
                &mut proof,
                &mut fed_at,
                &mut checked,
                [10.0, 0.0, 0.0],
                [0.0; 3],
                now + Duration::from_millis(50),
                || {
                    attempts += 1;
                    true
                },
            )
        };
        assert_eq!(r2, CarFeed::Refused);
        assert_eq!(attempts, 1);
    }

    #[test]
    fn trim_remote_car_filter_strips_only_prop_and_plant_bits() {
        static COMP_ADDR: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "C" fn mock_phys_comp(_h: u32) -> usize {
            COMP_ADDR.load(Ordering::Relaxed)
        }

        let base = mock_phys_comp as *const () as usize;
        let mut body = vec![0u8; CAR_BODY_STATE_OFF + 16];
        let shared_filter_sentinel = 0xDEAD_BEEF_CAFE_BABEu64;
        body[8..16].copy_from_slice(&shared_filter_sentinel.to_ne_bytes());
        let initial_flags = 0xFFFF_FFFFu32;
        body[CAR_BODY_INCLUDE_FLAGS_OFF..CAR_BODY_INCLUDE_FLAGS_OFF + 4]
            .copy_from_slice(&initial_flags.to_ne_bytes());
        body[CAR_BODY_STATE_OFF] = 1;

        #[repr(C, align(16))]
        struct AlignedInst([usize; 16]);
        let mut inst = AlignedInst([0usize; 16]);
        inst.0[0x38 / std::mem::size_of::<usize>()] = body.as_mut_ptr() as usize;

        let mut comp = [0usize; 4];
        comp[1] = (&inst as *const AlignedInst as usize) | 0x3; // low tag bits stripped by `& !0xF`
        COMP_ADDR.store(comp.as_mut_ptr() as usize, Ordering::Relaxed);

        let cv = ResolvedCombatVehicleSync {
            physical_comp_by_id: Some(0),
            ..Default::default()
        };

        let before = unsafe { trim_remote_car_filter(base, &cv, 0x0002_0001) };
        assert_eq!(before, Some(initial_flags));

        let after = u32::from_ne_bytes(
            body[CAR_BODY_INCLUDE_FLAGS_OFF..CAR_BODY_INCLUDE_FLAGS_OFF + 4]
                .try_into()
                .unwrap(),
        );
        assert_eq!(after, initial_flags & !REMOTE_CAR_SKIP_INCLUDE);
        assert_eq!(after & (1 << 13), 0);
        assert_eq!(after & (1 << 19), 0);
        assert_eq!(after & (1 << 26), 0);
        // Shared model filter at [body + 8] must remain untouched.
        assert_eq!(
            u64::from_ne_bytes(body[8..16].try_into().unwrap()),
            shared_filter_sentinel
        );
    }

    #[test]
    fn ambient_vehicle_spawn_guard_is_scoped_and_restores_block_on_drop() {
        struct ResetBlock;
        impl Drop for ResetBlock {
            fn drop(&mut self) {
                set_block_ambient_vehicles(false);
            }
        }
        let _reset = ResetBlock;

        set_block_ambient_vehicles(false);
        assert!(!should_block_ambient_vehicle_spawn());

        set_block_ambient_vehicles(true);
        assert!(should_block_ambient_vehicle_spawn());

        {
            let _guard = MpVehSpawnGuard::enter();
            assert!(!should_block_ambient_vehicle_spawn());
        }
        // Dropping MpVehSpawnGuard restores blocking immediately.
        assert!(should_block_ambient_vehicle_spawn());
    }

    #[test]
    fn wardrobe_wake_eligibility_blocks_every_unsafe_state_and_allows_clean_idle() {
        assert_eq!(decode_wardrobe_remote_player_id(0), None);
        assert_eq!(decode_wardrobe_remote_player_id(u64::from(u16::MAX) + 1), None);
        assert_eq!(decode_wardrobe_remote_player_id(7), Some(PlayerId(7)));

        let clean = WardrobeWakeEligibility {
            pid_valid: true,
            ped_ptr_matches: true,
            missing_comps_zero: true,
            downed: false,
            waiting_for_car: false,
            seated_veh_some: false,
            seat_try_some: false,
            exit_retry_some: false,
            seat_fence_holds: false,
            emote_active: false,
            height_jumping: false,
            loco_active_move_task: false,
            loco_gait_idle: true,
            loco_settling_xy_some: false,
            entity_valid: true,
        };
        assert!(should_wake_ped_after_wardrobe_equip(&clean));

        let mut cases: Vec<(&str, WardrobeWakeEligibility)> = Vec::new();
        let mut push_flip = |name: &'static str, f: fn(&mut WardrobeWakeEligibility)| {
            let mut c = clean;
            f(&mut c);
            cases.push((name, c));
        };
        push_flip("pid_valid", |c| c.pid_valid = false);
        push_flip("ped_ptr_matches", |c| c.ped_ptr_matches = false);
        push_flip("missing_comps_zero", |c| c.missing_comps_zero = false);
        push_flip("downed", |c| c.downed = true);
        push_flip("waiting_for_car", |c| c.waiting_for_car = true);
        push_flip("seated_veh_some", |c| c.seated_veh_some = true);
        push_flip("seat_try_some", |c| c.seat_try_some = true);
        push_flip("exit_retry_some", |c| c.exit_retry_some = true);
        push_flip("seat_fence_holds", |c| c.seat_fence_holds = true);
        push_flip("emote_active", |c| c.emote_active = true);
        push_flip("height_jumping", |c| c.height_jumping = true);
        push_flip("loco_active_move_task", |c| c.loco_active_move_task = true);
        push_flip("loco_gait_idle", |c| c.loco_gait_idle = false);
        push_flip("loco_settling_xy_some", |c| c.loco_settling_xy_some = true);
        push_flip("entity_valid", |c| c.entity_valid = false);

        assert_eq!(cases.len(), 15);
        for (field, case) in cases {
            assert!(
                !should_wake_ped_after_wardrobe_equip(&case),
                "expected wake blocked when `{field}` fails"
            );
        }
    }

    #[test]
    fn near_vehicle_physics_drive_enforces_parked_and_blocked_hysteresis_and_yaw_steering() {
        let t0 = Instant::now();
        let mut drv = NearVehicleDriveState::default();

        // 1. Beyond 60 m near-tier radius -> OutOfNearTier.
        assert_eq!(
            drv.compute(NearVehicleDriveInput {
                cur_pos: [0.0, 0.0, 0.0],
                target_pos: [1.0, 0.0, 0.0],
                cur_heading: 0.0,
                target_heading: 0.0,
                target_vel: [10.0, 0.0, 0.0],
                dist_to_local_m: 65.0,
                now: t0,
            }),
            NearVehicleDriveCmd::OutOfNearTier
        );

        // 2. Active moving drive inside 60 m: first frame requests engine-on + handbrake-off,
        //    drives velocity + gap closure, and steers purely by angular velocity (`herr < 0.6`).
        let cmd1 = drv.compute(NearVehicleDriveInput {
            cur_pos: [0.0, 0.0, 0.0],
            target_pos: [1.0, 0.0, 0.0],
            cur_heading: 0.0,
            target_heading: 0.2,
            target_vel: [12.0, 0.0, 0.0],
            dist_to_local_m: 25.0,
            now: t0,
        });
        match cmd1 {
            NearVehicleDriveCmd::Drive {
                ensure_engine_on_handbrake_off,
                lin_vel,
                ang_vel_z,
                fallback_heading,
            } => {
                assert!(ensure_engine_on_handbrake_off);
                assert!((lin_vel[0] - 14.0).abs() < 1e-4);
                assert!(ang_vel_z.is_some_and(|w| w > 0.5 && w <= CAR_DRIVE_YAW_MAX_RAD_S));
                assert!(fallback_heading.is_none());
            }
            other => panic!("expected Drive, got {other:?}"),
        }

        // Second drive frame does not re-trigger one-shot engine-on/handbrake-off.
        let cmd2 = drv.compute(NearVehicleDriveInput {
            cur_pos: [0.5, 0.0, 0.0],
            target_pos: [1.5, 0.0, 0.0],
            cur_heading: 0.1,
            target_heading: 0.2,
            target_vel: [12.0, 0.0, 0.0],
            dist_to_local_m: 25.0,
            now: t0 + Duration::from_millis(50),
        });
        assert!(matches!(
            cmd2,
            NearVehicleDriveCmd::Drive {
                ensure_engine_on_handbrake_off: false,
                ..
            }
        ));

        // 3. Parked car within 1.5 m rests cleanly (never spins tires / wiggles).
        assert_eq!(
            drv.compute(NearVehicleDriveInput {
                cur_pos: [0.0, 0.0, 0.0],
                target_pos: [1.1, 0.0, 0.0],
                cur_heading: 0.0,
                target_heading: 0.05,
                target_vel: [0.0, 0.0, 0.0],
                dist_to_local_m: 10.0,
                now: t0 + Duration::from_millis(100),
            }),
            NearVehicleDriveCmd::Rest {
                blocked: false,
                settled: false
            }
        );

        // 4. Parked car 3.0 m away creeps gently (<= 2 m/s), then rests as `blocked = true`
        //    after 1.5 s without making >= 0.1 m progress!
        let t_blk = t0 + Duration::from_millis(200);
        let creep = drv.compute(NearVehicleDriveInput {
            cur_pos: [0.0, 0.0, 0.0],
            target_pos: [3.0, 0.0, 0.0],
            cur_heading: 0.0,
            target_heading: 0.0,
            target_vel: [0.0, 0.0, 0.0],
            dist_to_local_m: 10.0,
            now: t_blk,
        });
        match creep {
            NearVehicleDriveCmd::Drive { lin_vel, .. } => {
                let spd = (lin_vel[0] * lin_vel[0] + lin_vel[1] * lin_vel[1]).sqrt();
                assert!(spd <= CAR_PARKED_CREEP_MAX_MPS + 1e-4);
            }
            other => panic!("expected capped creep Drive before 1.5s, got {other:?}"),
        }
        assert_eq!(
            drv.compute(NearVehicleDriveInput {
                cur_pos: [0.0, 0.0, 0.0],
                target_pos: [3.0, 0.0, 0.0],
                cur_heading: 0.0,
                target_heading: 0.0,
                target_vel: [0.0, 0.0, 0.0],
                dist_to_local_m: 10.0,
                now: t_blk + CAR_PARKED_BLOCKED_HOLD,
            }),
            NearVehicleDriveCmd::Rest {
                blocked: true,
                settled: false
            }
        );
        assert!(drv.blocked_ticks() >= 1);

        // 5. Error > 20 m emits Warp cleanly.
        assert!(matches!(
            drv.compute(NearVehicleDriveInput {
                cur_pos: [0.0, 0.0, 0.0],
                target_pos: [25.0, 0.0, 0.0],
                cur_heading: 0.0,
                target_heading: 1.0,
                target_vel: [0.0, 0.0, 0.0],
                dist_to_local_m: 30.0,
                now: t_blk + Duration::from_secs(2),
            }),
            NearVehicleDriveCmd::Warp { .. }
        ));
    }

    #[test]
    fn remote_ped_pvp_plan_uses_civmale_and_disables_ragdoll_while_alive() {
        let pvp_alive = plan_remote_ped_pvp(true, false);
        assert_eq!(pvp_alive.relationship_group, REL_GROUP_CIVMALE_HASH);
        assert!(pvp_alive.can_be_damaged);
        assert!(!pvp_alive.invincible);
        assert!(!pvp_alive.can_ragdoll);

        let pvp_downed = plan_remote_ped_pvp(true, true);
        assert_eq!(pvp_downed.relationship_group, REL_GROUP_CIVMALE_HASH);
        assert!(!pvp_downed.can_be_damaged);
        assert!(pvp_downed.invincible);
        assert!(pvp_downed.can_ragdoll);

        let safe_alive = plan_remote_ped_pvp(false, false);
        assert_eq!(safe_alive.relationship_group, REL_GROUP_NO_RELATIONSHIP_HASH);
        assert!(!safe_alive.can_be_damaged);
        assert!(safe_alive.invincible);
        assert!(!safe_alive.can_ragdoll);
    }
}

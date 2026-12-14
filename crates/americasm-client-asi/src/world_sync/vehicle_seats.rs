//! Pure-Rust vehicle seat occupancy, warp retries, seat-change fences, yield state machine,
//! and `54d91dc` 8-byte aligned seat table helpers.
//!
//! Depends ONLY on [`super::local_state`] (strictly acyclic DAG; zero `unsafe`, zero FFI,
//! zero upward dependency on `RemoteVehicle`, `StandaloneWorldSync`, or `sp_suppression`).

use std::time::{Duration, Instant};

use americasm_proto::{NetEntityId, PlayerId, PlayerState, player_flags};

use super::local_state::PedSeatState;

/// Highest vehicle seat index supported in protocol snapshots (`0 = driver`, `1..=15 = passengers`).
pub const MAX_VEHICLE_SEAT_IDX: i8 = 15;
/// Highest passenger seat tried when yielding a seat another player holds (`1..=7`).
pub const LOCAL_SEAT_YIELD_MAX_SEAT: i8 = 7;

/// Number of seat entries read from a vehicle's seat component (`0..16`).
pub(crate) const VEH_SEAT_COUNT: usize = 16;
/// Low 17 bits of a RAGE9 entity handle hold its pool index (`0x1_FFFF` = empty seat entry).
pub(crate) const HANDLE_INDEX_MASK: u32 = 0x1_FFFF;
/// Generation shift inside a RAGE9 entity handle.
pub(crate) const HANDLE_GENERATION_SHIFT: u32 = 22;

/// Frames an entity stays alive after an engine seat change on it. The warp-in and the instant
/// warp-out both queue a job that reads the ped and its vehicle about one frame later (the
/// warp-out's is callback 0x2DB4510, queued by 0x78DAA0); deleting either before it ran
/// crashed the client on `bot clear` (null + 0x3c read under 0x1AC4F50).
pub(crate) const SEAT_CHANGE_FENCE_TICKS: u64 = 3;
/// Minimum time for the same, so a slow frame rate still gets the frames.
pub(crate) const SEAT_CHANGE_FENCE: Duration = Duration::from_millis(150);

/// How long a seat conflict lasts before the local player moves: another player's state can lag
/// their exit by a packet or two.
pub(crate) const SEAT_YIELD_AFTER: Duration = Duration::from_millis(300);
/// Wait between two moves while the engine refuses one.
pub(crate) const SEAT_YIELD_RETRY: Duration = Duration::from_millis(500);
/// Free seats tried before the local player is taken out of the car instead.
pub(crate) const SEAT_YIELD_MAX_ATTEMPTS: u8 = 4;

/// Where a remote ped sits: `(vehicle net id, seat, engine vehicle pointer)`.
pub(crate) type SeatTarget = (NetEntityId, i8, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AvatarDestination {
    OnFoot,
    WaitingForCar,
    Seat(SeatTarget),
}

/// The local player sits in a seat another player holds (see [`local_seat_yield_target`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LocalSeatYield {
    pub veh: usize,
    pub seat: i8,
    /// Free seats tried so far.
    pub attempt: u8,
    pub next_at: Instant,
    /// No free seat was left and the player was taken out of the car.
    pub gave_up: bool,
}

impl LocalSeatYield {
    #[inline]
    pub(crate) fn for_conflict(
        previous: Option<Self>,
        veh: usize,
        seat: i8,
        now: Instant,
    ) -> Self {
        match previous {
            // A successful exit can be followed by a late native reattachment.
            // Re-arm only if a fresh observation still finds the same conflict.
            Some(y) if y.veh == veh && y.seat == seat && (!y.gave_up || now < y.next_at) => y,
            _ => Self {
                veh,
                seat,
                attempt: 0,
                next_at: now + SEAT_YIELD_AFTER,
                gave_up: false,
            },
        }
    }

    #[inline]
    pub(crate) fn is_due(&self, now: Instant) -> bool {
        !self.gave_up && now >= self.next_at
    }

    #[inline]
    pub(crate) fn can_try_more(&self) -> bool {
        self.attempt < SEAT_YIELD_MAX_ATTEMPTS
    }

    #[inline]
    pub(crate) fn schedule_retry(&mut self, now: Instant) {
        self.next_at = now + SEAT_YIELD_RETRY;
    }

    #[inline]
    pub(crate) fn record_attempt(&mut self, now: Instant) {
        self.attempt = self.attempt.saturating_add(1);
        self.next_at = now + SEAT_YIELD_RETRY;
    }

    pub(crate) fn record_exit(&mut self, outcome: UnseatOutcome, now: Instant) {
        if matches!(outcome, UnseatOutcome::OnFoot | UnseatOutcome::Unseated) {
            self.mark_gave_up();
            self.schedule_retry(now);
        } else {
            // Keep the seat suppressed. Give the engine time to finish a pending
            // transition before checking for newly free seats or retrying the exit.
            self.attempt = 0;
            self.next_at = now + Duration::from_secs(2);
        }
    }

    #[inline]
    fn mark_gave_up(&mut self) {
        self.gave_up = true;
    }
}

/// A seat warp the engine has not accepted yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SeatTry {
    pub target: SeatTarget,
    /// Last source and any previous job that could still attach this ped.
    pub attachments: [Option<usize>; 2],
    /// An engine job has been dispatched for this target.
    pub sent: bool,
    /// Unconfirmed attempts so far.
    pub tries: u16,
    pub first_at: Instant,
    pub next_at: Instant,
}

impl SeatTry {
    pub(crate) fn new(target: SeatTarget, now: Instant) -> Self {
        Self {
            target,
            attachments: [None; 2],
            sent: false,
            tries: 0,
            first_at: now,
            next_at: now,
        }
    }

    /// Returns `true` when the warp must wait because the local ped occupies the target seat
    /// or the remote ped's current vehicle cannot be verified as live.
    pub(crate) fn blocked_with(
        &self,
        before: PedSeatState,
        local_seat: Option<(usize, i8)>,
        is_live_vehicle: impl FnOnce(usize) -> bool,
    ) -> bool {
        // F can transiently give the local ped the seat another peer holds.
        // Wait for the local seat change before asking the engine to put the
        // remote ped back. Both warps can otherwise run in the same frame.
        let (_, seat, car) = self.target;
        if local_seat == Some((car, seat)) {
            return true;
        }
        // A warp reads the car being left. A failed component read
        // cannot establish that the ped is on foot or leaving a live car.
        match before {
            PedSeatState::Unknown => true,
            PedSeatState::OnFoot => false,
            PedSeatState::InVehicle { veh, .. } => veh != car && !is_live_vehicle(veh),
        }
    }

    /// Blocks a seat warp when `blocked_with` holds or when a verified engine-state local entry
    /// transition defers seat-0 recovery (passenger seats `1..=3` are never deferred).
    pub(crate) fn blocked_or_deferred_with(
        &self,
        before: PedSeatState,
        local_seat: Option<(usize, i8)>,
        is_live_vehicle: impl FnOnce(usize) -> bool,
        contended_defer: bool,
    ) -> bool {
        (contended_defer && self.target.1 == 0)
            || self.blocked_with(before, local_seat, is_live_vehicle)
    }

    /// Recheck a pending seat change without reissuing the same job.
    /// Only attempt a transfer into a known free slot.
    pub(crate) fn should_place(
        &self,
        before: PedSeatState,
        driver: Option<i8>,
        seats: Option<&[u32; VEH_SEAT_COUNT]>,
        handle: u32,
    ) -> bool {
        let (_, seat, car) = self.target;
        let inside = matches!(before, PedSeatState::InVehicle { veh, .. } if veh == car);
        if before == PedSeatState::Unknown || (inside && self.sent) {
            return false;
        }
        let Some(driver) = driver else {
            // The first entry teaches us the layout. Never infer the
            // driver's slot from a failed transfer inside an unfamiliar car.
            return !inside;
        };
        let Some(entries) = seats else {
            return false;
        };
        if inside && seat_of_handle(entries, handle).is_none() {
            return false;
        }
        occupied_for_yield(entries, Some(driver)).get(usize::from(seat.unsigned_abs()))
            == Some(&false)
    }

    /// Interpret a completed seat request using the observed slot and the
    /// vehicle component. A dispatched request can be refused by the game.
    pub(crate) fn confirmed(
        &mut self,
        after: PedSeatState,
        dispatched: bool,
        slot: Option<i8>,
        driver: &mut Option<i8>,
    ) -> bool {
        self.sent |= dispatched;
        let (_, seat, car) = self.target;
        if !matches!(after, PedSeatState::InVehicle { veh, .. } if veh == car) {
            return false;
        }
        let Some(slot) = slot else {
            return false;
        };
        if let Some(known) = *driver {
            return observed_seat_number(slot, known) == seat;
        }
        if seat == 0 && self.sent {
            *driver = Some(slot);
            return true;
        }
        false
    }

    /// Records a refused attempt and schedules the next one.
    pub(crate) fn refused(&mut self, now: Instant) {
        self.tries = self.tries.saturating_add(1);
        self.next_at = now + seat_retry_delay(self.tries);
    }
}

/// Only a positive sighting can move a label. A failed component or table
/// read must neither imply a confirmed seat nor force a fresh entry.
pub(crate) fn rider_seat_matches(
    target: SeatTarget,
    current: PedSeatState,
    actual_seat: Option<i8>,
) -> Option<bool> {
    match current {
        PedSeatState::Unknown => None,
        PedSeatState::InVehicle { veh, .. } if veh == target.2 => {
            actual_seat.map(|slot| slot == target.1)
        }
        _ => Some(false),
    }
}

/// Wait after `tries` refused seat warps: every 100 ms for the first 2 s (a new vehicle gets its
/// seat component within about 1 s), then every 0.5 s for 10 s more, then every 2 s. A refused
/// warp changes nothing in the engine, so retrying is safe.
pub(crate) fn seat_retry_delay(tries: u16) -> Duration {
    match tries {
        0..=20 => Duration::from_millis(100),
        21..=40 => Duration::from_millis(500),
        _ => Duration::from_secs(2),
    }
}

/// Seat attempts worth a log line: the first, then every power of two.
pub(crate) fn should_log_seat_attempt(attempt: u16) -> bool {
    attempt.is_power_of_two()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeferredKind {
    Ped,
    Vehicle,
}

/// A deletion waiting for the seat-change fence on its entity to end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeferredDestroy {
    pub kind: DeferredKind,
    pub ptr: usize,
    pub handle: u32,
    pub vtable: usize,
}

impl DeferredDestroy {
    pub(crate) fn may_delete(self, valid: bool, local_vehicle: Option<usize>) -> bool {
        // The player can enter the car again while the old seat job drains.
        valid && (self.kind != DeferredKind::Vehicle || local_vehicle != Some(self.ptr))
    }
}

/// Keeps a ped and its vehicle alive until the engine's queued seat job has run, and parks
/// deletions that come in before then.
#[derive(Debug, Default)]
pub(crate) struct SeatChangeFence {
    /// `(ped, vehicle, alive through this tick, alive until this time)`.
    pub(crate) fences: Vec<(usize, usize, u64, Instant)>,
    /// Cars whose local seat sample predates a warp in this script frame.
    pub(crate) local_warps: Vec<(usize, Instant)>,
    pub(crate) parked: Vec<DeferredDestroy>,
    /// Preserve related addresses across timer expiry for a two-sided
    /// vacancy check. Only validated entity bindings can be read.
    pub(crate) retiring_pairs: Vec<(usize, usize)>,
}

impl SeatChangeFence {
    /// An engine seat change just ran on `ped` and `veh`.
    pub(crate) fn record(&mut self, ped: usize, veh: usize, tick: u64, now: Instant) {
        self.fences.push((
            ped,
            veh,
            tick.wrapping_add(SEAT_CHANGE_FENCE_TICKS),
            now + SEAT_CHANGE_FENCE,
        ));
    }

    pub(crate) fn seat_try_due(&self, retry: &SeatTry, now: Instant) -> bool {
        now >= retry.next_at && !self.local_warps.contains(&(retry.target.2, now))
    }

    /// Ends the fences that have had both their frames and their time.
    pub(crate) fn expire(&mut self, tick: u64, now: Instant) {
        self.retiring_pairs
            .retain(|&(ped, car)| self.parked.iter().any(|d| d.ptr == ped || d.ptr == car));
        self.fences.retain(|&(ped, car, t, at)| {
            if tick < t || now < at {
                return true;
            }
            if self.parked.iter().any(|d| d.ptr == ped || d.ptr == car)
                && !self.retiring_pairs.contains(&(ped, car))
            {
                self.retiring_pairs.push((ped, car));
            }
            false
        });
        self.local_warps.retain(|&(_, frame)| frame == now);
    }

    pub(crate) fn holds(&self, ptr: usize) -> bool {
        ptr != 0 && self.fences.iter().any(|&(p, v, _, _)| p == ptr || v == ptr)
    }

    pub(crate) fn is_parked(&self, ptr: usize) -> bool {
        self.parked.iter().any(|d| d.ptr == ptr)
    }

    /// Parks `d` when a fence holds its entity; returns whether it was parked.
    pub(crate) fn park_if_held(&mut self, d: DeferredDestroy) -> bool {
        if !self.holds(d.ptr) {
            return false;
        }
        if !self.parked.contains(&d) {
            self.parked.push(d);
        }
        true
    }

    /// Takes the parked deletions no fence holds any more.
    pub(crate) fn take_released(&mut self) -> Vec<DeferredDestroy> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.parked.len() {
            if self.holds(self.parked[i].ptr) {
                i += 1;
            } else {
                out.push(self.parked.swap_remove(i));
            }
        }
        out
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.parked.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.fences.clear();
        self.local_warps.clear();
        self.parked.clear();
        self.retiring_pairs.clear();
    }
}

/// What `engine_unseat_ped_now` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnseatOutcome {
    /// The ped was not in a vehicle.
    OnFoot,
    /// Taken out of its vehicle.
    Unseated,
    /// The engine call ran but the ped still sits in the vehicle.
    StillSeated,
    /// Seated in a vehicle not known to be alive; left alone, since the call reads the vehicle.
    VehicleGone,
    /// The ped's vehicle component could not be read.
    Unknown,
    /// `ped_set_out_of_vehicle` is missing from the signatures file.
    Unavailable,
}

impl UnseatOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnFoot => "on_foot",
            Self::Unseated => "unseated",
            Self::StillSeated => "still_seated",
            Self::VehicleGone => "vehicle_gone",
            Self::Unknown => "unknown",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Decides whether the instant warp-out may run, returning the ped's vehicle component.
pub fn plan_unseat(
    state: PedSeatState,
    vehicle_alive: bool,
    have_fn: bool,
) -> Result<usize, UnseatOutcome> {
    match state {
        PedSeatState::Unknown => Err(UnseatOutcome::Unknown),
        PedSeatState::OnFoot => Err(UnseatOutcome::OnFoot),
        PedSeatState::InVehicle { .. } if !vehicle_alive => Err(UnseatOutcome::VehicleGone),
        PedSeatState::InVehicle { .. } if !have_fn => Err(UnseatOutcome::Unavailable),
        PedSeatState::InVehicle { comp, .. } => Ok(comp),
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ExitRetry {
    pub tries: u16,
    pub next_at: Instant,
}

impl ExitRetry {
    /// Only observe while a seat job is in flight or an exit was just refused.
    /// A pending warp can still attach the ped after a transient on-foot read.
    pub(crate) fn observe_only(
        retry: Option<Self>,
        now: Instant,
        fenced: bool,
        entry_pending: bool,
        observe: impl FnOnce() -> PedSeatState,
    ) -> Option<UnseatOutcome> {
        if !fenced && retry.is_none_or(|r| now >= r.next_at) {
            return None;
        }
        Some(match observe() {
            PedSeatState::OnFoot if !(entry_pending && fenced) => UnseatOutcome::OnFoot,
            PedSeatState::InVehicle { .. } => UnseatOutcome::StillSeated,
            _ => UnseatOutcome::Unknown,
        })
    }

    pub(crate) fn refused(previous: Option<Self>, now: Instant) -> Self {
        let tries = previous.map_or(1, |r| r.tries.saturating_add(1));
        Self {
            tries,
            next_at: now + seat_retry_delay(tries),
        }
    }
}

/// Consume a remote occupant's last confirmed or in-flight seat before
/// running on-foot tasks. Return whether the on-foot update can proceed.
pub(crate) fn release_remote_occupant(
    seated: &mut Option<SeatTarget>,
    pending: &mut Option<SeatTry>,
    unseat: impl FnOnce(NetEntityId) -> UnseatOutcome,
) -> bool {
    let Some((vid, _, _)) = seated.or(pending.map(|t| t.target)) else {
        return true;
    };
    if !matches!(unseat(vid), UnseatOutcome::Unseated | UnseatOutcome::OnFoot) {
        return false;
    }
    *seated = None;
    *pending = None;
    true
}

/// Only forget a local seat after the engine confirms the exit. On failure
/// leave the occupied car to the game, just as for a lost driver binding.
pub(crate) fn release_local_occupant(
    local: &mut Option<usize>,
    removed: usize,
    unseat: impl FnOnce() -> UnseatOutcome,
) -> bool {
    if *local != Some(removed) {
        return true;
    }
    if !matches!(unseat(), UnseatOutcome::Unseated | UnseatOutcome::OnFoot) {
        return false;
    }
    forget_if_same(local, removed);
    true
}

/// Drops the cached local vehicle pointer when that exact vehicle is about to be destroyed, so
/// nothing later in the same tick dereferences or warps into the freed `CVehicle`.
pub(crate) fn forget_if_same(local_veh_ptr: &mut Option<usize>, destroyed: usize) {
    if *local_veh_ptr == Some(destroyed) {
        *local_veh_ptr = None;
    }
}

/// Pure typed snapshot of a vehicle's seat-occupant array and driver-seat reference indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VehicleSeatSnapshot {
    pub entries: [u32; VEH_SEAT_COUNT],
    pub driver_idx: Option<i8>,
    pub observed_driver: Option<i8>,
}

impl VehicleSeatSnapshot {
    #[inline]
    pub const fn new(
        entries: [u32; VEH_SEAT_COUNT],
        driver_idx: Option<i8>,
        observed_driver: Option<i8>,
    ) -> Self {
        Self {
            entries,
            driver_idx,
            observed_driver,
        }
    }

    #[inline]
    pub fn seat_of(&self, ped_handle: u32) -> Option<i8> {
        seat_of_handle(&self.entries, ped_handle)
    }

    #[inline]
    pub fn all_empty(&self) -> bool {
        seats_all_empty(&self.entries)
    }

    #[inline]
    pub fn occupied_for_yield(&self) -> [bool; VEH_SEAT_COUNT] {
        occupied_for_yield(&self.entries, self.observed_driver)
    }

    #[inline]
    pub fn confirmed_yield_occupancy(
        &self,
        handle: Option<u32>,
        current: i8,
    ) -> Option<[bool; VEH_SEAT_COUNT]> {
        confirmed_yield_occupancy(Some(&self.entries), handle, current, self.observed_driver)
    }

    #[inline]
    pub fn local_seat_for(&self, ped_handle: u32) -> i8 {
        seat_with_observed_driver(
            &self.entries,
            ped_handle,
            self.driver_idx,
            self.observed_driver,
        )
    }
}

/// Selects a bounds-checked, unoccupied seat before calling `ped_warp_into_vehicle_seat`,
/// preventing out-of-range seat crashes on 1/2-seat vehicles (`max_passengers` = passenger slots
/// beyond the driver seat `0`).
///
/// - `requested_seat == 0` (driver): returns `Some(0)` iff driver seat `0` is free.
/// - `requested_seat > 0` (passenger): returns `Some(requested_seat)` if within
///   `1..=max_passengers` and unoccupied; otherwise falls back to the first unoccupied passenger
///   seat in `1..=max_passengers`. Never places a passenger in driver seat `0`, and never returns
///   an index outside `0..total_seats` (`total_seats = (max_passengers + 1).min(VEH_SEAT_COUNT)`).
pub fn select_validated_passenger_seat(
    requested_seat: i8,
    max_passengers: usize,
    occupied: &[bool; VEH_SEAT_COUNT],
) -> Option<i8> {
    if requested_seat < 0 {
        return None;
    }
    let total_seats = max_passengers.saturating_add(1).min(VEH_SEAT_COUNT);
    if requested_seat == 0 {
        return (!occupied[0]).then_some(0);
    }
    if max_passengers == 0 {
        return None;
    }
    let req = usize::from(requested_seat as u8);
    if req < total_seats && !occupied[req] {
        return Some(requested_seat);
    }
    (1..total_seats)
        .find(|&s| !occupied[s])
        .map(|s| s as i8)
}

/// How a car's seat entries list the ped with entity handle `ped_handle`.
pub fn seat_entry_of_handle(ped_handle: u32) -> u32 {
    ((ped_handle >> HANDLE_GENERATION_SHIFT) << HANDLE_INDEX_MASK.count_ones())
        | (ped_handle & HANDLE_INDEX_MASK)
}

/// The seat a ped with entity handle `ped_handle` holds in a car's seat entries, if any.
pub fn seat_of_handle(seats: &[u32], ped_handle: u32) -> Option<i8> {
    if ped_handle & HANDLE_INDEX_MASK == HANDLE_INDEX_MASK {
        return None;
    }
    let needle = seat_entry_of_handle(ped_handle);
    seats
        .iter()
        .take((MAX_VEHICLE_SEAT_IDX as usize) + 1)
        .position(|&s| s == needle)
        .and_then(|i| i8::try_from(i).ok())
}

/// Whether no seat of a car holds anyone.
pub fn seats_all_empty(seats: &[u32]) -> bool {
    seats
        .iter()
        .all(|&s| s & HANDLE_INDEX_MASK == HANDLE_INDEX_MASK)
}

/// The seat getter returns components aligned to eight bytes (`54d91dc`). Clearing bit 3
/// shifts both fields back eight bytes on some cars (a Sultan then reported its driver in
/// slot 2 and its two rear passengers in slots 4 and 5).
#[inline]
pub(crate) fn seat_component_address(component: *const u8) -> usize {
    component.addr() & !0x7
}

/// Builds a deterministic, sorted, deduplicated `(seat_idx, PlayerId)` list for a vehicle from
/// the local player and remote players currently synced inside `veh_net_id`.
pub fn build_vehicle_seat_occupants(
    veh_net_id: NetEntityId,
    local_pid: PlayerId,
    local_seat: i8,
    remote_players: &[(PlayerId, PlayerState)],
) -> Vec<(i8, PlayerId)> {
    let mut seats: Vec<(i8, PlayerId)> = Vec::new();
    if local_pid.is_valid() && (0..=MAX_VEHICLE_SEAT_IDX).contains(&local_seat) {
        seats.push((local_seat, local_pid));
    }
    if veh_net_id.is_valid() {
        for &(pid, ref st) in remote_players {
            if pid == local_pid || !pid.is_valid() {
                continue;
            }
            if (st.flags & player_flags::IN_VEHICLE) != 0
                && st.veh_net_id == veh_net_id
                && (0..=MAX_VEHICLE_SEAT_IDX).contains(&st.seat_idx)
                && !seats.iter().any(|&(s, _)| s == st.seat_idx)
            {
                seats.push((st.seat_idx, pid));
            }
        }
    }
    seats.sort_by_key(|&(seat, _)| seat);
    seats
}

/// The seat to move the local player to when another player holds the one the game put it in
/// (pressing F at a car someone drives makes the game pull them out on this screen, while the
/// server keeps them in the seat): the `attempt`-th passenger seat that no other player holds
/// and the car's seat list does not show taken. `None` once none is left.
pub fn local_seat_yield_target(
    held_by_others: &[i8],
    occupied: &[bool],
    attempt: u8,
) -> Option<i8> {
    (1..=LOCAL_SEAT_YIELD_MAX_SEAT)
        .filter(|s| !held_by_others.contains(s))
        .filter(|&s| occupied.get(s as usize) == Some(&false))
        .nth(usize::from(attempt))
}

/// A component can still point at a car while the ped is leaving it.
/// Only a current listing of this ped authorizes a forced seat change.
pub(crate) fn confirmed_yield_occupancy(
    entries: Option<&[u32; VEH_SEAT_COUNT]>,
    handle: Option<u32>,
    current: i8,
    driver: Option<i8>,
) -> Option<[bool; VEH_SEAT_COUNT]> {
    let entries = entries?;
    let raw = seat_of_handle(entries, handle?)?;
    let (here, rest) = entries[usize::from(raw.unsigned_abs())..].split_first()?;
    // A transfer can temporarily list both seats. Neither is a safe source.
    if rest.contains(here) {
        return None;
    }
    if let Some(slot) = driver {
        if observed_seat_number(raw, slot) != current {
            return None;
        }
    } else {
        // With no learned layout, raw 1 may be a rear seat while raw 3
        // holds the front passenger. Only the sole-occupant driver fallback
        // has no other body to displace. Wait for evidence in a shared car.
        if current != 0
            || entries
                .iter()
                .filter(|&&s| s & HANDLE_INDEX_MASK != HANDLE_INDEX_MASK)
                .count()
                != 1
        {
            return None;
        }
    }
    Some(occupied_for_yield(entries, driver))
}

pub(crate) fn occupied_for_yield(
    seats: &[u32; VEH_SEAT_COUNT],
    observed: Option<i8>,
) -> [bool; VEH_SEAT_COUNT] {
    let driver = observed
        .filter(|v| (0..=MAX_VEHICLE_SEAT_IDX).contains(v))
        .unwrap_or(0);
    let mut occupied = [false; VEH_SEAT_COUNT];
    for (idx, &entry) in (0..=MAX_VEHICLE_SEAT_IDX).zip(seats) {
        let seat = observed_seat_number(idx, driver);
        occupied[usize::from(seat.unsigned_abs())] = entry & HANDLE_INDEX_MASK != HANDLE_INDEX_MASK;
    }
    occupied
}

/// An occupied vehicle has a stronger signal than a model guess. A driver
/// actually placed at the wheel establishes the reference for that car.
/// Keep the mapping when the driver disconnects.
/// The adjacent front passenger is 1. Leave other passengers in list order.
pub(crate) fn observed_seat_number(idx: i8, driver: i8) -> i8 {
    if idx == driver {
        0
    } else if idx == driver + 1 {
        1
    } else if idx < driver {
        idx + if driver < MAX_VEHICLE_SEAT_IDX { 2 } else { 1 }
    } else {
        idx
    }
}

pub(crate) fn seat_with_observed_driver(
    seats: &[u32],
    ped_handle: u32,
    driver_idx: Option<i8>,
    observed: Option<i8>,
) -> i8 {
    if let Some(driver) = observed
        && let Some(idx) = seat_of_handle(seats, ped_handle)
    {
        return observed_seat_number(idx, driver);
    }
    local_seat_from_entries(seats, ped_handle, driver_idx)
}

/// The local player's seat (`0` = driver) from a car's seat entries and the index of its driver's
/// seat in them (`driver_idx`, read from the car).
pub(crate) fn local_seat_from_entries(
    seats: &[u32],
    ped_handle: u32,
    driver_idx: Option<i8>,
) -> i8 {
    let occupants = seats
        .iter()
        .filter(|&&s| s & HANDLE_INDEX_MASK != HANDLE_INDEX_MASK)
        .count();
    match seat_of_handle(seats, ped_handle) {
        Some(idx) if occupants == 1 || driver_idx == Some(idx) => 0,
        // Number passengers in list order, reserving zero for the driver.
        // Count empty slots too, so another passenger leaving cannot renumber us.
        Some(idx) if driver_idx.is_some_and(|driver| idx < driver) => idx + 1,
        Some(idx) => idx,
        None if occupants == 0 => 0,
        None => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vehicle_seat_snapshot_preserves_54d91dc_alignment_and_non_zero_driver_slot() {
        // 8-byte alignment must preserve bit 3 (`0x...8`), clearing only low 3 tag bits.
        let aligned = 0x0000_7ff6_1234_5678usize;
        assert_eq!(seat_component_address((aligned | 0x5) as *const u8), aligned);

        let driver_h = 0x0040_0010u32;
        let pass_h = 0x0040_0020u32;
        let mut entries = [HANDLE_INDEX_MASK; VEH_SEAT_COUNT];
        entries[2] = seat_entry_of_handle(driver_h);
        entries[3] = seat_entry_of_handle(pass_h);

        let snap = VehicleSeatSnapshot::new(entries, Some(2), Some(2));
        assert!(!snap.all_empty());
        assert_eq!(snap.seat_of(driver_h), Some(2));
        assert_eq!(snap.seat_of(pass_h), Some(3));
        assert_eq!(snap.local_seat_for(driver_h), 0);
        assert_eq!(snap.local_seat_for(pass_h), 1);
        let occ = snap.occupied_for_yield();
        assert!(occ[0] && occ[1] && !occ[2] && !occ[3]);
    }

    #[test]
    fn local_seat_yield_recovers_when_an_exit_did_not_clear_the_same_seat() {
        let start = Instant::now();
        let vehicle = 0x30_0000;
        let mut y = LocalSeatYield::for_conflict(None, vehicle, 0, start);
        y.mark_gave_up();
        // Engine still reports this exact seat and the remote driver still owns it.
        let later = start + Duration::from_secs(3);
        let same = LocalSeatYield::for_conflict(Some(y), vehicle, 0, later);
        assert!(same.is_due(later + SEAT_YIELD_AFTER), "wedged while yielding");
    }

    #[test]
    fn local_seat_yield_failed_exit_waits_and_checks_for_a_newly_free_seat() {
        let start = Instant::now();
        for outcome in [
            UnseatOutcome::StillSeated,
            UnseatOutcome::Unknown,
            UnseatOutcome::Unavailable,
            UnseatOutcome::VehicleGone,
        ] {
            let mut y = LocalSeatYield::for_conflict(None, 0x30_0000, 0, start);
            y.attempt = SEAT_YIELD_MAX_ATTEMPTS;
            y.record_exit(outcome, start);
            assert!(!y.gave_up);
            assert!(!y.is_due(start + SEAT_YIELD_RETRY));
            assert!(y.is_due(start + Duration::from_secs(2)));
            assert!(y.can_try_more());
        }
        let mut y = LocalSeatYield::for_conflict(None, 0x30_0000, 0, start);
        y.record_exit(UnseatOutcome::Unseated, start);
        assert!(y.gave_up);
        assert!(!y.is_due(start + Duration::from_secs(3)));
    }

    #[test]
    fn local_seat_yield_state_machine_tracks_conflict_retries_and_give_up() {
        let t0 = Instant::now();
        let mut y = LocalSeatYield::for_conflict(None, 0x30_0000, 0, t0);
        assert!(!y.is_due(t0 + Duration::from_millis(299)));
        assert!(y.is_due(t0 + SEAT_YIELD_AFTER));
        assert!(y.can_try_more());

        // Same car & seat preserves existing progress.
        y.record_attempt(t0 + SEAT_YIELD_AFTER);
        let same = LocalSeatYield::for_conflict(Some(y), 0x30_0000, 0, t0 + Duration::from_millis(400));
        assert_eq!(same.attempt, 1);

        // Different seat resets the state machine.
        let reset = LocalSeatYield::for_conflict(Some(y), 0x30_0000, 1, t0 + Duration::from_millis(400));
        assert_eq!(reset.attempt, 0);
        assert!(!reset.gave_up);

        y.mark_gave_up();
        assert!(!y.is_due(t0 + Duration::from_secs(10)));
    }

    #[test]
    fn validated_passenger_seat_enforces_max_passengers_and_free_occupancy() {
        // 2-seater (driver + 1 passenger: max_passengers = 1 -> valid seats 0, 1).
        let mut occ = [false; VEH_SEAT_COUNT];
        assert_eq!(select_validated_passenger_seat(0, 1, &occ), Some(0));
        assert_eq!(select_validated_passenger_seat(1, 1, &occ), Some(1));
        // Out-of-bounds passenger seat 3 falls back to free seat 1.
        assert_eq!(select_validated_passenger_seat(3, 1, &occ), Some(1));
        // Negative seat rejected.
        assert_eq!(select_validated_passenger_seat(-1, 1, &occ), None);

        // Occupy passenger seat 1 -> no free passenger seat left (never steals driver seat 0!).
        occ[1] = true;
        assert_eq!(select_validated_passenger_seat(1, 1, &occ), None);
        assert_eq!(select_validated_passenger_seat(3, 1, &occ), None);
        assert_eq!(select_validated_passenger_seat(0, 1, &occ), Some(0));

        // 1-seater (`max_passengers = 0`): driver allowed if free, passengers always rejected.
        let empty = [false; VEH_SEAT_COUNT];
        assert_eq!(select_validated_passenger_seat(0, 0, &empty), Some(0));
        assert_eq!(select_validated_passenger_seat(1, 0, &empty), None);

        // 4-seater (`max_passengers = 3`): requested seat 2 taken -> falls back to free seat 1.
        let mut occ4 = [false; VEH_SEAT_COUNT];
        occ4[0] = true;
        occ4[2] = true;
        assert_eq!(select_validated_passenger_seat(2, 3, &occ4), Some(1));
        assert_eq!(select_validated_passenger_seat(0, 3, &occ4), None);
        // Occupy all passenger seats 1..=3 -> None.
        occ4[1] = true;
        occ4[3] = true;
        assert_eq!(select_validated_passenger_seat(1, 3, &occ4), None);
    }
}

//! Single-source-of-truth local ped seat (`comp47`) vs vehicle/ped interaction (`comp46`) types.
//!
//! This module is strictly pure Rust (no raw pointer dereferences, no FFI, no sibling module
//! dependencies) and enforces compile-time separation between:
//! - [`Comp47SeatState`] / [`Comp47VehiclePtr`]: authoritative `PED_COMP_VEHICLE` (`0x47`)
//!   membership read from `[comp47 + 0x10]` (`PED_IN_VEHICLE_BIT`) and `[comp47 + 0x898]`.
//! - [`Comp46InteractionState`] / [`Comp46TargetPtr`]: `PED_COMP_VEH_ALT` (`0x46`) approach,
//!   carjack, and interaction target read from `[comp46 + 0xdb2]` and `[comp46 + 0xda0]`.
//!
//! By keeping these two pointer domains distinct nominal types, `comp46` fallback targets can
//! never silently pollute `comp47` seat-authority, redirect, or contention decisions.

use crate::runtime::untag_ptr;

pub(crate) const MIN_USER_ADDR: usize = 0x1_0000;
pub(crate) const MAX_USER_ADDR: usize = 0x0000_7fff_ffff_ffff;

/// `CEntity::m_Type` byte values observed in host engine entity headers (`+0x30`).
pub const ENTITY_TYPE_VEHICLE: u8 = 2;
pub const ENTITY_TYPE_PED: u8 = 3;

/// In-vehicle flag bit at `[comp47 + 0x10]`.
pub const PED_IN_VEHICLE_BIT: u8 = 0x20;

#[inline]
pub(crate) fn is_plausible_user_ptr(addr: usize) -> bool {
    (MIN_USER_ADDR..=MAX_USER_ADDR).contains(&addr)
}

/// Where a ped sits, read from its vehicle component (`PED_COMP_VEHICLE_SLOT = 0x47`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PedSeatState {
    /// The component could not be read, or it does not belong to this ped.
    Unknown,
    OnFoot,
    /// Seated in `veh`; `comp` is the ped's vehicle component.
    InVehicle {
        comp: usize,
        veh: usize,
    },
}

/// Classifies raw ped vehicle-component fields: the back pointer to the ped (`+0x8`), the flags
/// byte (`+0x10`), and the vehicle pointer (`+0x898`).
pub fn classify_ped_seat(
    comp: usize,
    ped_back_ptr: u64,
    ped_ptr: usize,
    flags: u8,
    veh_raw: u64,
) -> PedSeatState {
    if comp < MIN_USER_ADDR || untag_ptr(ped_back_ptr) != ped_ptr {
        return PedSeatState::Unknown;
    }
    let veh = untag_ptr(veh_raw);
    if flags & PED_IN_VEHICLE_BIT == 0 || veh < MIN_USER_ADDR {
        return PedSeatState::OnFoot;
    }
    PedSeatState::InVehicle { comp, veh }
}

/// Opaque vehicle pointer originating strictly from `PED_COMP_VEHICLE` (`0x47`).
///
/// Intentionally does not implement `From<usize>` or `From<Comp46TargetPtr>` so a `comp46`
/// approach/fallback pointer can never be passed where an authoritative `comp47` vehicle is
/// required.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Comp47VehiclePtr(usize);

impl Comp47VehiclePtr {
    #[inline]
    pub const fn as_raw(self) -> usize {
        self.0
    }
}

/// Authoritative seat membership derived strictly from `PED_COMP_VEHICLE` (`0x47`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comp47SeatState {
    Unknown,
    OnFoot,
    InVehicle { comp: usize, veh: Comp47VehiclePtr },
}

impl Comp47SeatState {
    /// Classifies raw `comp47` fields (`+0x8` back-ptr, `+0x10` flags, `+0x898` vehicle ptr).
    #[inline]
    pub fn classify(
        comp: usize,
        ped_back_ptr: u64,
        ped_ptr: usize,
        flags: u8,
        veh_raw: u64,
    ) -> Self {
        Self::from_ped_seat_state(classify_ped_seat(
            comp,
            ped_back_ptr,
            ped_ptr,
            flags,
            veh_raw,
        ))
    }

    /// Converts an already-validated `comp47` [`PedSeatState`] into a typed [`Comp47SeatState`].
    #[inline]
    pub fn from_ped_seat_state(state: PedSeatState) -> Self {
        match state {
            PedSeatState::Unknown => Self::Unknown,
            PedSeatState::OnFoot => Self::OnFoot,
            PedSeatState::InVehicle { comp, veh } => Self::InVehicle {
                comp,
                veh: Comp47VehiclePtr(veh),
            },
        }
    }

    #[inline]
    pub const fn to_ped_seat_state(self) -> PedSeatState {
        match self {
            Self::Unknown => PedSeatState::Unknown,
            Self::OnFoot => PedSeatState::OnFoot,
            Self::InVehicle { comp, veh } => PedSeatState::InVehicle {
                comp,
                veh: veh.as_raw(),
            },
        }
    }

    /// Resolves `comp47` to `Some(Option<Comp47VehiclePtr>)`, failing closed (`None`) on `Unknown`.
    #[inline]
    pub const fn vehicle_ptr(self) -> Option<Option<Comp47VehiclePtr>> {
        match self {
            Self::Unknown => None,
            Self::OnFoot => Some(None),
            Self::InVehicle { veh, .. } => Some(Some(veh)),
        }
    }

    #[inline]
    pub const fn vehicle_raw(self) -> Option<usize> {
        match self {
            Self::InVehicle { veh, .. } => Some(veh.as_raw()),
            Self::Unknown | Self::OnFoot => None,
        }
    }

    #[inline]
    pub const fn is_in_vehicle(self, raw_veh: usize) -> bool {
        matches!(self, Self::InVehicle { veh, .. } if veh.as_raw() == raw_veh)
    }
}

/// Opaque entity pointer originating strictly from `PED_COMP_VEH_ALT` (`0x46` at `+0xda0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Comp46TargetPtr(usize);

impl Comp46TargetPtr {
    #[inline]
    pub const fn as_raw(self) -> usize {
        self.0
    }
}

/// Entity classification of an active `comp46+0xda0` target pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comp46Target {
    Vehicle(Comp46TargetPtr),
    Ped(Comp46TargetPtr),
    Other(Comp46TargetPtr),
}

impl Comp46Target {
    #[inline]
    pub const fn ptr(self) -> Comp46TargetPtr {
        match self {
            Self::Vehicle(p) | Self::Ped(p) | Self::Other(p) => p,
        }
    }

    #[inline]
    pub const fn as_raw(self) -> usize {
        self.ptr().as_raw()
    }
}

/// Interaction / approach / carjack target state derived strictly from `PED_COMP_VEH_ALT` (`0x46`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Comp46InteractionState {
    target: Option<Comp46Target>,
}

impl Comp46InteractionState {
    #[inline]
    pub const fn empty() -> Self {
        Self { target: None }
    }

    /// Classifies raw `comp46` fields (`+0xdb2` flag byte, `+0xda0` tagged target ptr, and optional
    /// `[target + ENTITY_TYPE_OFF]` entity type byte).
    #[inline]
    pub fn classify(flag_byte: u8, raw_ptr: u64, entity_type: Option<u8>) -> Self {
        if (flag_byte & 1) == 0 {
            return Self::empty();
        }
        let ptr = untag_ptr(raw_ptr);
        if !is_plausible_user_ptr(ptr) {
            return Self::empty();
        }
        let wrapped = Comp46TargetPtr(ptr);
        let target = match entity_type {
            Some(ENTITY_TYPE_VEHICLE) => Comp46Target::Vehicle(wrapped),
            Some(ENTITY_TYPE_PED) => Comp46Target::Ped(wrapped),
            _ => Comp46Target::Other(wrapped),
        };
        Self {
            target: Some(target),
        }
    }

    #[inline]
    pub const fn target(self) -> Option<Comp46Target> {
        self.target
    }

    #[inline]
    pub const fn target_raw(self) -> Option<usize> {
        match self.target {
            Some(t) => Some(t.as_raw()),
            None => None,
        }
    }

    /// Returns the raw address ONLY when `comp46+0xda0` points at a `CVehicle`.
    #[inline]
    pub const fn vehicle_raw(self) -> Option<usize> {
        match self.target {
            Some(Comp46Target::Vehicle(p)) => Some(p.as_raw()),
            _ => None,
        }
    }

    /// Returns the raw address ONLY when `comp46+0xda0` points at a `CPed`.
    #[inline]
    pub const fn ped_raw(self) -> Option<usize> {
        match self.target {
            Some(Comp46Target::Ped(p)) => Some(p.as_raw()),
            _ => None,
        }
    }
}

/// Single-source-of-truth per-tick snapshot of the local ped's `comp47` seat state and `comp46`
/// interaction state, kept strictly separated by type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalVehicleSnapshot {
    pub comp47: Comp47SeatState,
    pub comp46: Comp46InteractionState,
}

impl Default for LocalVehicleSnapshot {
    fn default() -> Self {
        Self {
            comp47: Comp47SeatState::Unknown,
            comp46: Comp46InteractionState::empty(),
        }
    }
}

impl LocalVehicleSnapshot {
    #[inline]
    pub const fn new(comp47: Comp47SeatState, comp46: Comp46InteractionState) -> Self {
        Self { comp47, comp46 }
    }

    /// Authoritative seated vehicle from `comp47` ONLY (never falls back to `comp46`).
    #[inline]
    pub const fn authoritative_vehicle(&self) -> Option<Comp47VehiclePtr> {
        match self.comp47 {
            Comp47SeatState::InVehicle { veh, .. } => Some(veh),
            Comp47SeatState::Unknown | Comp47SeatState::OnFoot => None,
        }
    }

    /// Raw address of the authoritative `comp47` vehicle ONLY (never falls back to `comp46`).
    #[inline]
    pub const fn authoritative_vehicle_raw(&self) -> Option<usize> {
        self.comp47.vehicle_raw()
    }

    /// Resolved `comp47` vehicle state (`None` on `Unknown`, `Some(None)` on `OnFoot`,
    /// `Some(Some(veh))` on `InVehicle`).
    #[inline]
    pub const fn comp47_resolved_vehicle(&self) -> Option<Option<Comp47VehiclePtr>> {
        self.comp47.vehicle_ptr()
    }

    #[inline]
    pub const fn is_authoritatively_on_foot(&self) -> bool {
        matches!(self.comp47, Comp47SeatState::OnFoot)
    }

    /// Explicit opt-in telemetry fallback for diagnostics: prefers `comp47`, falling back to
    /// `comp46` ONLY when `comp46` targets a `CVehicle`. Never use for seat-authority guards.
    #[inline]
    pub const fn telemetry_vehicle_ptr(&self) -> Option<usize> {
        match self.comp47.vehicle_raw() {
            Some(v) => Some(v),
            None => self.comp46.vehicle_raw(),
        }
    }

    /// A boarding target is not a seat. Recheck the entity type at the authoritative
    /// address before sending vehicle state, even if the interaction target matches.
    #[inline]
    pub fn outbound_vehicle_ptr(&self, is_vehicle: impl FnOnce(usize) -> bool) -> Option<usize> {
        self.authoritative_vehicle_raw().filter(|&veh| is_vehicle(veh))
    }

    /// Returns `true` when the local ped is authoritatively inside `veh_ptr` (`comp47`) or its
    /// `comp46+0xda0` directly targets `veh_ptr` or `driver_ped_ptr`.
    #[inline]
    pub fn touches_shared_driver(&self, veh_ptr: usize, driver_ped_ptr: usize) -> bool {
        if veh_ptr == 0 {
            return false;
        }
        let alt = self.comp46.target_raw();
        self.comp47.is_in_vehicle(veh_ptr)
            || alt == Some(veh_ptr)
            || (driver_ped_ptr != 0 && alt == Some(driver_ped_ptr))
    }

    /// Returns `true` only while the local ped executes a verified engine boarding or front-seat
    /// contention transition targeting `veh_ptr` (while not yet seated in `veh_ptr` per `comp47`)
    /// or targeting `driver_ped_ptr`.
    #[inline]
    pub fn is_entering_or_contending(&self, veh_ptr: usize, driver_ped_ptr: usize) -> bool {
        if veh_ptr == 0 {
            return false;
        }
        let alt = self.comp46.target_raw();
        let targeting_car_on_foot = alt == Some(veh_ptr) && !self.comp47.is_in_vehicle(veh_ptr);
        let targeting_driver = driver_ped_ptr != 0 && alt == Some(driver_ped_ptr);
        targeting_car_on_foot || targeting_driver
    }
}

/// Engine-pointer-verified view of the local ped's current vehicle / driver interaction.
/// Strictly derived from live `comp47`/`comp46+0xda0` pointers — never bare world proximity.
///
/// Retained as a compatibility facade over [`LocalVehicleSnapshot`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalVehicleInteraction {
    pub local_veh_ptr: Option<usize>,
    pub comp46_alt_ptr: Option<usize>,
}

impl LocalVehicleInteraction {
    #[inline]
    pub const fn from_snapshot(snap: &LocalVehicleSnapshot) -> Self {
        Self {
            local_veh_ptr: snap.authoritative_vehicle_raw(),
            comp46_alt_ptr: snap.comp46.target_raw(),
        }
    }

    /// Returns `true` when the local ped is inside `veh_ptr` or its `comp46+0xda0` directly
    /// targets `veh_ptr` or the seated remote driver `driver_ped_ptr`.
    pub fn touches_shared_driver(&self, veh_ptr: usize, driver_ped_ptr: usize) -> bool {
        if veh_ptr == 0 {
            return false;
        }
        self.local_veh_ptr == Some(veh_ptr)
            || self.comp46_alt_ptr == Some(veh_ptr)
            || (driver_ped_ptr != 0 && self.comp46_alt_ptr == Some(driver_ped_ptr))
    }

    /// Returns `true` only while the local ped executes a verified engine boarding or
    /// front-seat contention transition targeting `veh_ptr` or `driver_ped_ptr`.
    pub fn is_entering_or_contending(&self, veh_ptr: usize, driver_ped_ptr: usize) -> bool {
        if veh_ptr == 0 {
            return false;
        }
        let targeting_car_on_foot =
            self.comp46_alt_ptr == Some(veh_ptr) && self.local_veh_ptr != Some(veh_ptr);
        let targeting_driver = driver_ped_ptr != 0 && self.comp46_alt_ptr == Some(driver_ped_ptr);
        targeting_car_on_foot || targeting_driver
    }
}

/// The engine can briefly put us in a seat still held by another player.
/// Keep that physical seat occupied for warp safety even as we yield control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalSeat {
    Held(i8),
    Yielding(i8),
}

impl From<i8> for LocalSeat {
    fn from(index: i8) -> Self {
        Self::Held(index)
    }
}

impl LocalSeat {
    pub(crate) fn index(self) -> i8 {
        match self {
            Self::Held(idx) | Self::Yielding(idx) => idx,
        }
    }

    pub(crate) fn drives(self) -> bool {
        matches!(self, Self::Held(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::any::TypeId;

    const PED: usize = 0x10_0000;
    const COMP47: usize = 0x20_0000;
    const VEH: usize = 0x30_0000;
    const DRIVER: usize = 0x40_0000;

    #[test]
    fn comp47_and_comp46_are_distinct_nominal_types() {
        assert_ne!(
            TypeId::of::<Comp47SeatState>(),
            TypeId::of::<Comp46InteractionState>()
        );
        assert_ne!(
            TypeId::of::<Comp47VehiclePtr>(),
            TypeId::of::<Comp46TargetPtr>()
        );
    }

    #[test]
    fn on_foot_comp46_vehicle_approach_keeps_authoritative_none_and_flags_contending() {
        let comp47 = Comp47SeatState::classify(COMP47, PED as u64, PED, 0, 0);
        let comp46 = Comp46InteractionState::classify(1, (VEH as u64) | 0x8, Some(ENTITY_TYPE_VEHICLE));
        let snap = LocalVehicleSnapshot::new(comp47, comp46);

        assert_eq!(snap.comp47, Comp47SeatState::OnFoot);
        assert!(snap.is_authoritatively_on_foot());
        assert_eq!(snap.authoritative_vehicle(), None);
        assert_eq!(snap.authoritative_vehicle_raw(), None);
        assert_eq!(snap.comp47_resolved_vehicle(), Some(None));
        // Telemetry opt-in fallback still sees the vehicle while seat authority stays on foot.
        assert_eq!(snap.telemetry_vehicle_ptr(), Some(VEH));
        // Regression test for world_sync.rs:5327: approach on foot must report entering/contending.
        assert!(snap.is_entering_or_contending(VEH, DRIVER));
        assert!(snap.touches_shared_driver(VEH, DRIVER));
        assert!(LocalVehicleInteraction::from_snapshot(&snap).is_entering_or_contending(VEH, DRIVER));
    }

    #[test]
    fn comp47_unknown_fails_closed_and_comp46_ped_never_leaks_to_telemetry_vehicle() {
        // Mismatched ped back-pointer -> Unknown.
        let comp47 = Comp47SeatState::classify(COMP47, (PED + 0x10) as u64, PED, PED_IN_VEHICLE_BIT, VEH as u64);
        let comp46 = Comp46InteractionState::classify(1, (DRIVER as u64) | 0x8, Some(ENTITY_TYPE_PED));
        let snap = LocalVehicleSnapshot::new(comp47, comp46);

        assert_eq!(snap.comp47, Comp47SeatState::Unknown);
        assert_eq!(snap.comp47_resolved_vehicle(), None);
        assert_eq!(snap.authoritative_vehicle_raw(), None);
        assert_eq!(snap.comp46.ped_raw(), Some(DRIVER));
        assert_eq!(snap.comp46.vehicle_raw(), None);
        assert_eq!(snap.telemetry_vehicle_ptr(), None);
        assert!(snap.is_entering_or_contending(VEH, DRIVER));
    }

    #[test]
    fn outbound_seat_excludes_approach_targets_and_reused_vehicle_addresses() {
        let target = Comp46InteractionState::classify(1, VEH as u64, Some(ENTITY_TYPE_VEHICLE));
        for seat in [Comp47SeatState::OnFoot, Comp47SeatState::Unknown] {
            let snap = LocalVehicleSnapshot::new(seat, target);
            assert!(snap.is_entering_or_contending(VEH, DRIVER));
            assert_eq!(snap.outbound_vehicle_ptr(|_| true), None);
        }

        let seated = Comp47SeatState::classify(COMP47, PED as u64, PED, PED_IN_VEHICLE_BIT, VEH as u64);
        let snap = LocalVehicleSnapshot::new(seated, target);
        assert_eq!(snap.outbound_vehicle_ptr(|_| false), None);
        assert_eq!(snap.outbound_vehicle_ptr(|ptr| ptr == VEH), Some(VEH));
    }

    #[test]
    fn outbound_vehicle_ptr_preserves_entity_type_guard_on_comp47() {
        let comp47 = Comp47SeatState::classify(
            COMP47,
            PED as u64,
            PED,
            PED_IN_VEHICLE_BIT,
            (VEH as u64) | 0x8,
        );
        let snap = LocalVehicleSnapshot::new(comp47, Comp46InteractionState::empty());
        assert_eq!(snap.authoritative_vehicle_raw(), Some(VEH));
        assert_eq!(snap.outbound_vehicle_ptr(|v| v == VEH), Some(VEH));
        // A non-vehicle entity at the old comp47 pointer must be rejected.
        assert_eq!(snap.outbound_vehicle_ptr(|_| false), None);
        // Once authoritatively seated in VEH, targeting VEH via comp46 is NOT on-foot approach.
        let seated_snap = LocalVehicleSnapshot::new(
            comp47,
            Comp46InteractionState::classify(1, VEH as u64, Some(ENTITY_TYPE_VEHICLE)),
        );
        assert!(!seated_snap.is_entering_or_contending(VEH, DRIVER));
        assert!(seated_snap.touches_shared_driver(VEH, DRIVER));
    }
}

//! Driver inputs (steering, throttle, brake, handbrake) of synced cars.
//!
//! The game keeps a vehicle's inputs in its control store, the component the signatures file
//! resolves as `veh_comp_siren_get`, under a hashed key per input. The driver's client reads them
//! for its own car and sends them with the vehicle state; the other clients write them to their
//! copy on every tick, so its wheels and brakes follow the driver's between pose updates.
//!
//! `AMERICASM_VEH_INPUTS=0` turns both sides off, to compare in game.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use americasm_proto::VehicleInputs;

use crate::discovery::ResolvedCombatVehicleSync;

/// Control store keys: the input's name hash in the high half.
const KEY_STEER: u64 = 0x74D5_E091 << 32;
const KEY_THROTTLE: u64 = 0xEA01_51DC << 32;
const KEY_BRAKE: u64 = 0x0E83_633C << 32;
const KEY_HANDBRAKE: u64 = 0x281E_61A5 << 32;

/// Full inputs are kept this long without a newer snapshot while the car moves (it is then sent
/// on every server tick, 40 ms).
const HOLD_MOVING: Duration = Duration::from_millis(200);
/// The same for a standing car, whose unchanged state only comes with the 0.6 s heartbeat.
const HOLD_STANDING: Duration = Duration::from_millis(750);
/// After the hold, steering and throttle ease to zero over this time.
const DECAY: Duration = Duration::from_millis(300);

/// Inputs as the engine takes them: steering and throttle `-1..=1`, the brakes `0..=1`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EngineInputs {
    pub steer: f32,
    pub throttle: f32,
    pub brake: f32,
    pub handbrake: f32,
}

/// What a remote car's inputs should be now, from the snapshots received so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct RemoteInputs {
    /// Last inputs, the server tick that carried them and when it was first seen.
    last: Option<(VehicleInputs, Option<u32>, Instant)>,
    logged: bool,
}

impl RemoteInputs {
    /// Takes the newest snapshot's inputs and returns what to write this tick.
    ///
    /// Late snapshots keep the inputs for a short hold, then ease steering and throttle off. The
    /// brakes stay: a car that lost its driver's packets must not roll away. Without a driver
    /// the car gets neutral inputs once and is then left alone (`None`).
    pub fn step(
        &mut self,
        inputs: Option<VehicleInputs>,
        tick: Option<u32>,
        moving: bool,
        now: Instant,
    ) -> Option<EngineInputs> {
        let Some(cur) = inputs else {
            return self.last.take().map(|_| EngineInputs::default());
        };
        let since = match self.last {
            Some((prev, prev_tick, since)) if prev == cur && prev_tick == tick => since,
            _ => now,
        };
        self.last = Some((cur, tick, since));

        let hold = if moving { HOLD_MOVING } else { HOLD_STANDING };
        let late = now.saturating_duration_since(since).saturating_sub(hold);
        let keep = (1.0 - late.as_secs_f32() / DECAY.as_secs_f32()).max(0.0);
        Some(EngineInputs {
            steer: cur.steer_f32() * keep,
            throttle: cur.throttle_f32() * keep,
            brake: cur.brake_f32(),
            handbrake: cur.handbrake_f32(),
        })
    }

    /// Forgets the car's inputs without touching the car (the local player drives it now).
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// True once per car, when the first real input was applied.
    pub fn first_applied(&mut self, applied: EngineInputs) -> bool {
        !self.logged && applied != EngineInputs::default() && {
            self.logged = true;
            true
        }
    }
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("AMERICASM_VEH_INPUTS").is_ok_and(|v| v.trim() == "0"))
}

/// One control store value: the number and its type (`0` = float).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ControlValue {
    value: f32,
    kind: u32,
}

type LockFn = unsafe extern "C" fn(*mut u8);
type ReadFn = unsafe extern "C" fn(*mut u8, *mut ControlValue, u64) -> u64;
/// Store, key, value, request flags, owner. The game's own drivers and its handbrake script call
/// pass 0 for both: a plain set that the next one for the same key replaces.
type WriteFn = unsafe extern "C" fn(*mut u8, u64, *const ControlValue, u32, u32);

/// Runs `f` on the vehicle's control store under the script lock, as the game's script calls do.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `veh_ptr`.
unsafe fn with_store<R>(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    veh_ptr: usize,
    f: impl FnOnce(*mut u8) -> R,
) -> Option<R> {
    let (lock_rva, enter_rva, leave_rva) = (
        cv.script_lock_object?,
        cv.script_lock_enter?,
        cv.script_lock_leave?,
    );
    // SAFETY: the caller's contract is this call's.
    let store = unsafe { crate::world_sync::vehicle_control_store(base, cv, veh_ptr) }?;
    let lock = (base + lock_rva) as *mut u8;
    // SAFETY: signature-verified functions of the running game; enter and leave are paired.
    unsafe {
        let enter: LockFn = std::mem::transmute(base + enter_rva);
        let leave: LockFn = std::mem::transmute(base + leave_rva);
        enter(lock);
        let out = f(store as *mut u8);
        leave(lock);
        Some(out)
    }
}

/// `AMERICASM_VEH_INPUT_TRACE=1` logs the driver's inputs on every change, at most ten times a second.
fn trace_change(inputs: VehicleInputs) {
    static ON: OnceLock<bool> = OnceLock::new();
    static LAST: Mutex<Option<(VehicleInputs, Instant)>> = Mutex::new(None);
    if !*ON.get_or_init(|| std::env::var("AMERICASM_VEH_INPUT_TRACE").as_deref() == Ok("1")) {
        return;
    }
    let now = Instant::now();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|(prev, at)| {
        prev == inputs || now.saturating_duration_since(at) < Duration::from_millis(100)
    }) {
        return;
    }
    *last = Some((inputs, now));
    crate::diag_log::log(
        "veh_input_trace",
        &format!(
            "steer={:.2} throttle={:.2} brake={:.2} handbrake={:.2}",
            inputs.steer_f32(),
            inputs.throttle_f32(),
            inputs.brake_f32(),
            inputs.handbrake_f32()
        ),
    );
}

/// The inputs of the car the local player drives, or `None` when a signature is missing.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `veh_ptr`.
pub unsafe fn read_driver_inputs(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    veh_ptr: usize,
) -> Option<VehicleInputs> {
    let read_rva = cv.veh_control_read?;
    if !enabled() {
        return None;
    }
    let inputs = unsafe {
        with_store(base, cv, veh_ptr, |store| {
            let read: ReadFn = std::mem::transmute(base + read_rva);
            let get = |key| {
                let mut out = ControlValue::default();
                read(store, &mut out, key);
                if out.kind == 0 { out.value } else { 0.0 }
            };
            VehicleInputs::from_f32(
                get(KEY_STEER),
                get(KEY_THROTTLE),
                get(KEY_BRAKE),
                get(KEY_HANDBRAKE),
            )
        })
    }?;
    trace_change(inputs);
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !inputs.is_neutral() && !LOGGED.swap(true, Ordering::Relaxed) {
        crate::diag_log::log("local_veh_inputs", &format!("{inputs:?}"));
    }
    Some(inputs)
}

/// Writes a remote car's inputs for this tick. `false` when a signature or the car's control
/// store is missing.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `veh_ptr`.
pub unsafe fn write_inputs(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    veh_ptr: usize,
    inputs: EngineInputs,
) -> bool {
    let Some(write_rva) = cv.veh_control_write else {
        return false;
    };
    if !enabled() {
        return false;
    }
    unsafe {
        with_store(base, cv, veh_ptr, |store| {
            let write: WriteFn = std::mem::transmute(base + write_rva);
            for (key, value) in [
                (KEY_STEER, inputs.steer),
                (KEY_THROTTLE, inputs.throttle),
                (KEY_BRAKE, inputs.brake),
                (KEY_HANDBRAKE, inputs.handbrake),
            ] {
                write(store, key, &ControlValue { value, kind: 0 }, 0, 0);
            }
        })
    }
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn late_inputs_hold_then_ease_off_but_keep_the_brakes() {
        let t0 = Instant::now();
        let mut car = RemoteInputs::default();
        let sent = VehicleInputs::from_f32(-1.0, 1.0, 0.0, 1.0);
        let full = car.step(Some(sent), Some(1), true, t0).unwrap();
        assert_eq!((full.steer, full.throttle), (-1.0, 1.0));

        let held = car.step(Some(sent), Some(1), true, t0 + ms(200)).unwrap();
        assert_eq!(held, full, "a short gap changes nothing");
        let eased = car.step(Some(sent), Some(1), true, t0 + ms(350)).unwrap();
        assert!((eased.throttle - 0.5).abs() < 1e-3 && (eased.steer + 0.5).abs() < 1e-3);
        let lost = car.step(Some(sent), Some(1), true, t0 + ms(5_000)).unwrap();
        assert_eq!((lost.steer, lost.throttle, lost.handbrake), (0.0, 0.0, 1.0));

        // The next snapshot brings the inputs back at once, even with the same values.
        let back = car.step(Some(sent), Some(2), true, t0 + ms(5_010)).unwrap();
        assert_eq!(back, full);
    }

    #[test]
    fn a_standing_car_keeps_its_inputs_between_heartbeats() {
        let t0 = Instant::now();
        let mut car = RemoteInputs::default();
        let sent = VehicleInputs::from_f32(0.5, 1.0, 0.0, 1.0);
        let full = car.step(Some(sent), Some(1), false, t0).unwrap();
        for at in [100, 600, 740] {
            assert_eq!(
                car.step(Some(sent), Some(1), false, t0 + ms(at)),
                Some(full)
            );
        }
    }

    #[test]
    fn a_car_without_a_driver_is_released_once() {
        let t0 = Instant::now();
        let mut car = RemoteInputs::default();
        assert_eq!(car.step(None, Some(1), false, t0), None, "never touched");
        let sent = VehicleInputs::from_f32(0.0, 1.0, 0.0, 0.0);
        assert!(car.step(Some(sent), Some(2), true, t0).is_some());
        assert_eq!(
            car.step(None, Some(3), true, t0),
            Some(EngineInputs::default())
        );
        assert_eq!(car.step(None, Some(4), true, t0), None);

        // The local player took the wheel: nothing is written over their inputs.
        assert!(car.step(Some(sent), Some(5), true, t0).is_some());
        car.reset();
        assert_eq!(car.step(None, Some(6), true, t0), None);
    }

    #[test]
    fn missing_signatures_do_nothing() {
        let cv = ResolvedCombatVehicleSync::default();
        // SAFETY: nothing is called or read without the signatures.
        unsafe {
            assert_eq!(read_driver_inputs(0x1_4000_0000, &cv, 0x1000), None);
            assert!(!write_inputs(
                0x1_4000_0000,
                &cv,
                0x1000,
                EngineInputs::default()
            ));
        }
    }
}

//! Horns of synced cars.
//!
//! A vehicle's horn is a component the game finds by the name hash `0x3E34681F` (joaat "horn").
//! The driver's client asks the game whether its car's horn sounds (`veh_horn_active`) and sends
//! it as `vehicle_flags::HORN`; the other clients start the horn on their copy the way the game's
//! horn button does (`veh_horn_start`, until stopped) and stop it when the bit clears or the
//! driver's snapshots stop coming (`veh_horn_stop`).
//!
//! `AMERICASM_VEH_HORN=0` turns both sides off, to compare in game.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::discovery::ResolvedCombatVehicleSync;
use crate::world_sync::is_plausible_user_ptr;

/// A sounding horn is stopped after this long without a newer snapshot (a standing car's state
/// comes with the 0.6 s heartbeat).
const HOLD: Duration = Duration::from_millis(1_000);
/// What the horn button passes: sound until stopped.
const UNTIL_STOPPED: f32 = -1.0;
/// The horn button's start mode.
const MODE_BUTTON: u32 = 1;

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("AMERICASM_VEH_HORN").is_ok_and(|v| v.trim() == "0"))
}

/// Logs once that a horn signature is missing, so the feature stays off.
fn log_missing() {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        crate::diag_log::log("veh_horn", "horn signatures not resolved: horn sync off");
    }
}

/// A live, aligned vehicle pointer the horn functions can take.
fn plausible_vehicle(base: usize, veh_ptr: usize) -> bool {
    is_plausible_user_ptr(base) && is_plausible_user_ptr(veh_ptr) && (veh_ptr & 0x07) == 0
}

/// Whether the horn of the car the local player drives sounds.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `veh_ptr`.
pub unsafe fn read_horn(base: usize, cv: &ResolvedCombatVehicleSync, veh_ptr: usize) -> bool {
    let Some(rva) = cv.veh_horn_active else {
        log_missing();
        return false;
    };
    if !enabled() || !plausible_vehicle(base, veh_ptr) {
        return false;
    }
    type ActiveFn = unsafe extern "C" fn(*mut u8) -> u8;
    // SAFETY: signature-verified function of the running game, given a live vehicle.
    unsafe {
        let f: ActiveFn = std::mem::transmute(base + rva);
        f(veh_ptr as *mut u8) & 1 != 0
    }
}

/// Starts or stops a remote car's horn. `false` when a signature is missing.
///
/// # Safety
/// Must run on the main script tick thread with a valid live `veh_ptr`.
pub unsafe fn apply(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    veh_ptr: usize,
    on: bool,
) -> bool {
    let (Some(start_rva), Some(stop_rva)) = (cv.veh_horn_start, cv.veh_horn_stop) else {
        log_missing();
        return false;
    };
    if !enabled() || !plausible_vehicle(base, veh_ptr) {
        return false;
    }
    type StartFn = unsafe extern "C" fn(*mut u8, f32, u32);
    type StopFn = unsafe extern "C" fn(*mut u8, u32);
    // SAFETY: signature-verified functions of the running game, given a live vehicle, with the
    // arguments the game's horn button passes.
    unsafe {
        if on {
            let start: StartFn = std::mem::transmute(base + start_rva);
            start(veh_ptr as *mut u8, UNTIL_STOPPED, MODE_BUTTON);
        } else {
            let stop: StopFn = std::mem::transmute(base + stop_rva);
            stop(veh_ptr as *mut u8, 0);
        }
    }
    true
}

/// A remote car's horn as last applied.
#[derive(Clone, Copy, Debug, Default)]
pub struct RemoteHorn {
    on: bool,
    /// Server tick of the last snapshot and when it was first seen.
    last: Option<(Option<u32>, Instant)>,
}

impl RemoteHorn {
    /// Takes the newest snapshot's horn bit and returns the change to apply, if any. A sounding
    /// horn is stopped once the driver's snapshots are late.
    pub fn step(&mut self, horn: bool, tick: Option<u32>, now: Instant) -> Option<bool> {
        let since = match self.last {
            Some((prev, since)) if prev == tick => since,
            _ => now,
        };
        self.last = Some((tick, since));
        let want = horn && now.saturating_duration_since(since) <= HOLD;
        (want != self.on).then(|| {
            self.on = want;
            want
        })
    }

    /// Forgets the horn (the local player drives the car now) and says whether it was sounding.
    pub fn take_on(&mut self) -> bool {
        self.last = None;
        std::mem::take(&mut self.on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn the_horn_follows_the_bit_and_changes_once() {
        let t0 = Instant::now();
        let mut car = RemoteHorn::default();
        assert_eq!(car.step(false, Some(1), t0), None, "a silent car is left alone");
        assert_eq!(car.step(true, Some(2), t0 + ms(40)), Some(true));
        assert_eq!(car.step(true, Some(3), t0 + ms(80)), None, "held: started once");
        assert_eq!(car.step(false, Some(4), t0 + ms(120)), Some(false));
        assert_eq!(car.step(false, Some(5), t0 + ms(160)), None);
    }

    #[test]
    fn a_late_driver_stops_the_horn() {
        let t0 = Instant::now();
        let mut car = RemoteHorn::default();
        assert_eq!(car.step(true, Some(1), t0), Some(true));
        assert_eq!(car.step(true, Some(1), t0 + ms(900)), None, "a heartbeat gap is fine");
        assert_eq!(car.step(true, Some(1), t0 + ms(1_100)), Some(false));
        assert_eq!(car.step(true, Some(2), t0 + ms(1_200)), Some(true), "back with the next one");
    }

    #[test]
    fn taking_the_wheel_reports_a_sounding_horn_once() {
        let t0 = Instant::now();
        let mut car = RemoteHorn::default();
        car.step(true, Some(1), t0);
        assert!(car.take_on());
        assert!(!car.take_on());
    }

    #[test]
    fn missing_signatures_do_nothing() {
        let cv = ResolvedCombatVehicleSync::default();
        // SAFETY: nothing is called without the signatures.
        unsafe {
            assert!(!read_horn(0x1_4000_0000, &cv, 0x1000));
            assert!(!apply(0x1_4000_0000, &cv, 0x1000, true));
        }
    }
}

//! Headlights and high beams of the car the local player drives, as the driver's game shows
//! them, so other players see them too.
//!
//! The car's own light state cannot be read on this build: no native returns it, and the bits
//! of the lights component do not follow the headlight button or `SET_VEHICLE_LIGHTS`. So the
//! driver's client follows the state itself, from the two things that change it:
//!
//! - the headlight control (`INPUT_VEH_HEADLIGHT`: `H`, or d-pad right on a pad), which steps
//!   normal, off, on, high beam and back to normal;
//! - client scripts calling `SetVehicleLights` / `SetVehicleFullbeam` on that car (seen in
//!   [`crate::native_table::invoke`] through [`note_script_call`]).
//!
//! The result travels in the existing `vehicle_flags::HEADLIGHTS` / `HIGHBEAMS` bits. Other
//! clients light their copy with the same two natives (see [`natives_for`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use americasm_proto::vehicle_flags;

use crate::native_hashes::{SET_VEHICLE_FULLBEAM, SET_VEHICLE_LIGHTS};

/// `H`.
const VK_H: usize = 0x48;
/// GameInput d-pad right.
const PAD_DPAD_RIGHT: u32 = 0x200;

/// Light setting of one car, in the order the headlight control steps through it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LightMode {
    /// The game decides (lights at night).
    #[default]
    Normal,
    Off,
    On,
    High,
}

impl LightMode {
    /// The next setting after one press of the headlight control.
    pub fn stepped(self) -> Self {
        match self {
            Self::Normal => Self::Off,
            Self::Off => Self::On,
            Self::On => Self::High,
            Self::High => Self::Normal,
        }
    }

    /// The bits other players receive. Normal and off both send none: the receiving game then
    /// runs its own normal lights.
    pub fn flags(self) -> u16 {
        match self {
            Self::Normal | Self::Off => 0,
            Self::On => vehicle_flags::HEADLIGHTS,
            Self::High => vehicle_flags::HEADLIGHTS | vehicle_flags::HIGHBEAMS,
        }
    }
}

/// `SET_VEHICLE_LIGHTS` mode (0 normal, 2 always on) and `SET_VEHICLE_FULLBEAM` value for the
/// light bits of another player's car.
pub fn natives_for(light_flags: u16) -> (i32, bool) {
    let full = light_flags & vehicle_flags::HIGHBEAMS != 0;
    let on = full || light_flags & vehicle_flags::HEADLIGHTS != 0;
    (if on { 2 } else { 0 }, full)
}

/// Presses of the headlight control since the driver's state last took them.
static PRESSES: AtomicU32 = AtomicU32::new(0);
/// Whether the control was down on the last polled frame.
static WAS_DOWN: Mutex<bool> = Mutex::new(false);

/// One frame of input: counts a press when `H` or d-pad right goes down. Nothing counts while
/// chat, the console or a focused page owns the input.
pub fn note_input(keys: &[u64; 4], pad_buttons: u32, suppressed: bool) {
    let down = !suppressed
        && (keys[VK_H / 64] >> (VK_H % 64) & 1 != 0 || pad_buttons & PAD_DPAD_RIGHT != 0);
    let mut was = WAS_DOWN.lock().unwrap_or_else(|e| e.into_inner());
    if down && !*was {
        PRESSES.fetch_add(1, Ordering::Relaxed);
    }
    *was = down;
}

/// A client script's light call on some car: its script handle and what it set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScriptCall {
    guid: [u64; 2],
    lights: Option<i32>,
    full: Option<bool>,
}

static SCRIPT_CALLS: Mutex<Vec<ScriptCall>> = Mutex::new(Vec::new());

/// Called after a client script's native call went through: keeps `SET_VEHICLE_LIGHTS` and
/// `SET_VEHICLE_FULLBEAM` calls (first two slots the car's handle, the third the value).
pub fn note_script_call(hash: u64, packed: &[u64]) {
    if (hash != SET_VEHICLE_LIGHTS && hash != SET_VEHICLE_FULLBEAM) || packed.len() < 3 {
        return;
    }
    let guid = [packed[0], packed[1]];
    let call = if hash == SET_VEHICLE_LIGHTS {
        ScriptCall { guid, lights: Some(packed[2] as u32 as i32), full: None }
    } else {
        ScriptCall { guid, lights: None, full: Some(packed[2] & 0xff != 0) }
    };
    let mut calls = SCRIPT_CALLS.lock().unwrap_or_else(|e| e.into_inner());
    if calls.len() >= 64 {
        calls.remove(0);
    }
    calls.push(call);
}

/// The light setting of the car the local player drives.
#[derive(Debug, Default)]
pub struct DriverLights {
    veh_ptr: usize,
    mode: LightMode,
}

impl DriverLights {
    /// Brings the setting up to date for this tick and returns the bits to send. `guid` is the
    /// car's script handle, to match script calls. A new car starts at normal.
    pub fn step(&mut self, veh_ptr: usize, guid: Option<[u64; 2]>) -> u16 {
        let mut presses = PRESSES.swap(0, Ordering::Relaxed);
        let calls = std::mem::take(&mut *SCRIPT_CALLS.lock().unwrap_or_else(|e| e.into_inner()));
        if veh_ptr != self.veh_ptr {
            // Presses made on foot or in the last car do not carry over.
            self.veh_ptr = veh_ptr;
            self.mode = LightMode::Normal;
            presses = 0;
        }
        let before = self.mode;
        for _ in 0..presses % 4 {
            self.mode = self.mode.stepped();
        }
        for call in calls.iter().filter(|c| Some(c.guid) == guid) {
            self.mode = apply_script_call(self.mode, call.lights, call.full);
        }
        if self.mode != before {
            crate::diag_log::log(
                "local_veh_lights",
                &format!(
                    "mode={:?} presses={presses} script_calls={} flags={:#06x}",
                    self.mode,
                    calls.iter().filter(|c| Some(c.guid) == guid).count(),
                    self.mode.flags()
                ),
            );
        }
        self.mode.flags()
    }

    /// On foot: the next car starts over.
    pub fn clear(&mut self) {
        self.veh_ptr = 0;
        self.mode = LightMode::Normal;
        PRESSES.store(0, Ordering::Relaxed);
    }
}

fn apply_script_call(mode: LightMode, lights: Option<i32>, full: Option<bool>) -> LightMode {
    let mut mode = match lights {
        Some(0) => LightMode::Normal,
        Some(1) => LightMode::Off,
        Some(2) if mode == LightMode::High => LightMode::High,
        Some(2) => LightMode::On,
        _ => mode,
    };
    match full {
        Some(true) => mode = LightMode::High,
        Some(false) if mode == LightMode::High => mode = LightMode::On,
        _ => {}
    }
    mode
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_control_steps_normal_off_on_high_and_back() {
        let mut m = LightMode::Normal;
        let seen: Vec<u16> = (0..4)
            .map(|_| {
                m = m.stepped();
                m.flags()
            })
            .collect();
        assert_eq!(
            seen,
            [
                0,
                vehicle_flags::HEADLIGHTS,
                vehicle_flags::HEADLIGHTS | vehicle_flags::HIGHBEAMS,
                0
            ]
        );
        assert_eq!(m, LightMode::Normal);
    }

    #[test]
    fn script_calls_set_the_mode() {
        use LightMode::*;
        assert_eq!(apply_script_call(Normal, Some(2), None), On);
        assert_eq!(apply_script_call(On, None, Some(true)), High);
        assert_eq!(apply_script_call(High, None, Some(false)), On);
        assert_eq!(apply_script_call(High, Some(2), None), High);
        assert_eq!(apply_script_call(On, Some(1), None), Off);
        assert_eq!(apply_script_call(Off, Some(0), None), Normal);
        assert_eq!(apply_script_call(Off, None, Some(false)), Off);
    }

    #[test]
    fn receivers_light_the_car_with_the_natives() {
        assert_eq!(natives_for(0), (0, false));
        assert_eq!(natives_for(vehicle_flags::HEADLIGHTS), (2, false));
        assert_eq!(natives_for(vehicle_flags::HIGHBEAMS), (2, true));
        assert_eq!(
            natives_for(vehicle_flags::HEADLIGHTS | vehicle_flags::BRAKE_LIGHTS),
            (2, false)
        );
    }

    #[test]
    fn driver_state_follows_presses_and_its_own_cars_script_calls() {
        // One test owns the shared counters, so the steps run in order.
        let mut d = DriverLights::default();
        let car = [0x11, 0x22];
        let mut keys = [0u64; 4];
        assert_eq!(d.step(0x1000, Some(car)), 0);
        keys[VK_H / 64] |= 1 << (VK_H % 64);
        note_input(&keys, 0, false);
        note_input(&keys, 0, false); // held: still one press
        note_input(&[0; 4], 0, false);
        note_input(&[0; 4], PAD_DPAD_RIGHT, false);
        note_input(&[0; 4], 0, false);
        assert_eq!(d.step(0x1000, Some(car)), vehicle_flags::HEADLIGHTS);
        // Suppressed input (chat open) does not count.
        note_input(&keys, 0, true);
        note_input(&[0; 4], 0, true);
        assert_eq!(d.step(0x1000, Some(car)), vehicle_flags::HEADLIGHTS);
        // Another car's script call is ignored; this car's counts.
        note_script_call(SET_VEHICLE_FULLBEAM, &[0x99, 0x22, 1]);
        assert_eq!(d.step(0x1000, Some(car)), vehicle_flags::HEADLIGHTS);
        note_script_call(SET_VEHICLE_FULLBEAM, &[0x11, 0x22, 1]);
        assert_eq!(
            d.step(0x1000, Some(car)),
            vehicle_flags::HEADLIGHTS | vehicle_flags::HIGHBEAMS
        );
        note_script_call(SET_VEHICLE_LIGHTS, &[0x11, 0x22, 1]);
        assert_eq!(d.step(0x1000, Some(car)), 0);
        // A different car starts at normal.
        note_script_call(SET_VEHICLE_LIGHTS, &[0x11, 0x22, 2]);
        assert_eq!(d.step(0x2000, Some([0x33, 0x44])), 0);
    }
}

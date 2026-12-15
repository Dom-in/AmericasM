//! Fuel natives for client scripts: `GetVehicleFuel`, `SetVehicleFuel` and `SetVehicleMinFuel`.
//!
//! The game keeps a level per tank in its own units, and its setters take a fraction of the whole
//! tank that must lie in 0..1. Scripts work in percent (0-100) of the whole tank instead. A vehicle
//! is a network ID (a synced car the client shows) or a handle from `GetVehicleNativeHandle` or
//! `InvokeNativeHandle`. The level is the client's own: it is not synced to other players.

use mlua::{Lua, Table, Value};

use crate::natives_lua::{HANDLE_KEY, NativeArg, NativeResult, slot_f32};
use crate::{BridgeState, LockRecover, LuaScriptRuntime};

/// `(vehicle, out capacity, out level)`: the sum over every tank, in game units.
pub(crate) const GET_PETROL_CAPACITY_AND_LEVEL: u64 = 0x9D38_25FF_88C2_ACF0;
/// `(vehicle, fraction)`: fills the tanks to this fraction of their capacity.
pub(crate) const SET_PETROL_LEVEL_FRACTION: u64 = 0x27AF_2B2C_B362_AC7B;
/// `(vehicle, fraction)`: the tanks never go below this fraction; 1 keeps them full.
pub(crate) const SET_MIN_PETROL_LEVEL_FRACTION: u64 = 0x6B5A_E56C_DDA2_D72A;

/// A script's percent as the fraction the game takes: 0..1, and 0 for NaN or anything below 0.
pub(crate) fn fuel_fraction(percent: f64) -> f32 {
    if percent.is_nan() || percent <= 0.0 {
        0.0
    } else {
        (percent / 100.0).min(1.0) as f32
    }
}

/// The game's capacity and level as a percent (0-100) of the whole tank; 0 without a tank.
pub(crate) fn fuel_percent(capacity: f32, level: f32) -> f64 {
    if capacity.is_nan() || capacity <= 0.0 || !level.is_finite() {
        return 0.0;
    }
    (f64::from(level) / f64::from(capacity) * 100.0).clamp(0.0, 100.0)
}

/// The game handle of a vehicle given as a network ID or a native handle table.
fn vehicle_handle(br: &BridgeState, raw: &Value) -> Option<[u64; 2]> {
    let handle = match raw {
        Value::Integer(i) => {
            let net = u32::try_from(*i).ok()?;
            br.entity_handles.vehicles.get(&net).copied()?
        }
        Value::Number(f) if f.is_finite() && f.fract() == 0.0 => {
            let net = u32::try_from(*f as i64).ok()?;
            br.entity_handles.vehicles.get(&net).copied()?
        }
        Value::Table(t) if t.raw_get::<bool>(HANDLE_KEY).unwrap_or(false) => [
            t.raw_get::<i64>(1).unwrap_or(0) as u64,
            t.raw_get::<i64>(2).unwrap_or(0) as u64,
        ],
        _ => return None,
    };
    (handle != [0, 0]).then_some(handle)
}

impl LuaScriptRuntime {
    /// Installs the fuel natives (client only) for a resource.
    pub(crate) fn install_fuel(&self, globals: &Table, lua: &Lua) -> mlua::Result<()> {
        // The vehicle's handle and the client's native caller, or `None` when there is no such
        // vehicle. Errors when natives are not available (outside the game).
        let resolve = |bridge: &std::sync::Arc<std::sync::Mutex<BridgeState>>, raw: &Value| {
            let br = bridge.lock_recover();
            let host = br.native_host.clone().ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "game natives are not available here (client only, in game)".to_owned(),
                )
            })?;
            Ok::<_, mlua::Error>(vehicle_handle(&br, raw).map(|h| (h, host)))
        };
        let call = |host: &crate::natives_lua::NativeHost,
                    hash: u64,
                    args: &[NativeArg]|
         -> mlua::Result<NativeResult> {
            host(hash, args, false, 1).map_err(mlua::Error::RuntimeError)
        };
        {
            let bridge = self.bridge.clone();
            globals.set(
                "GetVehicleFuel",
                lua.create_function(move |_, raw: Value| {
                    let Some((handle, host)) = resolve(&bridge, &raw)? else {
                        return Ok(None);
                    };
                    let res = call(
                        &host,
                        GET_PETROL_CAPACITY_AND_LEVEL,
                        &[
                            NativeArg::Handle(handle),
                            NativeArg::OutFloat,
                            NativeArg::OutFloat,
                        ],
                    )?;
                    let out = |i: usize| res.outs.get(i).map_or(0.0, |o| slot_f32(o[0]));
                    Ok(Some(fuel_percent(out(0), out(1))))
                })?,
            )?;
        }
        for (name, hash) in [
            ("SetVehicleFuel", SET_PETROL_LEVEL_FRACTION),
            ("SetVehicleMinFuel", SET_MIN_PETROL_LEVEL_FRACTION),
        ] {
            let bridge = self.bridge.clone();
            globals.set(
                name,
                lua.create_function(move |_, (raw, percent): (Value, Option<f64>)| {
                    let Some((handle, host)) = resolve(&bridge, &raw)? else {
                        return Ok(false);
                    };
                    call(
                        &host,
                        hash,
                        &[
                            NativeArg::Handle(handle),
                            NativeArg::Float(fuel_fraction(percent.unwrap_or(0.0))),
                        ],
                    )?;
                    Ok(true)
                })?,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percents_become_fractions_the_game_accepts() {
        assert_eq!(fuel_fraction(40.0), 0.4);
        assert_eq!(fuel_fraction(250.0), 1.0);
        assert_eq!(fuel_fraction(f64::INFINITY), 1.0);
        assert_eq!(fuel_fraction(-5.0), 0.0);
        assert_eq!(fuel_fraction(f64::NAN), 0.0);
    }

    #[test]
    fn levels_are_a_percent_of_the_whole_tank() {
        assert_eq!(fuel_percent(50.0, 12.5), 25.0);
        assert_eq!(fuel_percent(50.0, 80.0), 100.0);
        assert_eq!(fuel_percent(0.0, 10.0), 0.0);
        assert_eq!(fuel_percent(f32::NAN, 10.0), 0.0);
        assert_eq!(fuel_percent(50.0, f32::NAN), 0.0);
    }
}

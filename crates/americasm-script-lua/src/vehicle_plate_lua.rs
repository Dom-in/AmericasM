//! Number plate natives: `GetVehiclePlate` (both sides) and `SetVehiclePlate` (server only).
//!
//! The game has no plate text natives in this build. The plate lives in the vehicle's
//! replicated `veh:plate` entity state bag: `SpawnServerVehicle`'s `plate` option sets it,
//! persisted vehicles save it, and clients apply it to their copy of the car. Garage and
//! ownership scripts can read and change it through these natives.

use std::sync::Arc;

use americasm_proto::{BagTarget, BagValue, NetEntityId};
use americasm_scripting::ScriptSide;
use mlua::{Lua, Table, Value};

use crate::{LockRecover, LuaScriptRuntime};

/// The state bag key that holds a vehicle's plate text.
pub(crate) const PLATE_KEY: &str = "veh:plate";

/// Longest plate a script can set, in characters.
pub(crate) const MAX_PLATE_LEN: usize = 8;

/// Plate text as scripts store it: upper case, only A-Z, 0-9, space and `-`, at most
/// [`MAX_PLATE_LEN`] characters.
pub(crate) fn clean_plate(raw: &str) -> String {
    raw.chars()
        .map(|c| c.to_ascii_uppercase())
        .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == ' ' || *c == '-')
        .take(MAX_PLATE_LEN)
        .collect()
}

/// A vehicle's network ID from a script value; `None` unless it is a positive whole number
/// that fits in 32 bits.
fn vehicle_id(raw: &Value) -> Option<NetEntityId> {
    let n = match raw {
        Value::Integer(i) => *i,
        Value::Number(f) if f.is_finite() && f.fract() == 0.0 => *f as i64,
        _ => return None,
    };
    u32::try_from(n)
        .ok()
        .filter(|id| *id > 0)
        .map(NetEntityId)
}

impl LuaScriptRuntime {
    /// Installs `GetVehiclePlate` on both sides and `SetVehiclePlate` on the server for `res`.
    pub(crate) fn install_vehicle_plates(
        &self,
        globals: &Table,
        lua: &Lua,
        res: &Arc<str>,
    ) -> Result<(), mlua::Error> {
        {
            let bridge = self.bridge.clone();
            globals.set(
                "GetVehiclePlate",
                lua.create_function(move |_, raw: Value| {
                    let Some(id) = vehicle_id(&raw) else {
                        return Ok(String::new());
                    };
                    let br = bridge.lock_recover();
                    Ok(match br.get_bag(BagTarget::Entity(id), PLATE_KEY) {
                        Some(BagValue::Str(plate)) => plate.clone(),
                        _ => String::new(),
                    })
                })?,
            )?;
        }
        if self.side == ScriptSide::Server {
            let res = Arc::clone(res);
            let bridge = self.bridge.clone();
            globals.set(
                "SetVehiclePlate",
                lua.create_function(move |_, (raw, text): (Value, Option<String>)| {
                    let Some(id) = vehicle_id(&raw) else {
                        return Ok(false);
                    };
                    let plate = clean_plate(text.as_deref().unwrap_or(""));
                    bridge.lock_recover().write_bag(
                        &res,
                        BagTarget::Entity(id),
                        PLATE_KEY,
                        BagValue::Str(plate),
                        true,
                    );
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
    fn plates_keep_eight_letters_digits_spaces_and_dashes_in_upper_case() {
        assert_eq!(clean_plate("ab-12 c!d"), "AB-12 CD");
        assert_eq!(clean_plate("123456789"), "12345678");
        assert_eq!(clean_plate("ÄÖü"), "");
        assert_eq!(clean_plate(""), "");
    }

    #[test]
    fn vehicle_ids_must_be_positive_whole_numbers() {
        assert_eq!(vehicle_id(&Value::Integer(42)), Some(NetEntityId(42)));
        assert_eq!(vehicle_id(&Value::Number(7.0)), Some(NetEntityId(7)));
        assert_eq!(vehicle_id(&Value::Number(7.5)), None);
        assert_eq!(vehicle_id(&Value::Integer(0)), None);
        assert_eq!(vehicle_id(&Value::Integer(-3)), None);
        assert_eq!(vehicle_id(&Value::Integer(1 << 40)), None);
        assert_eq!(vehicle_id(&Value::Nil), None);
    }
}

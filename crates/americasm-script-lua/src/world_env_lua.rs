//! Server Lua natives for the world clock and weather: `SetWorldTime`, `SetWorldWeather`,
//! `FreezeWorldTime`, `GetWorldTime` and `GetWorldWeather`.
//!
//! The server owns the clock and the weather and sends them to every player; these natives
//! change them the same way the web panel's world policy does, and read the server's live values.

use std::sync::Arc;

use americasm_scripting::{ServerWorldOp, WorldEnvPatch};
use mlua::{Lua, MultiValue, Table, Value};

use crate::{LockRecover, LuaScriptRuntime, MAX_PENDING_OPS};

/// Longest weather preset name accepted (the server checks the name against its list).
const MAX_WEATHER_NAME: usize = 32;

/// A weather preset name as the server takes it: upper case, letters, digits and `_` only.
pub(crate) fn weather_name(raw: &str) -> Option<String> {
    let name = raw.trim().to_ascii_uppercase();
    (!name.is_empty()
        && name.len() <= MAX_WEATHER_NAME
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
    .then_some(name)
}

/// An hour (0-23) and minute (0-59) from script numbers; `None` when out of range.
pub(crate) fn clock_time(hour: f64, minute: Option<f64>) -> Option<(u8, u8)> {
    let whole = |v: f64, max: f64| {
        (v.is_finite() && v.fract() == 0.0 && (0.0..=max).contains(&v)).then_some(v as u8)
    };
    Some((whole(hour, 23.0)?, whole(minute.unwrap_or(0.0), 59.0)?))
}

impl LuaScriptRuntime {
    /// Installs the world clock and weather natives (server only) for `res`.
    pub(crate) fn install_world_env(
        &self,
        globals: &Table,
        lua: &Lua,
        res: &Arc<str>,
    ) -> Result<(), mlua::Error> {
        let queue = |bridge: &Arc<std::sync::Mutex<crate::BridgeState>>,
                     res: &Arc<str>,
                     patch: WorldEnvPatch| {
            let mut br = bridge.lock_recover();
            if br.world_ops.len() < MAX_PENDING_OPS {
                br.world_ops
                    .push((Arc::clone(res), ServerWorldOp::SetWorldEnv(patch)));
                true
            } else {
                false
            }
        };
        {
            let res = Arc::clone(res);
            let bridge = self.bridge.clone();
            globals.set(
                "SetWorldTime",
                lua.create_function(move |_, (hour, minute): (f64, Option<f64>)| {
                    let Some((h, m)) = clock_time(hour, minute) else {
                        return Ok(false);
                    };
                    Ok(queue(
                        &bridge,
                        &res,
                        WorldEnvPatch {
                            hour: Some(h),
                            minute: Some(m),
                            ..WorldEnvPatch::default()
                        },
                    ))
                })?,
            )?;
        }
        {
            let res = Arc::clone(res);
            let bridge = self.bridge.clone();
            globals.set(
                "SetWorldWeather",
                lua.create_function(move |_, raw: String| {
                    let Some(name) = weather_name(&raw) else {
                        return Ok(false);
                    };
                    Ok(queue(
                        &bridge,
                        &res,
                        WorldEnvPatch {
                            weather: Some(name),
                            ..WorldEnvPatch::default()
                        },
                    ))
                })?,
            )?;
        }
        {
            let res = Arc::clone(res);
            let bridge = self.bridge.clone();
            globals.set(
                "FreezeWorldTime",
                lua.create_function(move |_, frozen: bool| {
                    Ok(queue(
                        &bridge,
                        &res,
                        WorldEnvPatch {
                            frozen: Some(frozen),
                            ..WorldEnvPatch::default()
                        },
                    ))
                })?,
            )?;
        }
        {
            let bridge = self.bridge.clone();
            globals.set(
                "GetWorldTime",
                lua.create_function(move |_, ()| {
                    let br = bridge.lock_recover();
                    let mut out = MultiValue::new();
                    if let Some(env) = &br.world_env {
                        out.push_back(Value::Integer(i64::from(env.hour)));
                        out.push_back(Value::Integer(i64::from(env.minute)));
                        out.push_back(Value::Integer(i64::from(env.second)));
                        out.push_back(Value::Boolean(env.frozen));
                    }
                    Ok(out)
                })?,
            )?;
        }
        {
            let bridge = self.bridge.clone();
            globals.set(
                "GetWorldWeather",
                lua.create_function(move |_, ()| {
                    Ok(bridge
                        .lock_recover()
                        .world_env
                        .as_ref()
                        .map(|e| e.weather.clone()))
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
    fn weather_names_are_upper_case_words() {
        assert_eq!(weather_name(" rain "), Some("RAIN".into()));
        assert_eq!(weather_name("EXTRASUNNY"), Some("EXTRASUNNY".into()));
        assert_eq!(weather_name(""), None);
        assert_eq!(weather_name("RAIN; DROP"), None);
        assert_eq!(weather_name(&"A".repeat(33)), None);
    }

    #[test]
    fn clock_times_are_whole_and_in_range() {
        assert_eq!(clock_time(13.0, Some(30.0)), Some((13, 30)));
        assert_eq!(clock_time(0.0, None), Some((0, 0)));
        assert_eq!(clock_time(24.0, None), None);
        assert_eq!(clock_time(12.5, None), None);
        assert_eq!(clock_time(12.0, Some(60.0)), None);
        assert_eq!(clock_time(f64::NAN, None), None);
    }
}

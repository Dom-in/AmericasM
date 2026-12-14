//! Client Lua access to every game native by hash: `InvokeNative(hash, ...)` and its typed
//! variants, `InvokeNativeHandle` for 16-byte entity handles, `PointerValueInt/Float/Vector()` out-arguments, `DoesNativeExist(hash)` and
//! `GetNativeCount()`.
//!
//! The call itself is the client's job ([`NativeHost`]): it finds the handler for the hash and
//! runs it on the game's script thread during the script tick. This module only turns Lua
//! values into native argument slots and the native's results back into Lua values.

use std::sync::Arc;
use std::time::Instant;

use mlua::{Lua, MultiValue, Table, Value};

use crate::{LockRecover, LuaScriptRuntime};

/// Most argument values one call takes (a vector takes two slots).
pub const MAX_NATIVE_CALL_ARGS: usize = 24;
/// Most out-pointer arguments (`PointerValue*()`) in one call.
pub const MAX_NATIVE_POINTERS: usize = 8;
/// Longest string argument passed to a native.
pub const MAX_NATIVE_STRING_ARG: usize = 4096;

/// One argument as the native gets it.
#[derive(Clone, Debug, PartialEq)]
pub enum NativeArg {
    /// An 8-byte slot holding this value (integers, handles, hashes, booleans).
    Int(i64),
    /// A 32-bit float in the low half of its slot.
    Float(f32),
    /// A pointer to this NUL-terminated string, valid during the call.
    Str(String),
    /// A 16-byte vector in two slots: `x, y` then `z, 0`.
    Vector([f32; 3]),
    /// A 16-byte entity handle in two slots (what `InvokeNativeHandle` returns).
    Handle([u64; 2]),
    /// A pointer to 16 zeroed bytes the native may write; read back as an integer.
    OutInt,
    /// As [`NativeArg::OutInt`], read back as a float.
    OutFloat,
    /// As [`NativeArg::OutInt`], read back as a vector.
    OutVector,
}

/// What a native call left: its return slots and the 16 bytes behind each out-pointer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NativeResult {
    pub ret: [u64; 4],
    /// One entry per `Out*` argument, in argument order.
    pub outs: Vec<[u64; 2]>,
    /// The string `ret[0]` points at, when the caller asked for one and it was readable.
    pub string: Option<String>,
}

/// The client's native caller: `(hash, args, want_string)`. Errors are script errors (unknown
/// hash, not on the script tick, ...).
pub type NativeHost =
    Arc<dyn Fn(u64, &[NativeArg], bool) -> Result<NativeResult, String> + Send + Sync>;

/// The client's native table queries: `Some(true)` when the hash has a handler, `None` while the
/// table is not built yet.
pub type NativeLookup = Arc<dyn Fn(u64) -> Option<bool> + Send + Sync>;

/// Marker table key of a `PointerValue*()` argument.
const POINTER_KEY: &str = "__americasm_native_pointer";
/// Marker table key of an entity handle (`InvokeNativeHandle`).
const HANDLE_KEY: &str = "__americasm_native_handle";

/// A native hash from a Lua integer (any 64-bit pattern) or a `"0x..."` string.
pub fn native_hash(v: &Value) -> Option<u64> {
    match v {
        Value::Integer(i) => Some(*i as u64),
        Value::Number(n) if n.fract() == 0.0 && n.is_finite() => Some(*n as i64 as u64),
        Value::String(s) => {
            let s = s.to_str().ok()?;
            let t = s.trim();
            let hex = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))?;
            u64::from_str_radix(hex, 16).ok()
        }
        _ => None,
    }
}

fn f32_bits(v: f32) -> u64 {
    u64::from(v.to_bits())
}

/// Packs `args` into native argument slots: one slot each, two for a vector. `out_ptrs` gets the
/// out-pointer slot indexes in argument order, for the caller to fill with addresses.
pub fn pack_args(args: &[NativeArg]) -> (Vec<u64>, Vec<usize>) {
    let mut slots = Vec::with_capacity(args.len() + 2);
    let mut out_ptrs = Vec::new();
    for a in args {
        match a {
            NativeArg::Int(i) => slots.push(*i as u64),
            NativeArg::Float(f) => slots.push(f32_bits(*f)),
            NativeArg::Vector([x, y, z]) => {
                slots.push(f32_bits(*x) | (f32_bits(*y) << 32));
                slots.push(f32_bits(*z));
            }
            NativeArg::Handle([lo, hi]) => {
                slots.push(*lo);
                slots.push(*hi);
            }
            NativeArg::Str(_) | NativeArg::OutInt | NativeArg::OutFloat | NativeArg::OutVector => {
                out_ptrs.push(slots.len());
                slots.push(0);
            }
        }
    }
    (slots, out_ptrs)
}

/// The float in the low half of a slot.
pub fn slot_f32(slot: u64) -> f32 {
    f32::from_bits(slot as u32)
}

/// The vector in two slots (`x, y` then `z`).
pub fn slots_vector(a: u64, b: u64) -> [f32; 3] {
    [slot_f32(a), slot_f32(a >> 32), slot_f32(b)]
}

fn lua_arg(lua_v: &Value) -> mlua::Result<NativeArg> {
    Ok(match lua_v {
        Value::Nil => NativeArg::Int(0),
        Value::Boolean(b) => NativeArg::Int(i64::from(*b)),
        Value::Integer(i) => NativeArg::Int(*i),
        Value::Number(n) => NativeArg::Float(*n as f32),
        Value::String(s) => {
            let s = s.to_str()?.to_owned();
            if s.len() > MAX_NATIVE_STRING_ARG || s.contains('\0') {
                return Err(mlua::Error::RuntimeError(
                    "native string arguments are at most 4096 bytes, without NUL".to_owned(),
                ));
            }
            NativeArg::Str(s)
        }
        Value::Table(t) if t.raw_get::<bool>(HANDLE_KEY).unwrap_or(false) => NativeArg::Handle([
            t.raw_get::<i64>(1).unwrap_or(0) as u64,
            t.raw_get::<i64>(2).unwrap_or(0) as u64,
        ]),
        Value::Table(t) => {
            if let Ok(kind) = t.raw_get::<String>(POINTER_KEY) {
                match kind.as_str() {
                    "int" => NativeArg::OutInt,
                    "float" => NativeArg::OutFloat,
                    _ => NativeArg::OutVector,
                }
            } else {
                let c = |k: &str, i: i64| -> f32 {
                    t.raw_get::<f64>(k)
                        .or_else(|_| t.raw_get::<f64>(i))
                        .map_or(0.0, |v| v as f32)
                };
                NativeArg::Vector([c("x", 1), c("y", 2), c("z", 3)])
            }
        }
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "a native argument can't be a {}",
                other.type_name()
            )));
        }
    })
}

/// How a `InvokeNative*` variant returns the native's result.
#[derive(Clone, Copy)]
enum RetKind {
    Int,
    Float,
    Bool,
    Vector,
    Str,
    Handle,
}

fn push_vector(lua: &Lua, out: &mut Vec<Value>, v: [f32; 3]) -> mlua::Result<()> {
    let t = lua.create_table()?;
    t.set("x", v[0])?;
    t.set("y", v[1])?;
    t.set("z", v[2])?;
    out.push(Value::Table(t));
    Ok(())
}

impl LuaScriptRuntime {
    /// Installs `InvokeNative` and friends (client only) for a resource.
    pub(crate) fn install_natives(&self, globals: &Table, lua: &Lua) -> mlua::Result<()> {
        for (name, kind) in [
            ("InvokeNative", RetKind::Int),
            ("InvokeNativeFloat", RetKind::Float),
            ("InvokeNativeBool", RetKind::Bool),
            ("InvokeNativeVector", RetKind::Vector),
            ("InvokeNativeString", RetKind::Str),
            ("InvokeNativeHandle", RetKind::Handle),
        ] {
            let bridge = self.bridge.clone();
            globals.set(
                name,
                lua.create_function(move |lua, args: MultiValue| {
                    let mut it = args.into_iter();
                    let hash = it.next().as_ref().and_then(native_hash).ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "the first argument is the native's hash (integer or \"0x...\")"
                                .to_owned(),
                        )
                    })?;
                    let rest: Vec<Value> = it.collect();
                    if rest.len() > MAX_NATIVE_CALL_ARGS {
                        return Err(mlua::Error::RuntimeError(format!(
                            "a native takes at most {MAX_NATIVE_CALL_ARGS} arguments"
                        )));
                    }
                    let native_args = rest.iter().map(lua_arg).collect::<mlua::Result<Vec<_>>>()?;
                    let pointers = native_args
                        .iter()
                        .filter(|a| {
                            matches!(a, NativeArg::OutInt | NativeArg::OutFloat | NativeArg::OutVector)
                        })
                        .count();
                    if pointers > MAX_NATIVE_POINTERS {
                        return Err(mlua::Error::RuntimeError(format!(
                            "a native call takes at most {MAX_NATIVE_POINTERS} PointerValue arguments"
                        )));
                    }
                    let host = bridge.lock_recover().native_host.clone().ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "game natives are not available here (client only, in game)".to_owned(),
                        )
                    })?;
                    let started = Instant::now();
                    let res = host(hash, &native_args, matches!(kind, RetKind::Str));
                    // Game code, not Lua: the watchdog counts Lua time only.
                    crate::sandbox::credit_trusted_native(started);
                    let res = res.map_err(mlua::Error::RuntimeError)?;
                    let mut out = Vec::with_capacity(1 + res.outs.len());
                    match kind {
                        RetKind::Int => out.push(Value::Integer(res.ret[0] as i64)),
                        RetKind::Float => out.push(Value::Number(f64::from(slot_f32(res.ret[0])))),
                        RetKind::Bool => out.push(Value::Boolean(res.ret[0] as u32 != 0)),
                        RetKind::Vector => {
                            push_vector(lua, &mut out, slots_vector(res.ret[0], res.ret[1]))?;
                        }
                        RetKind::Handle => {
                            let t = lua.create_table()?;
                            t.raw_set(HANDLE_KEY, true)?;
                            t.raw_set(1, res.ret[0] as i64)?;
                            t.raw_set(2, res.ret[1] as i64)?;
                            out.push(Value::Table(t));
                        }
                        RetKind::Str => out.push(match res.string {
                            Some(s) => Value::String(lua.create_string(&s)?),
                            None => Value::Nil,
                        }),
                    }
                    let mut outs = res.outs.iter();
                    for a in &native_args {
                        let v = match a {
                            NativeArg::OutInt => outs.next().map(|o| Value::Integer(o[0] as i64)),
                            NativeArg::OutFloat => {
                                outs.next().map(|o| Value::Number(f64::from(slot_f32(o[0]))))
                            }
                            NativeArg::OutVector => {
                                if let Some(o) = outs.next() {
                                    push_vector(lua, &mut out, slots_vector(o[0], o[1]))?;
                                }
                                None
                            }
                            _ => None,
                        };
                        if let Some(v) = v {
                            out.push(v);
                        }
                    }
                    Ok(MultiValue::from_iter(out))
                })?,
            )?;
        }
        for (name, kind) in [
            ("PointerValueInt", "int"),
            ("PointerValueFloat", "float"),
            ("PointerValueVector", "vector"),
        ] {
            globals.set(
                name,
                lua.create_function(move |lua, ()| {
                    let t = lua.create_table()?;
                    t.raw_set(POINTER_KEY, kind)?;
                    Ok(t)
                })?,
            )?;
        }
        {
            let bridge = self.bridge.clone();
            globals.set(
                "DoesNativeExist",
                lua.create_function(move |_, hash: Value| {
                    let Some(hash) = native_hash(&hash) else {
                        return Ok(false);
                    };
                    let lookup = bridge.lock_recover().native_lookup.clone();
                    Ok(lookup.and_then(|l| l(hash)).unwrap_or(false))
                })?,
            )?;
        }
        {
            let bridge = self.bridge.clone();
            globals.set(
                "GetNativeCount",
                lua.create_function(move |_, ()| Ok(bridge.lock_recover().native_count))?,
            )?;
        }
        Ok(())
    }

    /// Attaches (or clears) the client's native caller, its table lookup and the table's size.
    pub fn set_native_host(
        &self,
        host: Option<NativeHost>,
        lookup: Option<NativeLookup>,
        count: usize,
    ) {
        let mut br = self.bridge.lock_recover();
        br.native_host = host;
        br.native_lookup = lookup;
        br.native_count = count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_pack_into_slots() {
        let (slots, ptrs) = pack_args(&[
            NativeArg::Int(-1),
            NativeArg::Float(1.5),
            NativeArg::Vector([1.0, 2.0, 3.0]),
            NativeArg::Str("a".into()),
            NativeArg::OutInt,
        ]);
        assert_eq!(slots.len(), 6);
        assert_eq!(slots[0], u64::MAX);
        assert_eq!(slots[1], u64::from(1.5f32.to_bits()));
        assert_eq!(slots_vector(slots[2], slots[3]), [1.0, 2.0, 3.0]);
        assert_eq!(ptrs, [4, 5]);
    }

    #[test]
    fn handles_take_two_slots() {
        let (slots, ptrs) = pack_args(&[NativeArg::Handle([7, 9]), NativeArg::Int(1)]);
        assert_eq!(slots, [7, 9, 1]);
        assert!(ptrs.is_empty());
    }

    #[test]
    fn hashes_from_integers_and_hex() {
        let lua = Lua::new();
        let s = Value::String(lua.create_string("0x9DB903CF05D701C5").unwrap());
        assert_eq!(native_hash(&s), Some(0x9db9_03cf_05d7_01c5));
        assert_eq!(
            native_hash(&Value::Integer(0x9db9_03cf_05d7_01c5_u64 as i64)),
            Some(0x9db9_03cf_05d7_01c5)
        );
        assert_eq!(native_hash(&Value::Boolean(true)), None);
    }
}

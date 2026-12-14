//! Every game native by hash: a table built at attach time from the game image, and a
//! synchronous caller for client scripts (`InvokeNative` and friends).
//!
//! The image holds no hash-to-handler table (see `docs/game/natives.md`). Each handler carries
//! its own 64-bit hash, written with `mov rcx, imm64; mov [rax], rcx` (`48 B9 <hash> 48 89 08`)
//! on the path that answers "which native are you". [`NativeTable::scan`] walks the exception
//! directory (`.pdata`, one entry per function), reads the start of every function in an
//! executable section and keeps the functions with that write: hash -> handler. A hash two
//! functions claim is dropped as ambiguous. No address is hardcoded.
//!
//! [`invoke`] calls a handler the way the script VM does (`NativeCallContext`), only while the
//! client is inside the game's active script tick on this thread ([`ScriptTickScope`]).

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::CString;
use std::sync::OnceLock;

use americasm_script_lua::{NativeArg, NativeResult, pack_args};

use crate::native_invoker::NativeCallContext;
use crate::process_mem::{MAX_USER_ADDR, MIN_USER_ADDR, ProcessMemory};

/// Bytes read from the start of each function when looking for the hash write.
const HASH_SCAN_LEN: usize = 0x200;
/// Functions shorter than this can't be a handler with the hash path.
const MIN_HANDLER_LEN: usize = 0x20;
/// Argument slots given to every call: the script's arguments, then zeros, so a native that
/// reads more arguments than it was given reads zeros, not our stack.
const ARG_SLOTS: usize = 32;
/// Longest string read back for `InvokeNativeString`.
const MAX_RESULT_STRING: usize = 1024;
/// `IMAGE_SCN_MEM_EXECUTE`.
const SCN_EXECUTE: u32 = 0x2000_0000;

/// Hash -> handler address, built from the image.
#[derive(Debug, Default)]
pub struct NativeTable {
    by_hash: HashMap<u64, usize>,
    /// Hashes more than one function claimed (left out).
    pub ambiguous: usize,
    /// Functions in the exception directory.
    pub functions: usize,
}

/// An executable section: `[start, end)` as RVAs.
fn exec_sections<M: ProcessMemory>(mem: &M, base: usize) -> Option<Vec<(u32, u32)>> {
    let nt = base + mem.read_u32(base + 0x3c)? as usize;
    if mem.read_u32(nt)? != 0x0000_4550 {
        return None;
    }
    let sections = mem.read_u16(nt + 6)? as usize;
    let opt_size = mem.read_u16(nt + 20)? as usize;
    let first = nt + 24 + opt_size;
    let mut out = Vec::new();
    for i in 0..sections.min(96) {
        let s = first + i * 40;
        let vsize = mem.read_u32(s + 8)?;
        let rva = mem.read_u32(s + 12)?;
        let chars = mem.read_u32(s + 36)?;
        if chars & SCN_EXECUTE != 0 {
            out.push((rva, rva.saturating_add(vsize)));
        }
    }
    Some(out)
}

/// The hash a handler writes for itself, if `code` (the start of a function) has the write.
pub fn handler_hash_in(code: &[u8]) -> Option<u64> {
    code.windows(13).find_map(|w| {
        (w[0] == 0x48 && w[1] == 0xB9 && w[10] == 0x48 && w[11] == 0x89 && w[12] == 0x08).then(
            || {
                let mut raw = [0u8; 8];
                raw.copy_from_slice(&w[2..10]);
                u64::from_le_bytes(raw)
            },
        )
    })
}

impl NativeTable {
    /// Builds the table from the image mapped at `base`. `None` when the headers are unreadable.
    pub fn scan<M: ProcessMemory>(mem: &M, base: usize) -> Option<Self> {
        let nt = base + mem.read_u32(base + 0x3c)? as usize;
        if mem.read_u32(nt)? != 0x0000_4550 || mem.read_u16(nt + 24)? != 0x20b {
            return None;
        }
        // Optional header (PE32+): data directories at +112; the exception directory is #3.
        let dir = nt + 24 + 112 + 3 * 8;
        let pdata_rva = mem.read_u32(dir)? as usize;
        let pdata_size = mem.read_u32(dir + 4)? as usize;
        if pdata_rva == 0 || pdata_size < 12 {
            return None;
        }
        let execs = exec_sections(mem, base)?;
        let in_exec = |rva: u32| execs.iter().any(|(s, e)| rva >= *s && rva < *e);

        let mut table = Self::default();
        let mut seen: HashMap<u64, Option<usize>> = HashMap::new();
        let mut entries = vec![0u8; pdata_size - pdata_size % 12];
        if !mem.read_bytes(base + pdata_rva, &mut entries) {
            return None;
        }
        let mut code = [0u8; HASH_SCAN_LEN];
        for e in entries.chunks_exact(12) {
            let begin = u32::from_le_bytes([e[0], e[1], e[2], e[3]]);
            let end = u32::from_le_bytes([e[4], e[5], e[6], e[7]]);
            if begin == 0 || end <= begin || !in_exec(begin) {
                continue;
            }
            table.functions += 1;
            let len = ((end - begin) as usize).min(HASH_SCAN_LEN);
            if len < MIN_HANDLER_LEN || !mem.read_bytes(base + begin as usize, &mut code[..len]) {
                continue;
            }
            if let Some(hash) = handler_hash_in(&code[..len]) {
                let addr = base + begin as usize;
                match seen.get(&hash) {
                    None => {
                        seen.insert(hash, Some(addr));
                    }
                    Some(Some(prev)) if *prev != addr => {
                        seen.insert(hash, None);
                    }
                    _ => {}
                }
            }
        }
        for (hash, addr) in seen {
            match addr {
                Some(a) => {
                    table.by_hash.insert(hash, a);
                }
                None => table.ambiguous += 1,
            }
        }
        Some(table)
    }

    pub fn get(&self, hash: u64) -> Option<usize> {
        self.by_hash.get(&hash).copied()
    }

    pub fn len(&self) -> usize {
        self.by_hash.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_hash.is_empty()
    }
}

static TABLE: OnceLock<NativeTable> = OnceLock::new();

/// The table once [`build_in_background`] finished.
pub fn table() -> Option<&'static NativeTable> {
    TABLE.get()
}

/// Builds the table for the image at `base` on a background thread (once per process).
pub fn build_in_background(base: usize) {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("americasm-native-table".to_owned())
        .spawn(move || {
            let started = std::time::Instant::now();
            let mem = crate::process_mem::SelfProcessMemory::new();
            let table = NativeTable::scan(&mem, base).unwrap_or_default();
            crate::diag_log::log(
                "native_table",
                &format!(
                    "natives={} ambiguous={} functions={} ms={}",
                    table.len(),
                    table.ambiguous,
                    table.functions,
                    started.elapsed().as_millis()
                ),
            );
            let _ = TABLE.set(table);
        });
}

thread_local! {
    static IN_SCRIPT_TICK: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as inside the game's active script tick while it lives; natives are only
/// called inside one.
pub struct ScriptTickScope {
    prev: bool,
}

impl ScriptTickScope {
    pub fn enter(active: bool) -> Self {
        let prev = IN_SCRIPT_TICK.with(|c| c.replace(active));
        Self { prev }
    }
}

impl Drop for ScriptTickScope {
    fn drop(&mut self) {
        IN_SCRIPT_TICK.with(|c| c.set(self.prev));
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct Slot16([u64; 2]);

/// Calls the native `hash` with `args` (see `americasm_script_lua::natives_lua`).
pub fn invoke(hash: u64, args: &[NativeArg], want_string: bool) -> Result<NativeResult, String> {
    if !IN_SCRIPT_TICK.with(Cell::get) {
        return Err("game natives run only during the script tick".to_owned());
    }
    let table = table().ok_or_else(|| "the native table is still being built".to_owned())?;
    let handler = table
        .get(hash)
        .ok_or_else(|| format!("no game native with hash 0x{hash:016x}"))?;
    let (packed, ptr_slots) = pack_args(args);
    if packed.len() > ARG_SLOTS {
        return Err(format!("a native takes at most {ARG_SLOTS} argument slots"));
    }
    let strings: Vec<CString> = args
        .iter()
        .filter_map(|a| match a {
            NativeArg::Str(s) => Some(CString::new(s.as_str()).map_err(|_| "NUL in a string")),
            _ => None,
        })
        .collect::<Result<_, _>>()?;
    let out_count = args
        .iter()
        .filter(|a| {
            matches!(
                a,
                NativeArg::OutInt | NativeArg::OutFloat | NativeArg::OutVector
            )
        })
        .count();
    let mut outs = vec![Slot16::default(); out_count];
    let mut slots = [0u64; ARG_SLOTS];
    slots[..packed.len()].copy_from_slice(&packed);
    // Pointer slots in argument order: strings and out-buffers interleaved as the args are.
    let (mut si, mut oi) = (0usize, 0usize);
    let mut pi = ptr_slots.iter();
    for a in args {
        let addr = match a {
            NativeArg::Str(_) => {
                let p = strings[si].as_ptr() as u64;
                si += 1;
                p
            }
            NativeArg::OutInt | NativeArg::OutFloat | NativeArg::OutVector => {
                let p = outs[oi].0.as_mut_ptr() as u64;
                oi += 1;
                p
            }
            _ => continue,
        };
        if let Some(&slot) = pi.next() {
            slots[slot] = addr;
        }
    }
    let mut ret = Slot16Ret::default();
    let mut ctx = NativeCallContext {
        args: slots.as_ptr(),
        return_value: ret.0.as_mut_ptr(),
        arg_count: packed.len() as u32,
        return_count: 1,
        scratch_ptrs: [0; 4],
        scratch_vecs: [[0.0; 4]; 4],
    };
    type Handler = unsafe extern "C" fn(*mut NativeCallContext);
    // SAFETY: `handler` is a function the image's own exception directory lists, whose code
    // writes this hash for itself (a native handler); we are on the game's script thread inside
    // its active script tick (checked above), where the VM calls handlers the same way.
    unsafe {
        let f: Handler = std::mem::transmute::<usize, Handler>(handler);
        f(&mut ctx);
    }
    let string = if want_string {
        read_c_string(ret.0[0] as usize)
    } else {
        None
    };
    Ok(NativeResult {
        ret: ret.0,
        outs: outs.iter().map(|o| o.0).collect(),
        string,
    })
}

#[repr(C, align(16))]
#[derive(Default)]
struct Slot16Ret([u64; 4]);

fn read_c_string(addr: usize) -> Option<String> {
    if !(MIN_USER_ADDR..=MAX_USER_ADDR).contains(&addr) {
        return None;
    }
    let mem = crate::process_mem::SelfProcessMemory::new();
    let mut buf = [0u8; MAX_RESULT_STRING];
    let mut len = 0;
    while len < MAX_RESULT_STRING {
        let chunk = (MAX_RESULT_STRING - len).min(64);
        if !mem.read_bytes(addr + len, &mut buf[len..len + chunk]) {
            break;
        }
        if let Some(nul) = buf[len..len + chunk].iter().position(|&b| b == 0) {
            return Some(String::from_utf8_lossy(&buf[..len + nul]).into_owned());
        }
        len += chunk;
    }
    (len > 0).then(|| String::from_utf8_lossy(&buf[..len]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_mem::FakeMemory;

    /// A minimal PE32+ image at `base`: one executable section, a `.pdata` with the functions.
    fn image(base: usize, funcs: &[(u32, &[u8])]) -> FakeMemory {
        let mut m = FakeMemory::new();
        let nt = 0x80u32;
        m.write_u32(base + 0x3c, nt);
        m.write_u32(base + nt as usize, 0x0000_4550);
        m.write_u16(base + nt as usize + 6, 1); // one section
        m.write_u16(base + nt as usize + 20, 240); // optional header size
        m.write_u16(base + nt as usize + 24, 0x20b);
        let pdata_rva = 0x9000u32;
        let dir = base + nt as usize + 24 + 112 + 24;
        m.write_u32(dir, pdata_rva);
        m.write_u32(dir + 4, (funcs.len() * 12) as u32);
        let sec = base + nt as usize + 24 + 240;
        m.write_u32(sec + 8, 0x8000); // virtual size
        m.write_u32(sec + 12, 0x1000); // rva
        m.write_u32(sec + 36, SCN_EXECUTE);
        for (i, (rva, code)) in funcs.iter().enumerate() {
            let e = base + pdata_rva as usize + i * 12;
            m.write_u32(e, *rva);
            m.write_u32(e + 4, *rva + code.len() as u32);
            m.write_u32(e + 8, 0); // unwind info
            m.write_bytes(base + *rva as usize, code);
        }
        m
    }

    fn handler_code(hash: u64) -> Vec<u8> {
        let mut c = vec![0x90u8; 0xa0];
        c.extend([0x48, 0xB9]);
        c.extend(hash.to_le_bytes());
        c.extend([0x48, 0x89, 0x08, 0xC3]);
        c
    }

    #[test]
    fn scan_maps_hashes_and_drops_ambiguous_ones() {
        let base = 0x1_4000_0000usize;
        let a = handler_code(0x1111);
        let b = handler_code(0x2222);
        let dup1 = handler_code(0x3333);
        let dup2 = handler_code(0x3333);
        let plain = vec![0x90u8; 0x40];
        let m = image(
            base,
            &[
                (0x1000, &a),
                (0x1400, &b),
                (0x1800, &dup1),
                (0x1c00, &dup2),
                (0x2000, &plain),
            ],
        );
        let t = NativeTable::scan(&m, base).expect("scan");
        assert_eq!(t.functions, 5);
        assert_eq!(t.get(0x1111), Some(base + 0x1000));
        assert_eq!(t.get(0x2222), Some(base + 0x1400));
        assert_eq!(t.get(0x3333), None);
        assert_eq!((t.len(), t.ambiguous), (2, 1));
    }

    #[test]
    fn natives_refuse_outside_the_script_tick() {
        let err = invoke(0x1111, &[], false).unwrap_err();
        assert!(err.contains("script tick"), "{err}");
        let _scope = ScriptTickScope::enter(true);
        // Inside a tick but with no table built in this test process.
        if table().is_none() {
            assert!(
                invoke(0x1111, &[], false)
                    .unwrap_err()
                    .contains("being built")
            );
        }
    }

    #[test]
    fn hash_write_is_found_anywhere_in_the_scanned_start() {
        assert_eq!(handler_hash_in(&handler_code(0xabcdef)), Some(0xabcdef));
        assert_eq!(
            handler_hash_in(&[0x48, 0xB9, 1, 2, 3, 4, 5, 6, 7, 8, 0x48, 0x89, 0x09]),
            None
        );
    }
}

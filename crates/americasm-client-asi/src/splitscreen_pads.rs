//! Opt-in 1-PC Splitscreen XInput IAT Isolation (`AMERICASM_PAD_INDEX=0..3|none|all`).
//!
//! Allows running two local multiplayer clients side-by-side on a single Windows PC with dedicated
//! gamepads (or one gamepad + one keyboard/mouse) by cleanly intercepting ONLY the host executable's
//! PE32+ Import Address Table (IAT) entries for `XInputGetState` and `XInputSetState`.
//!
//! - Unset or `all`: leaves host XInput imports 100% untouched (default).
//! - `0`..=`3`: maps host queries for controller slot `0` to the chosen physical XInput slot, and
//!   returns `ERROR_DEVICE_NOT_CONNECTED` (`1167`) for slots `1..=3`.
//! - `none` / `mnk`: reports `ERROR_DEVICE_NOT_CONNECTED` for all slots (mouse & keyboard client).
//!
//! Never modifies any mapped title code — only pointer-sized IAT slots in the host executable, with
//! full restore support via [`uninstall_pad_isolation`].

#![deny(unsafe_op_in_unsafe_fn)]

/// Environment variable selecting opt-in splitscreen XInput controller isolation (`0..=3`, `none`, `all`).
pub const SPLITSCREEN_PAD_ENV: &str = "AMERICASM_PAD_INDEX";

/// Win32 `ERROR_DEVICE_NOT_CONNECTED` returned for isolated/hidden XInput controller slots.
pub const XINPUT_ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

/// Opt-in controller isolation policy for a local client instance.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum PadIsolationPolicy {
    /// Default: leave host XInput imports untouched.
    #[default]
    All,
    /// Hide all XInput controllers (dedicated mouse & keyboard instance).
    None,
    /// Expose only physical XInput slot `0..=3` as virtual slot `0`.
    SingleSlot(u32),
}

/// Parses `AMERICASM_PAD_INDEX` values (`""` / `"all"`, `"none"` / `"mnk"`, or `"0"`..=`"3"`).
pub fn parse_pad_policy(raw: &str) -> Result<PadIsolationPolicy, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "all" => Ok(PadIsolationPolicy::All),
        "none" | "mnk" => Ok(PadIsolationPolicy::None),
        s => match s.parse::<u32>() {
            Ok(slot) if slot < 4 => Ok(PadIsolationPolicy::SingleSlot(slot)),
            _ => Err(format!(
                "invalid {SPLITSCREEN_PAD_ENV} value {raw:?} (expected 0..=3, none, or all)"
            )),
        },
    }
}

/// Reads [`SPLITSCREEN_PAD_ENV`] and parses the requested [`PadIsolationPolicy`].
pub fn policy_from_env() -> Result<PadIsolationPolicy, String> {
    match std::env::var(SPLITSCREEN_PAD_ENV) {
        Ok(val) => parse_pad_policy(&val),
        Err(_) => Ok(PadIsolationPolicy::All),
    }
}

/// Pure slot remapping rule applied by the XInput IAT wrapper:
/// - `All` -> passes `queried_slot` straight through (`Some(queried_slot)`).
/// - `None` -> hides every slot (`None` -> `ERROR_DEVICE_NOT_CONNECTED`).
/// - `SingleSlot(chosen)` -> maps virtual slot `0` to `Some(chosen)`, hides slots `1..=3` (`None`).
#[inline]
pub const fn remap_xinput_slot(policy: PadIsolationPolicy, queried_slot: u32) -> Option<u32> {
    match policy {
        PadIsolationPolicy::All => Some(queried_slot),
        PadIsolationPolicy::None => None,
        PadIsolationPolicy::SingleSlot(chosen) => {
            if queried_slot == 0 && chosen < 4 {
                Some(chosen)
            } else {
                None
            }
        }
    }
}

/// Located PE32+ Import Address Table slot for one named DLL symbol.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IatImportSlot {
    pub symbol: String,
    pub iat_rva: usize,
}

/// Bounds-checked, zero-panic PE32+ Import Address Table scanner.
///
/// Locates every named import in `symbol_names` imported from a DLL whose name starts with
/// `dll_prefix` (case-insensitive) inside a mapped PE32+ image (`image` offsets are RVAs).
/// Skips ordinal-only imports and strictly bounds descriptor/thunk walks.
pub fn find_pe_iat_imports(
    image: &[u8],
    dll_prefix: &str,
    symbol_names: &[&str],
) -> Vec<IatImportSlot> {
    let u16_at = |o: usize| -> Option<u16> {
        let s = image.get(o..o.checked_add(2)?)?;
        Some(u16::from_le_bytes([s[0], s[1]]))
    };
    let u32_at = |o: usize| -> Option<u32> {
        let s = image.get(o..o.checked_add(4)?)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let u64_at = |o: usize| -> Option<u64> {
        let s = image.get(o..o.checked_add(8)?)?;
        Some(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    };
    let read_cstr = |o: usize| -> Option<String> {
        let tail = image.get(o..)?;
        let capped = &tail[..tail.len().min(256)];
        let end = capped.iter().position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&capped[..end]).into_owned())
    };

    let mut out = Vec::new();
    if u16_at(0) != Some(0x5A4D) {
        return out;
    }
    let Some(nt) = u32_at(0x3C).map(|v| v as usize) else {
        return out;
    };
    if u32_at(nt) != Some(0x0000_4550) || u16_at(nt.saturating_add(24)) != Some(0x020B) {
        return out;
    }
    // Data Directory #1 (Imports) sits at PE32+ optional header (nt + 24) + 0x70 + 8 = nt + 0x90.
    let Some(imports_rva) = u32_at(nt.saturating_add(24 + 0x78)).map(|v| v as usize) else {
        return out;
    };
    if imports_rva == 0 {
        return out;
    }

    let prefix_lc = dll_prefix.to_ascii_lowercase();
    for desc_idx in 0..4096usize {
        let Some(d) = imports_rva.checked_add(desc_idx * 20) else {
            break;
        };
        let (Some(ilt_rva), Some(name_rva), Some(iat_rva)) = (
            u32_at(d),
            u32_at(d.saturating_add(12)),
            u32_at(d.saturating_add(16)),
        ) else {
            break;
        };
        if name_rva == 0 && iat_rva == 0 {
            break;
        }
        let Some(dll_name) = read_cstr(name_rva as usize) else {
            continue;
        };
        if !dll_name.to_ascii_lowercase().starts_with(&prefix_lc) {
            continue;
        }
        let lookup_rva = if ilt_rva != 0 { ilt_rva } else { iat_rva } as usize;
        for thunk_idx in 0..4096usize {
            let Some(entry_off) = lookup_rva.checked_add(thunk_idx * 8) else {
                break;
            };
            let Some(entry) = u64_at(entry_off) else {
                break;
            };
            if entry == 0 {
                break;
            }
            if (entry & (1u64 << 63)) != 0 {
                continue; // Ordinal import
            }
            let Some(hint_name_rva) = (entry as usize).checked_add(2) else {
                continue;
            };
            if let Some(sym) = read_cstr(hint_name_rva)
                && symbol_names.iter().any(|&wanted| wanted == sym)
                && let Some(slot_rva) = (iat_rva as usize).checked_add(thunk_idx * 8)
                && slot_rva.checked_add(8).is_some_and(|end| end <= image.len())
            {
                out.push(IatImportSlot {
                    symbol: sym,
                    iat_rva: slot_rva,
                });
            }
        }
    }
    out
}

/// Safe PE32+ Import Address Table scanner backed by [`crate::process_mem::ProcessMemory`].
///
/// Walks the PE header, section boundaries, and import descriptors strictly via guarded reads
/// (NEVER slicing the entire `SizeOfImage` virtual range across unmapped/guard section gaps).
pub fn find_pe_iat_imports_mem<M: crate::process_mem::ProcessMemory>(
    mem: &M,
    image_base: usize,
    image_size: usize,
    dll_prefix: &str,
    symbol_names: &[&str],
) -> Vec<IatImportSlot> {
    let read_u16 = |rva: usize| -> Option<u16> {
        if rva.checked_add(2)? > image_size {
            return None;
        }
        mem.read_u16(image_base.checked_add(rva)?)
    };
    let read_u32 = |rva: usize| -> Option<u32> {
        if rva.checked_add(4)? > image_size {
            return None;
        }
        mem.read_u32(image_base.checked_add(rva)?)
    };
    let read_u64 = |rva: usize| -> Option<u64> {
        if rva.checked_add(8)? > image_size {
            return None;
        }
        mem.read_u64(image_base.checked_add(rva)?)
    };
    let read_cstr = |rva: usize| -> Option<String> {
        if rva >= image_size {
            return None;
        }
        let mut bytes = Vec::with_capacity(32);
        let max_len = (image_size - rva).min(256);
        for i in 0..max_len {
            let b = mem.read_u8(image_base.checked_add(rva + i)?)?;
            if b == 0 {
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            bytes.push(b);
        }
        None
    };

    let mut out = Vec::new();
    if image_size < 0x100 || read_u16(0) != Some(0x5A4D) {
        return out;
    }
    let Some(nt) = read_u32(0x3C).map(|v| v as usize) else {
        return out;
    };
    if read_u32(nt) != Some(0x0000_4550) || read_u16(nt.saturating_add(24)) != Some(0x020B) {
        return out;
    }
    let Some(imports_rva) = read_u32(nt.saturating_add(24 + 0x78)).map(|v| v as usize) else {
        return out;
    };
    if imports_rva == 0 || imports_rva >= image_size {
        return out;
    }

    let prefix_lc = dll_prefix.to_ascii_lowercase();
    for desc_idx in 0..4096usize {
        let Some(d) = imports_rva.checked_add(desc_idx * 20) else {
            break;
        };
        let (Some(ilt_rva), Some(name_rva), Some(iat_rva)) = (
            read_u32(d),
            read_u32(d.saturating_add(12)),
            read_u32(d.saturating_add(16)),
        ) else {
            break;
        };
        if name_rva == 0 && iat_rva == 0 {
            break;
        }
        let Some(dll_name) = read_cstr(name_rva as usize) else {
            continue;
        };
        if !dll_name.to_ascii_lowercase().starts_with(&prefix_lc) {
            continue;
        }
        let lookup_rva = if ilt_rva != 0 { ilt_rva } else { iat_rva } as usize;
        for thunk_idx in 0..4096usize {
            let Some(entry_off) = lookup_rva.checked_add(thunk_idx * 8) else {
                break;
            };
            let Some(entry) = read_u64(entry_off) else {
                break;
            };
            if entry == 0 {
                break;
            }
            if (entry & (1u64 << 63)) != 0 {
                continue;
            }
            let Some(hint_name_rva) = (entry as usize).checked_add(2) else {
                continue;
            };
            if let Some(sym) = read_cstr(hint_name_rva)
                && symbol_names.iter().any(|&wanted| wanted == sym)
                && let Some(slot_rva) = (iat_rva as usize).checked_add(thunk_idx * 8)
                && slot_rva.checked_add(8).is_some_and(|end| end <= image_size)
            {
                out.push(IatImportSlot {
                    symbol: sym,
                    iat_rva: slot_rva,
                });
            }
        }
    }
    out
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod win64_iat {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::ProcessStatus::{GetModuleInformation, MODULEINFO};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    use super::{
        PadIsolationPolicy, XINPUT_ERROR_DEVICE_NOT_CONNECTED, find_pe_iat_imports_mem,
        remap_xinput_slot,
    };

    /// Encoded policy: `0..=3` = `SingleSlot(n)`, `4` = `None`, `u32::MAX` = `All` (pass-through).
    const POLICY_NONE: u32 = 4;
    const POLICY_ALL: u32 = u32::MAX;

    /// Maximum distinct host IAT slots tracked across multiple XInput DLL imports (e.g.
    /// `xinput1_4.dll` + `xinput9_1_0.dll`) for atomic rollback & full unload restoration.
    const MAX_PATCHED_IAT_SLOTS: usize = 16;

    type XInputGetStateFn = unsafe extern "system" fn(u32, *mut c_void) -> u32;
    type XInputSetStateFn = unsafe extern "system" fn(u32, *mut c_void) -> u32;

    static ACTIVE_POLICY: AtomicU32 = AtomicU32::new(POLICY_ALL);
    static ORIGINAL_GET_STATE: AtomicUsize = AtomicUsize::new(0);
    static ORIGINAL_SET_STATE: AtomicUsize = AtomicUsize::new(0);
    static PATCHED_SLOT_ADDRS: [AtomicUsize; MAX_PATCHED_IAT_SLOTS] =
        [const { AtomicUsize::new(0) }; MAX_PATCHED_IAT_SLOTS];
    static PATCHED_SLOT_ORIGS: [AtomicUsize; MAX_PATCHED_IAT_SLOTS] =
        [const { AtomicUsize::new(0) }; MAX_PATCHED_IAT_SLOTS];
    static XINPUT_QUERIES: AtomicU64 = AtomicU64::new(0);
    static XINPUT_ANSWERED: AtomicU64 = AtomicU64::new(0);

    fn encode_policy(policy: PadIsolationPolicy) -> u32 {
        match policy {
            PadIsolationPolicy::All => POLICY_ALL,
            PadIsolationPolicy::None => POLICY_NONE,
            PadIsolationPolicy::SingleSlot(n) => n.min(3),
        }
    }

    pub fn active_policy() -> PadIsolationPolicy {
        match ACTIVE_POLICY.load(Ordering::Acquire) {
            POLICY_ALL => PadIsolationPolicy::All,
            POLICY_NONE => PadIsolationPolicy::None,
            slot if slot < 4 => PadIsolationPolicy::SingleSlot(slot),
            _ => PadIsolationPolicy::All,
        }
    }

    pub fn xinput_queries_total() -> u64 {
        XINPUT_QUERIES.load(Ordering::Relaxed)
    }

    pub fn xinput_answered_total() -> u64 {
        XINPUT_ANSWERED.load(Ordering::Relaxed)
    }

    unsafe extern "system" fn xinput_get_state_shim(slot: u32, state: *mut c_void) -> u32 {
        americasm_hook::ffi_guard(
            "splitscreen_pads::xinput_get_state",
            XINPUT_ERROR_DEVICE_NOT_CONNECTED,
            || {
                XINPUT_QUERIES.fetch_add(1, Ordering::Relaxed);
                let real = ORIGINAL_GET_STATE.load(Ordering::Acquire);
                if real == 0 {
                    return XINPUT_ERROR_DEVICE_NOT_CONNECTED;
                }
                let Some(physical_slot) = remap_xinput_slot(active_policy(), slot) else {
                    return XINPUT_ERROR_DEVICE_NOT_CONNECTED;
                };
                // SAFETY: `real` is the host executable's original `XInputGetState` IAT target.
                let func: XInputGetStateFn = unsafe { core::mem::transmute(real) };
                let res = unsafe { func(physical_slot, state) };
                if res == 0 {
                    XINPUT_ANSWERED.fetch_add(1, Ordering::Relaxed);
                }
                res
            },
        )
    }

    unsafe extern "system" fn xinput_set_state_shim(slot: u32, vibration: *mut c_void) -> u32 {
        americasm_hook::ffi_guard(
            "splitscreen_pads::xinput_set_state",
            XINPUT_ERROR_DEVICE_NOT_CONNECTED,
            || {
                let real = ORIGINAL_SET_STATE.load(Ordering::Acquire);
                if real == 0 {
                    return XINPUT_ERROR_DEVICE_NOT_CONNECTED;
                }
                let Some(physical_slot) = remap_xinput_slot(active_policy(), slot) else {
                    return XINPUT_ERROR_DEVICE_NOT_CONNECTED;
                };
                // SAFETY: `real` is the host executable's original `XInputSetState` IAT target.
                let func: XInputSetStateFn = unsafe { core::mem::transmute(real) };
                unsafe { func(physical_slot, vibration) }
            },
        )
    }

    /// Atomically writes `new_val` into an aligned 8-byte IAT slot at `slot_addr` under
    /// `VirtualProtect(PAGE_READWRITE)` and restores the previous page protection.
    unsafe fn write_iat_slot_atomic(slot_addr: usize, new_val: usize) -> Result<usize, String> {
        let slot_ptr = slot_addr as *mut usize;
        let mut old_prot = 0u32;
        // SAFETY: caller validated `slot_addr` is an aligned 8-byte IAT entry inside the host PE.
        unsafe {
            if VirtualProtect(
                slot_ptr as *const c_void,
                core::mem::size_of::<usize>(),
                PAGE_READWRITE,
                &mut old_prot,
            ) == 0
            {
                return Err(format!("VirtualProtect failed at 0x{slot_addr:x}"));
            }
            let atomic_slot = AtomicUsize::from_ptr(slot_ptr);
            let prev = atomic_slot.load(Ordering::Acquire);
            if prev != new_val {
                atomic_slot.store(new_val, Ordering::Release);
            }
            let _ = VirtualProtect(
                slot_ptr as *const c_void,
                core::mem::size_of::<usize>(),
                old_prot,
                &mut old_prot,
            );
            Ok(prev)
        }
    }

    fn record_patched_slot(slot_addr: usize, orig_addr: usize) -> Result<(), String> {
        for i in 0..MAX_PATCHED_IAT_SLOTS {
            let cur = PATCHED_SLOT_ADDRS[i].load(Ordering::Acquire);
            if cur == slot_addr {
                return Ok(());
            }
            if cur == 0
                && PATCHED_SLOT_ADDRS[i]
                    .compare_exchange(0, slot_addr, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                PATCHED_SLOT_ORIGS[i].store(orig_addr, Ordering::Release);
                return Ok(());
            }
        }
        Err(format!(
            "exceeded MAX_PATCHED_IAT_SLOTS ({MAX_PATCHED_IAT_SLOTS})"
        ))
    }

    /// Patches the host executable's `XInputGetState`/`XInputSetState` IAT slots for `policy`.
    /// When `policy == PadIsolationPolicy::All`, leaves host imports untouched and returns `Ok(0)`.
    pub fn install_pad_isolation(policy: PadIsolationPolicy) -> Result<usize, String> {
        if policy == PadIsolationPolicy::All {
            ACTIVE_POLICY.store(POLICY_ALL, Ordering::Release);
            return Ok(0);
        }

        // SAFETY: querying the host process's own main executable image.
        let base = unsafe { GetModuleHandleW(core::ptr::null()) } as usize;
        if base == 0 {
            return Err("GetModuleHandleW(null) returned null".to_owned());
        }
        let mut info: MODULEINFO = unsafe { core::mem::zeroed() };
        let ok = unsafe {
            GetModuleInformation(
                GetCurrentProcess(),
                base as *mut c_void,
                &mut info,
                core::mem::size_of::<MODULEINFO>() as u32,
            )
        };
        if ok == 0 || info.SizeOfImage < 0x100 {
            return Err("GetModuleInformation failed for host executable".to_owned());
        }

        // Walk PE headers & IAT strictly via `SelfProcessMemory` (never slicing full SizeOfImage).
        let mem = crate::process_mem::SelfProcessMemory::new();
        let slots = find_pe_iat_imports_mem(
            &mem,
            base,
            info.SizeOfImage as usize,
            "xinput",
            &["XInputGetState", "XInputSetState"],
        );
        if !slots.iter().any(|s| s.symbol == "XInputGetState") {
            return Err(format!(
                "host executable does not import XInputGetState (found {} slots)",
                slots.len()
            ));
        }
        if slots.len() > MAX_PATCHED_IAT_SLOTS {
            return Err(format!(
                "host executable imports {} XInput slots (cap {MAX_PATCHED_IAT_SLOTS})",
                slots.len()
            ));
        }

        let mut patched_this_call: Vec<(usize, usize)> = Vec::with_capacity(slots.len());
        for entry in &slots {
            let Some(slot_addr) = base.checked_add(entry.iat_rva) else {
                rollback_slots(&patched_this_call);
                return Err("IAT slot address overflow".to_owned());
            };
            if slot_addr % core::mem::align_of::<usize>() != 0
                || !crate::discovery::is_readable_range(slot_addr, core::mem::size_of::<usize>())
            {
                rollback_slots(&patched_this_call);
                return Err(format!("unreadable/misaligned IAT slot 0x{slot_addr:x}"));
            }
            let (shim_addr, orig_cell) = if entry.symbol == "XInputGetState" {
                (
                    xinput_get_state_shim as XInputGetStateFn as usize,
                    &ORIGINAL_GET_STATE,
                )
            } else {
                (
                    xinput_set_state_shim as XInputSetStateFn as usize,
                    &ORIGINAL_SET_STATE,
                )
            };

            let prev = match unsafe { write_iat_slot_atomic(slot_addr, shim_addr) } {
                Ok(p) => p,
                Err(err) => {
                    rollback_slots(&patched_this_call);
                    return Err(format!("{}: {err}", entry.symbol));
                }
            };
            if prev != shim_addr {
                let _ = orig_cell.compare_exchange(0, prev, Ordering::AcqRel, Ordering::Acquire);
                if let Err(err) = record_patched_slot(slot_addr, prev) {
                    let _ = unsafe { write_iat_slot_atomic(slot_addr, prev) };
                    rollback_slots(&patched_this_call);
                    return Err(err);
                }
                patched_this_call.push((slot_addr, prev));
            }
        }

        // Only activate the policy AFTER every IAT slot succeeded!
        ACTIVE_POLICY.store(encode_policy(policy), Ordering::Release);

        let patched = slots.len();
        crate::diag_log::log(
            "splitscreen_pads",
            &format!("installed policy={policy:?} iat_slots={patched}"),
        );
        Ok(patched)
    }

    fn rollback_slots(patched: &[(usize, usize)]) {
        for &(slot_addr, orig_addr) in patched.iter().rev() {
            let _ = unsafe { write_iat_slot_atomic(slot_addr, orig_addr) };
            for i in 0..MAX_PATCHED_IAT_SLOTS {
                if PATCHED_SLOT_ADDRS[i].load(Ordering::Acquire) == slot_addr {
                    PATCHED_SLOT_ADDRS[i].store(0, Ordering::Release);
                    PATCHED_SLOT_ORIGS[i].store(0, Ordering::Release);
                }
            }
        }
    }

    /// Restores EVERY patched host XInput IAT slot back to its original pointer cleanly.
    pub fn uninstall_pad_isolation() {
        ACTIVE_POLICY.store(POLICY_ALL, Ordering::Release);
        for i in 0..MAX_PATCHED_IAT_SLOTS {
            let slot_addr = PATCHED_SLOT_ADDRS[i].swap(0, Ordering::AcqRel);
            let orig_addr = PATCHED_SLOT_ORIGS[i].swap(0, Ordering::AcqRel);
            if slot_addr != 0 && orig_addr != 0 {
                let _ = unsafe { write_iat_slot_atomic(slot_addr, orig_addr) };
            }
        }
    }
}

/// Applies opt-in splitscreen XInput IAT isolation from [`SPLITSCREEN_PAD_ENV`].
/// Returns `Ok(0)` without touching the IAT when the environment variable is unset or `"all"`.
pub fn install_from_env() -> Result<usize, String> {
    let policy = policy_from_env()?;
    install_pad_isolation(policy)
}

/// Applies the requested [`PadIsolationPolicy`] to the host executable's XInput IAT entries.
pub fn install_pad_isolation(policy: PadIsolationPolicy) -> Result<usize, String> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win64_iat::install_pad_isolation(policy)
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = policy;
        Ok(0)
    }
}

/// Restores original host XInput IAT entries if previously patched.
pub fn uninstall_pad_isolation() {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win64_iat::uninstall_pad_isolation();
    }
}

/// Returns the active [`PadIsolationPolicy`].
pub fn active_policy() -> PadIsolationPolicy {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win64_iat::active_policy()
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        PadIsolationPolicy::All
    }
}

/// Total `XInputGetState` calls intercepted by the splitscreen IAT wrapper.
pub fn xinput_queries_total() -> u64 {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win64_iat::xinput_queries_total()
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        0
    }
}

/// Total `XInputGetState` calls that returned a connected controller (`ERROR_SUCCESS`).
pub fn xinput_answered_total() -> u64 {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win64_iat::xinput_answered_total()
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pad_isolation_policy_and_remaps_slots_cleanly() {
        assert_eq!(parse_pad_policy(""), Ok(PadIsolationPolicy::All));
        assert_eq!(parse_pad_policy("ALL"), Ok(PadIsolationPolicy::All));
        assert_eq!(parse_pad_policy("none"), Ok(PadIsolationPolicy::None));
        assert_eq!(parse_pad_policy("MNK"), Ok(PadIsolationPolicy::None));
        assert_eq!(parse_pad_policy(" 0 "), Ok(PadIsolationPolicy::SingleSlot(0)));
        assert_eq!(parse_pad_policy("3"), Ok(PadIsolationPolicy::SingleSlot(3)));
        assert!(parse_pad_policy("4").is_err());
        assert!(parse_pad_policy("-1").is_err());
        assert!(parse_pad_policy("gamepad").is_err());

        // SingleSlot(2): virtual slot 0 -> physical slot 2; slots 1..=3 hidden!
        let p = PadIsolationPolicy::SingleSlot(2);
        assert_eq!(remap_xinput_slot(p, 0), Some(2));
        assert_eq!(remap_xinput_slot(p, 1), None);
        assert_eq!(remap_xinput_slot(p, 2), None);
        assert_eq!(remap_xinput_slot(p, 3), None);

        // None (mouse & keyboard): all slots hidden
        for s in 0..4 {
            assert_eq!(remap_xinput_slot(PadIsolationPolicy::None, s), None);
            assert_eq!(remap_xinput_slot(PadIsolationPolicy::All, s), Some(s));
        }
    }

    fn build_synthetic_pe_with_xinput_iat() -> Vec<u8> {
        let mut m = vec![0u8; 0x1000];
        let w16 = |b: &mut [u8], o: usize, v: u16| b[o..o + 2].copy_from_slice(&v.to_le_bytes());
        let w32 = |b: &mut [u8], o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
        let w64 = |b: &mut [u8], o: usize, v: u64| b[o..o + 8].copy_from_slice(&v.to_le_bytes());
        let ws = |b: &mut [u8], o: usize, s: &str| b[o..o + s.len()].copy_from_slice(s.as_bytes());

        w16(&mut m, 0x00, 0x5A4D);
        w32(&mut m, 0x3C, 0x80);
        w32(&mut m, 0x80, 0x0000_4550);
        w16(&mut m, 0x80 + 24, 0x020B);
        // Import directory RVA at opt + 0x78
        w32(&mut m, 0x80 + 24 + 0x78, 0x200);

        // Descriptor 0: KERNEL32.dll
        w32(&mut m, 0x200, 0x300); // ILT
        w32(&mut m, 0x200 + 12, 0x500); // Name
        w32(&mut m, 0x200 + 16, 0x340); // IAT

        // Descriptor 1: XINPUT1_4.dll
        w32(&mut m, 0x214, 0x380); // ILT
        w32(&mut m, 0x214 + 12, 0x520); // Name
        w32(&mut m, 0x214 + 16, 0x3C0); // IAT

        ws(&mut m, 0x500, "KERNEL32.dll");
        ws(&mut m, 0x520, "XINPUT1_4.dll");

        w64(&mut m, 0x300, 0x600);
        ws(&mut m, 0x602, "Sleep");

        // XInput thunks: [0] XInputSetState, [1] ordinal 100 (skipped), [2] XInputGetState
        w64(&mut m, 0x380, 0x620);
        w64(&mut m, 0x388, (1u64 << 63) | 100);
        w64(&mut m, 0x390, 0x640);
        ws(&mut m, 0x622, "XInputSetState");
        ws(&mut m, 0x642, "XInputGetState");
        m
    }

    #[test]
    fn pe_iat_scanner_finds_xinput_slots_and_handles_malformed_buffers() {
        let pe = build_synthetic_pe_with_xinput_iat();
        let found = find_pe_iat_imports(&pe, "xinput", &["XInputGetState", "XInputSetState"]);
        assert_eq!(
            found,
            vec![
                IatImportSlot {
                    symbol: "XInputSetState".to_owned(),
                    iat_rva: 0x3C0,
                },
                IatImportSlot {
                    symbol: "XInputGetState".to_owned(),
                    iat_rva: 0x3D0,
                },
            ]
        );
        assert!(find_pe_iat_imports(&pe, "user32", &["XInputGetState"]).is_empty());
        assert!(find_pe_iat_imports(&pe[..0x80], "xinput", &["XInputGetState"]).is_empty());
        assert!(find_pe_iat_imports(&[0u8; 32], "xinput", &["XInputGetState"]).is_empty());

        // ProcessMemory-backed scanner handles sparse unmapped PE gaps without slicing SizeOfImage!
        let mut mem = crate::process_mem::FakeMemory::new();
        let base = 0x1_4000_0000usize;
        mem.write_bytes(base, &pe);
        // Unmap an unused gap inside the synthetic image to simulate an unmapped inter-section hole.
        mem.remove_range(base + 0x700, 0x200);
        let found_mem = find_pe_iat_imports_mem(
            &mem,
            base,
            pe.len(),
            "xinput",
            &["XInputGetState", "XInputSetState"],
        );
        assert_eq!(found_mem, found);

        // Out-of-bounds IAT slot (`slot_rva + 8 > image.len()`) is rejected cleanly.
        let mut bad_iat = pe.clone();
        bad_iat[0x214 + 16..0x214 + 20].copy_from_slice(&0xFFC_u32.to_le_bytes());
        assert!(
            find_pe_iat_imports(&bad_iat, "xinput", &["XInputGetState", "XInputSetState"])
                .is_empty()
        );
    }
}

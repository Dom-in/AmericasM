//! Versioned C-ABI [`HostAbi`] handoff contract for emulator forks.
//!
//! Any emulator fork can optionally call `cta_mp_init_host_abi(&abi)` to supply:
//! - `module_base` / `module_size` (optional; `0` falls back seamlessly to PEB/VAD discovery!)
//! - `register_tick_cb` (optional host tick hook callback)
//! - `near_alloc` (optional ±2 GiB trampoline allocator)
//! - `data_mp_dir_utf8` / `data_mp_dir_len` (optional explicit MP data directory, strictly isolated from SP `data\`)

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Current binary layout version of [`HostAbi`].
pub const CTA_HOST_ABI_VERSION: u32 = 1;

/// Environment variable set by a host fork that already renders its own built-in MP UI.
pub const ENV_HOST_UI_ACTIVE: &str = "CTA_MP_HOST_UI_ACTIVE";

/// Explicit runtime flag set via `cta_mp_set_host_ui_active(true)` by a host fork with built-in UI.
static HOST_UI_ACTIVE_FLAG: AtomicBool = AtomicBool::new(false);

/// Marks whether the host emulator fork already renders its own built-in MP UI.
pub fn set_host_ui_active(active: bool) {
    HOST_UI_ACTIVE_FLAG.store(active, Ordering::Release);
}

/// Returns `true` if the host fork renders its own built-in MP UI (via `CTA_MP_HOST_UI_ACTIVE`
/// env var or `cta_mp_set_host_ui_active(true)`), keeping the standalone overlay idle.
pub fn is_host_ui_active() -> bool {
    is_host_ui_active_with_env(
        std::env::var(ENV_HOST_UI_ACTIVE).ok().as_deref(),
        HOST_UI_ACTIVE_FLAG.load(Ordering::Acquire),
    )
}

/// Pure testable helper for [`is_host_ui_active`].
pub fn is_host_ui_active_with_env(env_val: Option<&str>, flag: bool) -> bool {
    if flag {
        return true;
    }
    matches!(
        env_val.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

/// Optional host-supplied tick registration callback (`cb(user)` invoked once per game tick).
pub type HostRegisterTickFn = unsafe extern "C" fn(cb: extern "C" fn(usize), user: usize) -> bool;

/// Optional host-supplied ±2 GiB near trampoline memory allocator.
pub type HostNearAllocFn = unsafe extern "C" fn(near_target: usize, size: usize) -> *mut u8;

/// Structured, versioned C-ABI descriptor passed by an emulator host into `cta_mp_init_host_abi`.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct HostAbi {
    /// Must equal [`CTA_HOST_ABI_VERSION`].
    pub abi_version: u32,
    /// Must be `>= size_of::<HostAbi>() as u32` (enables forward-compatible extensions).
    pub struct_size: u32,
    /// Optional mapped title PE image base (`0` = fall back to automatic PEB/VAD discovery).
    pub module_base: usize,
    /// Optional mapped title PE image size in bytes (`0` = fall back to PEB/VAD discovery).
    pub module_size: usize,
    /// Optional host-provided tick callback registration.
    pub register_tick_cb: Option<HostRegisterTickFn>,
    /// Optional host-provided ±2 GiB trampoline allocator.
    pub near_alloc: Option<HostNearAllocFn>,
    /// Optional UTF-8 path to the isolated MP data directory (NEVER singleplayer `data\`).
    pub data_mp_dir_utf8: *const u8,
    /// Byte length of `data_mp_dir_utf8` (`0` if omitted).
    pub data_mp_dir_len: usize,
}

/// Validated, safe Rust view of a [`HostAbi`] descriptor.
#[derive(Clone, Debug, Default)]
pub struct ValidatedHostAbi {
    pub module_base: Option<(usize, usize)>,
    pub register_tick_cb: Option<HostRegisterTickFn>,
    pub near_alloc: Option<HostNearAllocFn>,
    pub data_mp_dir: Option<PathBuf>,
}

/// Leading 8-byte ABI header read BEFORE dereferencing the full [`HostAbi`] struct so a smaller
/// or truncated caller buffer cannot cause an out-of-bounds read.
#[repr(C)]
#[derive(Copy, Clone)]
struct HostAbiHeader {
    abi_version: u32,
    struct_size: u32,
}

/// Validates a raw C-ABI `HostAbi` pointer (`abi_version`, `struct_size`, bounded UTF-8 `data_mp_dir`).
///
/// Reads ONLY the leading 8-byte header (`abi_version`, `struct_size`) first, verifies
/// `struct_size >= size_of::<HostAbi>()` and page readability before reading the full struct.
///
/// # Safety
/// If `raw` is non-null, it must point to at least an 8-byte header (`abi_version`, `struct_size`),
/// and if `struct_size >= size_of::<HostAbi>()`, a readable `HostAbi` struct; if `data_mp_dir_utf8`
/// is non-null, it must be readable for `data_mp_dir_len` bytes.
pub unsafe fn validate_host_abi(raw: *const HostAbi) -> Result<ValidatedHostAbi, &'static str> {
    if raw.is_null() {
        return Err("HostAbi pointer is null");
    }
    let raw_addr = raw as usize;
    if !crate::discovery::is_readable_range(raw_addr, std::mem::size_of::<HostAbiHeader>()) {
        return Err("HostAbi header is not readable");
    }
    // SAFETY: verified leading 8-byte header is readable; read unaligned to avoid UB on misaligned callers.
    let hdr = unsafe { std::ptr::read_unaligned(raw.cast::<HostAbiHeader>()) };
    if hdr.abi_version != CTA_HOST_ABI_VERSION {
        return Err("unsupported HostAbi version");
    }
    if (hdr.struct_size as usize) < std::mem::size_of::<HostAbi>() {
        return Err("HostAbi struct_size too small");
    }
    if !crate::discovery::is_readable_range(raw_addr, std::mem::size_of::<HostAbi>()) {
        return Err("HostAbi struct is not readable");
    }
    // SAFETY: `struct_size >= size_of::<HostAbi>()` and full struct range is verified readable.
    let abi = unsafe { std::ptr::read_unaligned(raw) };
    if abi.data_mp_dir_len > 1024 {
        return Err("HostAbi data_mp_dir_len exceeds 1024 bytes");
    }
    if abi.data_mp_dir_utf8.is_null() && abi.data_mp_dir_len > 0 {
        return Err("HostAbi data_mp_dir_utf8 is null with non-zero length");
    }
    let data_mp_dir = if !abi.data_mp_dir_utf8.is_null() && abi.data_mp_dir_len > 0 {
        if !crate::discovery::is_readable_range(abi.data_mp_dir_utf8 as usize, abi.data_mp_dir_len)
        {
            return Err("HostAbi data_mp_dir_utf8 is not readable");
        }
        // SAFETY: validated non-null, readable, and bounded `<= 1024` bytes.
        let slice =
            unsafe { std::slice::from_raw_parts(abi.data_mp_dir_utf8, abi.data_mp_dir_len) };
        let s = std::str::from_utf8(slice).map_err(|_| "HostAbi data_mp_dir is not valid UTF-8")?;
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            let p = PathBuf::from(trimmed);
            if crate::sp_isolation::guard_mp_write_path(&p).is_err() {
                return Err("HostAbi data_mp_dir violates SP isolation");
            }
            Some(p)
        }
    } else {
        None
    };

    let module_base = if abi.module_base != 0 || abi.module_size != 0 {
        if abi.module_base < crate::process_mem::MIN_USER_ADDR
            || abi.module_size == 0
            || abi
                .module_base
                .checked_add(abi.module_size)
                .is_none_or(|end| end > crate::process_mem::MAX_USER_ADDR)
        {
            return Err("HostAbi invalid module_base/module_size");
        }
        Some((abi.module_base, abi.module_size))
    } else {
        None
    };

    Ok(ValidatedHostAbi {
        module_base,
        register_tick_cb: abi.register_tick_cb,
        near_alloc: abi.near_alloc,
        data_mp_dir,
    })
}

// =============================================================================
// Formal Host ABI v2 (`HostAbiV2`) Handshake & Legacy Env-Var Fallback
// =============================================================================

/// Magic tag identifying a [`HostAbiV2`] descriptor (`"AMH2"`).
pub const HOST_ABI_V2_MAGIC: u32 = 0x414D_4832;

/// Binary layout version of [`HostAbiV2`].
pub const CTA_HOST_ABI_V2_VERSION: u32 = 2;

/// Upper sanity ceiling on `HostAbiV2.struct_size` to reject corrupted callers.
pub const MAX_HOST_ABI_V2_STRUCT_SIZE: u32 = 4096;

/// Maximum UTF-8 byte length for `host_name`.
pub const MAX_HOST_NAME_LEN: usize = 128;

/// Maximum UTF-8 byte length for `host_version`.
pub const MAX_HOST_VERSION_LEN: usize = 64;

/// Maximum UTF-8 byte length for `data_mp_root`.
pub const MAX_DATA_MP_ROOT_LEN: usize = 1024;

/// Environment variables consulted when [`HostAbiV2`] is absent or incompatible.
pub const ENV_DATA_MP_ROOT: &str = "AMERICASM_DATA_MP_DIR";
pub const ENV_DX12_FRAMEGEN: &str = "AMERICASM_DX12_FRAMEGEN";
pub const ENV_HOST_NAME: &str = "AMERICASM_HOST_NAME";
pub const ENV_HOST_VERSION: &str = "AMERICASM_HOST_VERSION";

/// DirectX 12 frame-generation mode advertised by the host runtime so the overlay can pick the
/// appropriate Present/swapchain synchronization strategy.
#[repr(u32)]
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum Dx12FrameGenMode {
    #[default]
    Disabled = 0,
    Dlss = 1,
    Fsr = 2,
    Xess = 3,
    Custom = 4,
}

impl Dx12FrameGenMode {
    /// Parses a raw `u32` ABI discriminant cleanly, returning `Err` on unknown future values.
    pub const fn from_u32(raw: u32) -> Result<Self, &'static str> {
        match raw {
            0 => Ok(Self::Disabled),
            1 => Ok(Self::Dlss),
            2 => Ok(Self::Fsr),
            3 => Ok(Self::Xess),
            4 => Ok(Self::Custom),
            _ => Err("HostAbiV2 unknown dx12_framegen_mode"),
        }
    }

    /// Parses a legacy environment-variable value (`off|dlss|fsr|xess|custom`).
    pub fn parse_env(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "dlss" | "dlss-fg" => Self::Dlss,
            "2" | "fsr" | "fsr3" => Self::Fsr,
            "3" | "xess" => Self::Xess,
            "4" | "custom" => Self::Custom,
            _ => Self::Disabled,
        }
    }
}

/// Formal versioned C-ABI v2 descriptor passed by a compatible host runtime on startup.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct HostAbiV2 {
    /// Must equal [`HOST_ABI_V2_MAGIC`] (`0x414D_4832`).
    pub magic: u32,
    /// Must equal [`CTA_HOST_ABI_V2_VERSION`] (`2`).
    pub abi_version: u32,
    /// Must be `>= size_of::<HostAbiV2>() as u32` and `<= MAX_HOST_ABI_V2_STRUCT_SIZE`.
    pub struct_size: u32,
    /// DirectX 12 frame-generation mode discriminant ([`Dx12FrameGenMode`]).
    pub dx12_framegen_mode: u32,
    /// Non-zero when the host owns the multiplayer UI lock (standalone overlay yields).
    pub ui_lock_flag: u32,
    /// Reserved flags word (must be `0` in ABI v2.0).
    pub reserved_flags: u32,
    /// Optional UTF-8 host runtime name (e.g. `"PortWatch"`).
    pub host_name_utf8: *const u8,
    pub host_name_len: usize,
    /// Optional UTF-8 host runtime version string (e.g. `"2.4.1"`).
    pub host_version_utf8: *const u8,
    pub host_version_len: usize,
    /// Optional UTF-8 isolated multiplayer data directory (NEVER singleplayer `data\`).
    pub data_mp_root_utf8: *const u8,
    pub data_mp_root_len: usize,
    /// Optional host-provided ±2 GiB near trampoline allocator.
    pub near_alloc_fn: Option<HostNearAllocFn>,
    /// Optional mapped title PE image base (`0` = automatic PEB/VAD discovery).
    pub module_base: usize,
    /// Optional mapped title PE image size (`0` = automatic PEB/VAD discovery).
    pub module_size: usize,
    /// Optional host-provided per-tick callback registrar.
    pub register_tick_cb: Option<HostRegisterTickFn>,
}

/// Leading 12-byte ABI v2 header read BEFORE dereferencing the full [`HostAbiV2`] struct.
#[repr(C)]
#[derive(Copy, Clone)]
struct HostAbiV2Header {
    magic: u32,
    abi_version: u32,
    struct_size: u32,
}

/// Safe, validated Rust representation of a [`HostAbiV2`] handshake.
#[derive(Clone, Debug, Default)]
pub struct ValidatedHostAbiV2 {
    pub host_name: Option<String>,
    pub host_version: Option<String>,
    pub dx12_framegen_mode: Dx12FrameGenMode,
    pub ui_lock_active: bool,
    pub data_mp_root: Option<PathBuf>,
    pub near_alloc_fn: Option<HostNearAllocFn>,
    pub module_base: Option<(usize, usize)>,
    pub register_tick_cb: Option<HostRegisterTickFn>,
}

impl ValidatedHostAbiV2 {
    /// Converts this validated v2 handshake into the backwards-compatible v1 [`ValidatedHostAbi`]
    /// view for existing runtime startup paths.
    pub fn to_v1(&self) -> ValidatedHostAbi {
        ValidatedHostAbi {
            module_base: self.module_base,
            register_tick_cb: self.register_tick_cb,
            near_alloc: self.near_alloc_fn,
            data_mp_dir: self.data_mp_root.clone(),
        }
    }
}

/// Source from which the active host context was negotiated.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum HostAbiSource {
    /// Negotiated directly via a validated [`HostAbiV2`] struct.
    AbiV2,
    /// Degraded gracefully to legacy environment variables (`CTA_MP_HOST_UI_ACTIVE`, etc.).
    LegacyEnvFallback,
}

/// Resolved runtime host context produced by [`resolve_host_abi_v2_or_legacy_env`].
#[derive(Clone, Debug)]
pub struct ResolvedHostContext {
    pub source: HostAbiSource,
    pub abi: ValidatedHostAbiV2,
    /// Diagnostic reason when falling back from a rejected v2 descriptor, if any.
    pub fallback_reason: Option<String>,
}

/// Reads and validates an optional bounded UTF-8 string pointer from a C-ABI struct.
/// Rejects unreadable memory, lengths exceeding `max_len`, invalid UTF-8, or ASCII control chars.
unsafe fn read_bounded_abi_utf8(
    ptr: *const u8,
    len: usize,
    max_len: usize,
    field_name: &'static str,
) -> Result<Option<String>, &'static str> {
    if len > max_len {
        return Err(field_name);
    }
    if ptr.is_null() {
        return if len == 0 { Ok(None) } else { Err(field_name) };
    }
    if len == 0 {
        return Ok(None);
    }
    if !crate::discovery::is_readable_range(ptr as usize, len) {
        return Err(field_name);
    }
    // SAFETY: pointer is verified non-null, readable for `len` bytes, and `len <= max_len`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let text = std::str::from_utf8(bytes).map_err(|_| field_name)?;
    if text.chars().any(|c| c.is_control()) {
        return Err(field_name);
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_owned()))
    }
}

/// Validates a raw C-ABI [`HostAbiV2`] pointer with strict magic, version, struct-size, page
/// readability, and bounded UTF-8 checks.
///
/// # Safety
/// If `raw` is non-null, it must point to at least the 12-byte [`HostAbiV2Header`], and if
/// `struct_size >= size_of::<HostAbiV2>()`, a valid readable [`HostAbiV2`] struct.
pub unsafe fn validate_host_abi_v2(
    raw: *const HostAbiV2,
) -> Result<ValidatedHostAbiV2, &'static str> {
    if raw.is_null() {
        return Err("HostAbiV2 pointer is null");
    }
    let raw_addr = raw as usize;
    if !crate::discovery::is_readable_range(raw_addr, std::mem::size_of::<HostAbiV2Header>()) {
        return Err("HostAbiV2 header is not readable");
    }
    // SAFETY: leading 12-byte header verified readable; `read_unaligned` handles misaligned callers.
    let hdr = unsafe { std::ptr::read_unaligned(raw.cast::<HostAbiV2Header>()) };
    if hdr.magic != HOST_ABI_V2_MAGIC {
        return Err("HostAbiV2 invalid magic");
    }
    if hdr.abi_version != CTA_HOST_ABI_V2_VERSION {
        return Err("HostAbiV2 unsupported abi_version");
    }
    if (hdr.struct_size as usize) < std::mem::size_of::<HostAbiV2>()
        || hdr.struct_size > MAX_HOST_ABI_V2_STRUCT_SIZE
    {
        return Err("HostAbiV2 invalid struct_size");
    }
    if !crate::discovery::is_readable_range(raw_addr, std::mem::size_of::<HostAbiV2>()) {
        return Err("HostAbiV2 struct is not readable");
    }
    // SAFETY: full struct range verified readable and sized `>= size_of::<HostAbiV2>()`.
    let abi = unsafe { std::ptr::read_unaligned(raw) };
    if abi.reserved_flags != 0 {
        return Err("HostAbiV2 non-zero reserved_flags");
    }
    let dx12_framegen_mode = Dx12FrameGenMode::from_u32(abi.dx12_framegen_mode)?;

    let host_name = unsafe {
        read_bounded_abi_utf8(
            abi.host_name_utf8,
            abi.host_name_len,
            MAX_HOST_NAME_LEN,
            "HostAbiV2 invalid host_name",
        )?
    };
    let host_version = unsafe {
        read_bounded_abi_utf8(
            abi.host_version_utf8,
            abi.host_version_len,
            MAX_HOST_VERSION_LEN,
            "HostAbiV2 invalid host_version",
        )?
    };
    let data_mp_root = unsafe {
        read_bounded_abi_utf8(
            abi.data_mp_root_utf8,
            abi.data_mp_root_len,
            MAX_DATA_MP_ROOT_LEN,
            "HostAbiV2 invalid data_mp_root",
        )?
    }
    .map(PathBuf::from);
    if let Some(ref root) = data_mp_root
        && crate::sp_isolation::guard_mp_write_path(root).is_err()
    {
        return Err("HostAbiV2 data_mp_root violates SP isolation");
    }

    let module_base = if abi.module_base != 0 || abi.module_size != 0 {
        if abi.module_base < crate::process_mem::MIN_USER_ADDR
            || abi.module_size == 0
            || abi
                .module_base
                .checked_add(abi.module_size)
                .is_none_or(|end| end > crate::process_mem::MAX_USER_ADDR)
        {
            return Err("HostAbiV2 invalid module_base/module_size");
        }
        Some((abi.module_base, abi.module_size))
    } else {
        None
    };

    if let Some(f) = abi.near_alloc_fn {
        let addr = f as usize;
        if !(crate::process_mem::MIN_USER_ADDR..=crate::process_mem::MAX_USER_ADDR).contains(&addr)
        {
            return Err("HostAbiV2 invalid near_alloc_fn");
        }
    }
    if let Some(f) = abi.register_tick_cb {
        let addr = f as usize;
        if !(crate::process_mem::MIN_USER_ADDR..=crate::process_mem::MAX_USER_ADDR).contains(&addr)
        {
            return Err("HostAbiV2 invalid register_tick_cb");
        }
    }

    Ok(ValidatedHostAbiV2 {
        host_name,
        host_version,
        dx12_framegen_mode,
        ui_lock_active: abi.ui_lock_flag != 0,
        data_mp_root,
        near_alloc_fn: abi.near_alloc_fn,
        module_base,
        register_tick_cb: abi.register_tick_cb,
    })
}

/// Negotiates a [`ResolvedHostContext`] from an optional [`HostAbiV2`] validation outcome,
/// falling back gracefully to legacy environment variables when v2 is absent or incompatible.
pub fn resolve_host_abi_v2_or_legacy_env<F>(
    v2_result: Option<Result<ValidatedHostAbiV2, &'static str>>,
    env_lookup: F,
) -> ResolvedHostContext
where
    F: Fn(&str) -> Option<String>,
{
    let fallback_reason = match v2_result {
        Some(Ok(abi)) => {
            return ResolvedHostContext {
                source: HostAbiSource::AbiV2,
                abi,
                fallback_reason: None,
            };
        }
        Some(Err(reason)) => Some(reason.to_owned()),
        None => None,
    };

    let ui_lock_active =
        is_host_ui_active_with_env(env_lookup(ENV_HOST_UI_ACTIVE).as_deref(), false);
    let dx12_framegen_mode = env_lookup(ENV_DX12_FRAMEGEN)
        .as_deref()
        .map(Dx12FrameGenMode::parse_env)
        .unwrap_or_default();
    let host_name = env_lookup(ENV_HOST_NAME)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.len() <= MAX_HOST_NAME_LEN && !s.chars().any(char::is_control));
    let host_version = env_lookup(ENV_HOST_VERSION)
        .map(|s| s.trim().to_owned())
        .filter(|s| {
            !s.is_empty() && s.len() <= MAX_HOST_VERSION_LEN && !s.chars().any(char::is_control)
        });
    let data_mp_root = env_lookup(ENV_DATA_MP_ROOT)
        .map(|s| s.trim().to_owned())
        .filter(|s| {
            !s.is_empty() && s.len() <= MAX_DATA_MP_ROOT_LEN && !s.chars().any(char::is_control)
        })
        .map(PathBuf::from);

    ResolvedHostContext {
        source: HostAbiSource::LegacyEnvFallback,
        abi: ValidatedHostAbiV2 {
            host_name,
            host_version,
            dx12_framegen_mode,
            ui_lock_active,
            data_mp_root,
            near_alloc_fn: None,
            module_base: None,
            register_tick_cb: None,
        },
        fallback_reason,
    }
}

#[cfg(test)]
mod host_abi_v2_tests {
    use super::*;

    unsafe extern "C" fn dummy_near_alloc(_near: usize, _size: usize) -> *mut u8 {
        std::ptr::null_mut()
    }

    fn make_valid_v2(name: &str, ver: &str, root: &str) -> HostAbiV2 {
        HostAbiV2 {
            magic: HOST_ABI_V2_MAGIC,
            abi_version: CTA_HOST_ABI_V2_VERSION,
            struct_size: std::mem::size_of::<HostAbiV2>() as u32,
            dx12_framegen_mode: Dx12FrameGenMode::Fsr as u32,
            ui_lock_flag: 1,
            reserved_flags: 0,
            host_name_utf8: name.as_ptr(),
            host_name_len: name.len(),
            host_version_utf8: ver.as_ptr(),
            host_version_len: ver.len(),
            data_mp_root_utf8: root.as_ptr(),
            data_mp_root_len: root.len(),
            near_alloc_fn: Some(dummy_near_alloc),
            module_base: 0x0000_7FF7_0000_0000,
            module_size: 0x0400_0000,
            register_tick_cb: None,
        }
    }

    #[test]
    fn validates_well_formed_host_abi_v2_and_converts_to_v1() {
        let name = "PortWatch";
        let ver = "3.1.0";
        let root = r"C:\Games\AmericasM\data-mp";
        let raw = make_valid_v2(name, ver, root);
        let validated = unsafe { validate_host_abi_v2(&raw) }.expect("valid HostAbiV2");
        assert_eq!(validated.host_name.as_deref(), Some("PortWatch"));
        assert_eq!(validated.host_version.as_deref(), Some("3.1.0"));
        assert_eq!(validated.dx12_framegen_mode, Dx12FrameGenMode::Fsr);
        assert!(validated.ui_lock_active);
        assert_eq!(validated.data_mp_root, Some(PathBuf::from(root)));
        assert!(validated.near_alloc_fn.is_some());
        assert_eq!(
            validated.module_base,
            Some((0x0000_7FF7_0000_0000, 0x0400_0000))
        );

        let v1 = validated.to_v1();
        assert_eq!(v1.data_mp_dir, Some(PathBuf::from(root)));
        assert!(v1.near_alloc.is_some());
    }

    #[test]
    fn rejects_invalid_magic_version_bounds_framegen_and_control_chars() {
        let name = "PortWatch";
        let ver = "3.1.0";
        let root = r"C:\Games\data-mp";

        assert!(unsafe { validate_host_abi_v2(std::ptr::null()) }.is_err());

        let mut bad_magic = make_valid_v2(name, ver, root);
        bad_magic.magic = 0xDEAD_BEEF;
        assert_eq!(
            unsafe { validate_host_abi_v2(&bad_magic) }.err(),
            Some("HostAbiV2 invalid magic")
        );

        let mut bad_ver = make_valid_v2(name, ver, root);
        bad_ver.abi_version = 99;
        assert_eq!(
            unsafe { validate_host_abi_v2(&bad_ver) }.err(),
            Some("HostAbiV2 unsupported abi_version")
        );

        let mut bad_size = make_valid_v2(name, ver, root);
        bad_size.struct_size = 16;
        assert_eq!(
            unsafe { validate_host_abi_v2(&bad_size) }.err(),
            Some("HostAbiV2 invalid struct_size")
        );

        let mut bad_fg = make_valid_v2(name, ver, root);
        bad_fg.dx12_framegen_mode = 77;
        assert_eq!(
            unsafe { validate_host_abi_v2(&bad_fg) }.err(),
            Some("HostAbiV2 unknown dx12_framegen_mode")
        );

        let mut bad_len = make_valid_v2(name, ver, root);
        bad_len.host_name_len = MAX_HOST_NAME_LEN + 1;
        assert_eq!(
            unsafe { validate_host_abi_v2(&bad_len) }.err(),
            Some("HostAbiV2 invalid host_name")
        );

        let ctrl_name = "Host\nInjected";
        let bad_ctrl = make_valid_v2(ctrl_name, ver, root);
        assert_eq!(
            unsafe { validate_host_abi_v2(&bad_ctrl) }.err(),
            Some("HostAbiV2 invalid host_name")
        );

        // Non-zero reserved_flags rejected.
        let mut bad_flags = make_valid_v2(name, ver, root);
        bad_flags.reserved_flags = 1;
        assert_eq!(
            unsafe { validate_host_abi_v2(&bad_flags) }.err(),
            Some("HostAbiV2 non-zero reserved_flags")
        );

        // `(null, len > 0)` rejected instead of silently treated as None.
        let mut null_with_len = make_valid_v2(name, ver, root);
        null_with_len.host_name_utf8 = std::ptr::null();
        null_with_len.host_name_len = 5;
        assert_eq!(
            unsafe { validate_host_abi_v2(&null_with_len) }.err(),
            Some("HostAbiV2 invalid host_name")
        );

        // `module_base + module_size` overflow rejected.
        let mut overflow_mod = make_valid_v2(name, ver, root);
        overflow_mod.module_base = usize::MAX - 0x10;
        overflow_mod.module_size = 0x100;
        assert_eq!(
            unsafe { validate_host_abi_v2(&overflow_mod) }.err(),
            Some("HostAbiV2 invalid module_base/module_size")
        );

        // SP `\data\` path in `data_mp_root` rejected.
        let sp_root = r"C:\Games\Title\data";
        let bad_sp = make_valid_v2(name, ver, sp_root);
        assert_eq!(
            unsafe { validate_host_abi_v2(&bad_sp) }.err(),
            Some("HostAbiV2 data_mp_root violates SP isolation")
        );
    }

    #[test]
    fn falls_back_gracefully_to_legacy_env_vars_when_v2_absent_or_incompatible() {
        let env = |k: &str| match k {
            ENV_HOST_UI_ACTIVE => Some("1".to_owned()),
            ENV_DX12_FRAMEGEN => Some("dlss".to_owned()),
            ENV_HOST_NAME => Some("LegacyHost".to_owned()),
            ENV_HOST_VERSION => Some("1.9.4".to_owned()),
            ENV_DATA_MP_ROOT => Some(r"C:\MP\data-mp".to_owned()),
            _ => None,
        };

        let ctx = resolve_host_abi_v2_or_legacy_env(Some(Err("HostAbiV2 unsupported abi_version")), env);
        assert_eq!(ctx.source, HostAbiSource::LegacyEnvFallback);
        assert_eq!(
            ctx.fallback_reason.as_deref(),
            Some("HostAbiV2 unsupported abi_version")
        );
        assert!(ctx.abi.ui_lock_active);
        assert_eq!(ctx.abi.dx12_framegen_mode, Dx12FrameGenMode::Dlss);
        assert_eq!(ctx.abi.host_name.as_deref(), Some("LegacyHost"));
        assert_eq!(ctx.abi.host_version.as_deref(), Some("1.9.4"));
        assert_eq!(ctx.abi.data_mp_root, Some(PathBuf::from(r"C:\MP\data-mp")));
    }
}

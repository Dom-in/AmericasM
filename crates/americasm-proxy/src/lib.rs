//! Host-independent load path for `americasm.asi`.
//!
//! Some programs that run the title have no mod loader, or one that reads a folder nobody knows.
//! Windows itself offers a way in that does not depend on the host at all: a program that imports
//! `xinput1_4.dll` or `version.dll` takes the file of that name beside itself before the one in
//! `System32`. This library is that file. Copied beside the host program under one of the names
//! in [`PROXY_FILE_NAMES`] it
//!
//! 1. passes every call through to the real system library of the same name, and
//! 2. loads `americasm.asi` once, when multiplayer is switched on for this launch
//!    (`AMERICASM_MP=1` / `CTA_MP=1` / `LARP_MP=1` or an `americasm-mp.enabled` /
//!    `cta-mp.enabled` marker file). In singleplayer it is a pure pass-through.
//!
//! Nothing is injected into another process and no code of the host is touched.

use std::path::{Path, PathBuf};

/// File names this library may be installed under: the system libraries it stands in for.
pub const PROXY_FILE_NAMES: [&str; 2] = ["xinput1_4.dll", "version.dll"];

/// Text kept in the binary so the installer can tell its own stand-in from a foreign file.
pub const PROXY_MARKER: &str = "AMERICASM-LOAD-PROXY-V1";

/// Variable naming the mod file to load, when the default places do not fit.
pub const MOD_PATH_ENV: &str = "AMERICASM_ASI";

/// Marker file placed beside the proxy or `americasm.asi` to opt into multiplayer without env vars.
pub const MARKER_FILENAME: &str = "americasm-mp.enabled";

/// Legacy marker file fallback supported for existing deployments.
pub const LEGACY_MARKER_FILENAME: &str = "cta-mp.enabled";

/// `1`, `true`, `on`, `yes` (any case, surrounding space ignored).
pub fn is_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

/// `0`, `false`, `off`, `no` (any case, surrounding space ignored).
pub fn is_falsy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

/// Whether this launch asked for multiplayer via `AMERICASM_MP`, `CTA_MP`, `LARP_MP`, or an
/// `americasm-mp.enabled` / `cta-mp.enabled` marker file in any of `marker_dirs`.
///
/// Mirrors `americasm-client-asi/src/isolation.rs`: an explicit truthy or falsy `AMERICASM_MP` /
/// `CTA_MP` decides before `LARP_MP` and marker files (so `AMERICASM_MP=0` cannot be overridden by
/// a stray `LARP_MP=1` or marker file, and `AMERICASM_MP=1` overrides `LARP_MP=0`).
pub fn mp_requested_with_markers(
    americasm_mp: Option<&str>,
    cta_mp: Option<&str>,
    larp_mp: Option<&str>,
    marker_dirs: &[&Path],
) -> bool {
    let primary = americasm_mp.or(cta_mp);
    for val in [primary, larp_mp].into_iter().flatten() {
        if is_truthy(val) {
            return true;
        }
        if is_falsy(val) {
            return false;
        }
    }
    marker_dirs.iter().any(|dir| {
        dir.join(MARKER_FILENAME).is_file() || dir.join(LEGACY_MARKER_FILENAME).is_file()
    })
}

/// Whether this launch asked for multiplayer: the first of `AMERICASM_MP`, `CTA_MP` that is set
/// decides.
pub fn mp_requested(americasm_mp: Option<&str>, cta_mp: Option<&str>) -> bool {
    mp_requested_with_markers(americasm_mp, cta_mp, None, &[])
}

/// Where the mod is looked for, in order: the explicit path, then `mods` beside the stand-in,
/// `mods` one folder up (host program in `bin\`), then beside the stand-in itself.
pub fn mod_candidates(proxy_dir: &Path, explicit: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(path) = explicit.map(str::trim).filter(|p| !p.is_empty()) {
        out.push(PathBuf::from(path));
    }
    out.push(proxy_dir.join("mods").join("americasm.asi"));
    if let Some(parent) = proxy_dir.parent() {
        out.push(parent.join("mods").join("americasm.asi"));
    }
    out.push(proxy_dir.join("americasm.asi"));
    out
}

/// The system library a stand-in file name forwards to, or `None` for any other name (then
/// nothing is forwarded and every call reports failure).
pub fn forward_target(own_file_name: &str) -> Option<&'static str> {
    PROXY_FILE_NAMES
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(own_file_name.trim()))
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::{
        MOD_PATH_ENV, PROXY_MARKER, forward_target, mod_candidates, mp_requested_with_markers,
    };
    use core::ffi::c_void;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicPtr, AtomicU8, AtomicUsize, Ordering};

    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn GetModuleFileNameW(module: *mut c_void, buf: *mut u16, len: u32) -> u32;
        fn GetSystemDirectoryW(buf: *mut u16, len: u32) -> u32;
        #[cfg(not(test))]
        fn DisableThreadLibraryCalls(module: *mut c_void) -> i32;
        #[cfg(not(test))]
        fn TrySubmitThreadpoolCallback(
            callback: unsafe extern "system" fn(*mut c_void, *mut c_void),
            context: *mut c_void,
            environ: *const c_void,
        ) -> i32;
    }

    static OWN_MODULE: AtomicPtr<c_void> = AtomicPtr::new(core::ptr::null_mut());
    static REAL_MODULE: AtomicPtr<c_void> = AtomicPtr::new(core::ptr::null_mut());
    /// Mod load state: [`MOD_IDLE`], [`MOD_LOADING`] or [`MOD_DONE`].
    static MOD_STATE: AtomicU8 = AtomicU8::new(MOD_IDLE);
    pub(super) const MOD_IDLE: u8 = 0;
    pub(super) const MOD_LOADING: u8 = 1;
    pub(super) const MOD_DONE: u8 = 2;
    /// Keeps [`PROXY_MARKER`] in the binary.
    #[used]
    static MARKER: &str = PROXY_MARKER;

    fn wide(path: &std::ffi::OsStr) -> Vec<u16> {
        path.encode_wide().chain(core::iter::once(0)).collect()
    }

    /// Full path of this library, as Windows loaded it.
    fn own_path() -> Option<PathBuf> {
        let module = OWN_MODULE.load(Ordering::Acquire);
        if module.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        // SAFETY: `buf` is writable for `buf.len()` UTF-16 units.
        let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 || len as usize >= buf.len() {
            return None;
        }
        Some(PathBuf::from(std::ffi::OsString::from_wide(
            &buf[..len as usize],
        )))
    }

    /// The real system library of the same name, from the system folder by full path (so the
    /// search can never come back to this file).
    ///
    /// Lock-free against `REAL_MODULE` (no `std::sync::Once`) so a thread calling a forwarded
    /// export while holding the Windows OS Loader Lock can never AB-BA deadlock behind
    /// `deferred_start`'s `LoadLibraryW`.
    fn real_module() -> *mut c_void {
        let cached = REAL_MODULE.load(Ordering::Acquire);
        if !cached.is_null() {
            return cached;
        }
        let Some(name) = own_path()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .and_then(|n| forward_target(&n))
        else {
            return core::ptr::null_mut();
        };
        let mut buf = vec![0u16; 512];
        // SAFETY: `buf` is writable for `buf.len()` UTF-16 units.
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 || len as usize >= buf.len() {
            return core::ptr::null_mut();
        }
        let system = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]));
        let path = wide(system.join(name).as_os_str());
        // SAFETY: NUL-terminated path to System32 DLL; no user lock is held across `LoadLibraryW`.
        let module = unsafe { LoadLibraryW(path.as_ptr()) };
        if module.is_null() {
            return core::ptr::null_mut();
        }
        match REAL_MODULE.compare_exchange(
            core::ptr::null_mut(),
            module,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => module,
            Err(existing) => {
                // SAFETY: `module` was just returned by `LoadLibraryW`; release our duplicate ref.
                unsafe {
                    let _ = FreeLibrary(module);
                }
                existing
            }
        }
    }

    /// Runs `loader` at most once against `state`, guaranteeing `state` always transitions to
    /// [`MOD_DONE`] (even if `loader` panics) and never blocking/spinning concurrent callers.
    ///
    /// Never spin when `state == MOD_LOADING`: a thread calling a forwarded `version.dll` /
    /// `xinput1_4.dll` export may already hold the Windows OS Loader Lock (e.g. from another DLL's
    /// `DllMain` or static initializer), while the thread running `LoadLibraryW("americasm.asi")`
    /// needs that same OS Loader Lock. Spinning here causes a permanent AB-BA startup deadlock.
    pub(super) fn load_mod_once_with<F: FnOnce()>(state: &AtomicU8, loader: F) -> bool {
        if state
            .compare_exchange(MOD_IDLE, MOD_LOADING, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        struct ModStateGuard<'a>(&'a AtomicU8);
        impl Drop for ModStateGuard<'_> {
            fn drop(&mut self) {
                self.0.store(MOD_DONE, Ordering::Release);
            }
        }
        let _guard = ModStateGuard(state);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(loader));
        true
    }

    /// Loads the mod once, only when this launch asked for multiplayer.
    ///
    /// If another thread (such as `deferred_start`) or a nested call on this thread is already
    /// loading `americasm.asi`, returns immediately so the forwarded export can resolve and run
    /// directly without risking an OS Loader-Lock AB-BA deadlock.
    fn load_mod_once() {
        let _ = load_mod_once_with(&MOD_STATE, load_mod);
    }

    fn load_mod() {
        let var = |name: &str| std::env::var(name).ok();
        let Some(dir) = own_path().and_then(|p| p.parent().map(PathBuf::from)) else {
            return;
        };
        let candidates = mod_candidates(&dir, var(MOD_PATH_ENV).as_deref());
        let mut marker_dirs: Vec<&Path> = Vec::with_capacity(candidates.len() + 1);
        marker_dirs.push(dir.as_path());
        for candidate in &candidates {
            if let Some(parent) = candidate.parent()
                && !parent.as_os_str().is_empty()
                && !marker_dirs.contains(&parent)
            {
                marker_dirs.push(parent);
            }
        }
        if !mp_requested_with_markers(
            var("AMERICASM_MP").as_deref(),
            var("CTA_MP").as_deref(),
            var("LARP_MP").as_deref(),
            &marker_dirs,
        ) {
            return;
        }
        for candidate in candidates {
            if !candidate.is_file() {
                continue;
            }
            let path = wide(candidate.as_os_str());
            // SAFETY: NUL-terminated path, outside any user lock. The mod guards against
            // a second copy itself, so a host that also loads it is harmless.
            if !unsafe { LoadLibraryW(path.as_ptr()) }.is_null() {
                return;
            }
        }
    }

    /// An export of the real library, by name (NUL-terminated) or by ordinal.
    #[derive(Clone, Copy)]
    pub(super) enum Symbol {
        Name(&'static [u8]),
        Ordinal(u16),
    }

    /// Address of `symbol` in the real library, cached in `slot`; 0 when it cannot be found.
    pub(super) fn resolve(slot: &AtomicUsize, symbol: Symbol) -> usize {
        let cached = slot.load(Ordering::Relaxed);
        if cached != 0 {
            return cached;
        }
        // Only trigger loading if idle; if `deferred_start` is already loading (`MOD_LOADING`)
        // or done (`MOD_DONE`), return immediately and forward directly to `real_module()`.
        if MOD_STATE.load(Ordering::Acquire) == MOD_IDLE {
            load_mod_once();
        }
        let module = real_module();
        if module.is_null() {
            return 0;
        }
        let name = match symbol {
            Symbol::Name(name) => name.as_ptr(),
            // `GetProcAddress` takes an ordinal as a pointer whose value is the ordinal.
            Symbol::Ordinal(ordinal) => usize::from(ordinal) as *const u8,
        };
        // SAFETY: `module` is a loaded library; `name` is NUL-terminated or an ordinal.
        let address = unsafe { GetProcAddress(module, name) } as usize;
        slot.store(address, Ordering::Relaxed);
        address
    }

    #[cfg(not(test))]
    unsafe extern "system" fn deferred_start(_instance: *mut c_void, _context: *mut c_void) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            load_mod_once();
            let _ = real_module();
        }));
    }

    /// Entry point: remembers the module and defers everything else to the thread pool, so
    /// nothing is loaded under the loader lock.
    ///
    /// # Safety
    /// Called only by the Windows loader.
    #[cfg(not(test))]
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllMain(
        module: *mut c_void,
        reason: u32,
        _reserved: *mut c_void,
    ) -> i32 {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            const DLL_PROCESS_ATTACH: u32 = 1;
            if reason == DLL_PROCESS_ATTACH {
                OWN_MODULE.store(module, Ordering::Release);
                // SAFETY: plain kernel32 calls that are allowed under the loader lock.
                unsafe {
                    let _ = DisableThreadLibraryCalls(module);
                    let _ = TrySubmitThreadpoolCallback(
                        deferred_start,
                        core::ptr::null_mut(),
                        core::ptr::null(),
                    );
                }
            }
        }));
        1
    }
}

/// Defines one pass-through export. Every argument of these interfaces is an integer or a
/// pointer; on x64 Windows the first four travel in registers and the rest on the stack, so
/// taking and passing on eight machine words carries any of them unchanged. `$fail` is returned
/// when the real library is missing.
#[cfg(all(windows, target_arch = "x86_64"))]
macro_rules! forward {
    ($($export:ident => $symbol:expr, $fail:expr;)*) => {$(
        /// Pass-through to the export of the same name (or ordinal) in the real library.
        ///
        /// # Safety
        /// Same contract as the real export.
        #[unsafe(no_mangle)]
        #[allow(non_snake_case, clippy::too_many_arguments)]
        pub unsafe extern "system" fn $export(
            a: usize, b: usize, c: usize, d: usize, e: usize, f: usize, g: usize, h: usize,
        ) -> usize {
            static SLOT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
            let address = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                win::resolve(&SLOT, $symbol)
            })) {
                Ok(addr) => addr,
                Err(_) => return $fail,
            };
            if address == 0 {
                return $fail;
            }
            // SAFETY: `address` is the real export; see the macro docs for the signature.
            let real: unsafe extern "system" fn(
                usize, usize, usize, usize, usize, usize, usize, usize,
            ) -> usize = unsafe { core::mem::transmute(address) };
            unsafe { real(a, b, c, d, e, f, g, h) }
        }
    )*};
}

/// `ERROR_DEVICE_NOT_CONNECTED`: what XInput reports for an empty controller slot.
#[cfg(all(windows, target_arch = "x86_64"))]
const NOT_CONNECTED: usize = 1167;

#[cfg(all(windows, target_arch = "x86_64"))]
forward! {
    XInputGetState => win::Symbol::Name(b"XInputGetState\0"), NOT_CONNECTED;
    XInputSetState => win::Symbol::Name(b"XInputSetState\0"), NOT_CONNECTED;
    XInputGetCapabilities => win::Symbol::Name(b"XInputGetCapabilities\0"), NOT_CONNECTED;
    XInputEnable => win::Symbol::Name(b"XInputEnable\0"), 0;
    XInputGetBatteryInformation => win::Symbol::Name(b"XInputGetBatteryInformation\0"), NOT_CONNECTED;
    XInputGetKeystroke => win::Symbol::Name(b"XInputGetKeystroke\0"), NOT_CONNECTED;
    XInputGetAudioDeviceIds => win::Symbol::Name(b"XInputGetAudioDeviceIds\0"), NOT_CONNECTED;
    AmericasmXInputOrd100 => win::Symbol::Ordinal(100), NOT_CONNECTED;
    AmericasmXInputOrd101 => win::Symbol::Ordinal(101), NOT_CONNECTED;
    AmericasmXInputOrd102 => win::Symbol::Ordinal(102), NOT_CONNECTED;
    AmericasmXInputOrd103 => win::Symbol::Ordinal(103), NOT_CONNECTED;
    AmericasmXInputOrd104 => win::Symbol::Ordinal(104), NOT_CONNECTED;
    AmericasmXInputOrd108 => win::Symbol::Ordinal(108), NOT_CONNECTED;
    AmericasmXInputOrd109 => win::Symbol::Ordinal(109), NOT_CONNECTED;
    GetFileVersionInfoA => win::Symbol::Name(b"GetFileVersionInfoA\0"), 0;
    GetFileVersionInfoByHandle => win::Symbol::Name(b"GetFileVersionInfoByHandle\0"), 0;
    GetFileVersionInfoExA => win::Symbol::Name(b"GetFileVersionInfoExA\0"), 0;
    GetFileVersionInfoExW => win::Symbol::Name(b"GetFileVersionInfoExW\0"), 0;
    GetFileVersionInfoSizeA => win::Symbol::Name(b"GetFileVersionInfoSizeA\0"), 0;
    GetFileVersionInfoSizeExA => win::Symbol::Name(b"GetFileVersionInfoSizeExA\0"), 0;
    GetFileVersionInfoSizeExW => win::Symbol::Name(b"GetFileVersionInfoSizeExW\0"), 0;
    GetFileVersionInfoSizeW => win::Symbol::Name(b"GetFileVersionInfoSizeW\0"), 0;
    GetFileVersionInfoW => win::Symbol::Name(b"GetFileVersionInfoW\0"), 0;
    VerFindFileA => win::Symbol::Name(b"VerFindFileA\0"), 0;
    VerFindFileW => win::Symbol::Name(b"VerFindFileW\0"), 0;
    VerInstallFileA => win::Symbol::Name(b"VerInstallFileA\0"), 0;
    VerInstallFileW => win::Symbol::Name(b"VerInstallFileW\0"), 0;
    VerLanguageNameA => win::Symbol::Name(b"VerLanguageNameA\0"), 0;
    VerLanguageNameW => win::Symbol::Name(b"VerLanguageNameW\0"), 0;
    VerQueryValueA => win::Symbol::Name(b"VerQueryValueA\0"), 0;
    VerQueryValueW => win::Symbol::Name(b"VerQueryValueW\0"), 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplayer_is_asked_for_by_the_first_variable_that_is_set() {
        assert!(mp_requested(Some("1"), None));
        assert!(mp_requested(None, Some(" TRUE ")));
        assert!(!mp_requested(Some("0"), Some("1")));
        assert!(!mp_requested(None, None));
        assert!(!mp_requested(Some(""), None));
    }

    #[test]
    fn the_mod_is_looked_for_beside_the_host_and_one_folder_up() {
        let dir = Path::new("root").join("bin");
        assert_eq!(
            mod_candidates(&dir, Some(" custom.asi ")),
            [
                PathBuf::from("custom.asi"),
                dir.join("mods").join("americasm.asi"),
                Path::new("root").join("mods").join("americasm.asi"),
                dir.join("americasm.asi"),
            ]
        );
        assert_eq!(mod_candidates(&dir, Some("  ")).len(), 3);
    }

    #[test]
    fn multiplayer_is_asked_for_by_larp_mp_and_marker_files_with_isolation_precedence() {
        // LARP_MP=1 enables MP when AMERICASM_MP / CTA_MP are unset.
        assert!(mp_requested_with_markers(None, None, Some("1"), &[]));
        assert!(mp_requested_with_markers(None, None, Some(" yes "), &[]));
        assert!(!mp_requested_with_markers(None, None, Some("0"), &[]));
        // Explicit AMERICASM_MP / CTA_MP overrides LARP_MP in both directions.
        assert!(!mp_requested_with_markers(Some("0"), None, Some("1"), &[]));
        assert!(mp_requested_with_markers(Some("1"), None, Some("0"), &[]));
        assert!(!mp_requested_with_markers(None, Some("off"), Some("1"), &[]));

        // Marker files (americasm-mp.enabled and legacy cta-mp.enabled) opt into MP when env is unset,
        // but an explicit falsy env var still disables MP.
        let base = std::env::temp_dir().join(format!("americasm_proxy_marker_{}", std::process::id()));
        let dir_modern = base.join("modern");
        let dir_legacy = base.join("legacy");
        let dir_empty = base.join("empty");
        std::fs::create_dir_all(&dir_modern).unwrap();
        std::fs::create_dir_all(&dir_legacy).unwrap();
        std::fs::create_dir_all(&dir_empty).unwrap();
        std::fs::write(dir_modern.join(MARKER_FILENAME), b"").unwrap();
        std::fs::write(dir_legacy.join(LEGACY_MARKER_FILENAME), b"").unwrap();

        assert!(mp_requested_with_markers(None, None, None, &[dir_empty.as_path(), dir_modern.as_path()]));
        assert!(mp_requested_with_markers(None, None, None, &[dir_legacy.as_path()]));
        assert!(!mp_requested_with_markers(None, None, None, &[dir_empty.as_path()]));
        assert!(!mp_requested_with_markers(Some("0"), None, None, &[dir_modern.as_path()]));
        assert!(!mp_requested_with_markers(None, None, Some("false"), &[dir_modern.as_path()]));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_forwarded_call_made_while_the_mod_loads_on_the_same_thread_does_not_wait() {
        use std::sync::atomic::{AtomicU8, Ordering};

        let state = AtomicU8::new(win::MOD_IDLE);
        let ran_outer = win::load_mod_once_with(&state, || {
            assert_eq!(state.load(Ordering::Acquire), win::MOD_LOADING);
            let ran_nested = win::load_mod_once_with(&state, || {
                panic!("nested call must not run loader again");
            });
            assert!(!ran_nested);
        });
        assert!(ran_outer);
        assert_eq!(state.load(Ordering::Acquire), win::MOD_DONE);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_forwarded_call_from_another_thread_during_load_does_not_spin_deadlock() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU8, Ordering};

        // Regression for M3-PRX-01: Thread A holds MOD_LOADING (simulating deferred_start
        // blocked inside LoadLibraryW waiting for the Windows OS Loader Lock). Thread B (which
        // holds the OS Loader Lock and invokes a forwarded export) MUST return immediately instead
        // of spinning on MOD_STATE != MOD_DONE.
        let state = Arc::new(AtomicU8::new(win::MOD_LOADING));
        let state_b = Arc::clone(&state);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ran = win::load_mod_once_with(&state_b, || {
                panic!("concurrent caller must not execute loader");
            });
            tx.send(ran).unwrap();
        });
        let ran = rx
            .recv_timeout(std::time::Duration::from_millis(500))
            .expect("concurrent load_mod_once spun on MOD_LOADING (OS Loader-Lock AB-BA deadlock)");
        assert!(!ran);
        assert_eq!(state.load(Ordering::Acquire), win::MOD_LOADING);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_panic_in_mod_loader_is_caught_and_transitions_state_to_done() {
        use std::sync::atomic::{AtomicU8, Ordering};

        let state = AtomicU8::new(win::MOD_IDLE);
        let ran = win::load_mod_once_with(&state, || {
            panic!("simulated panic during mod load");
        });
        assert!(ran);
        assert_eq!(
            state.load(Ordering::Acquire),
            win::MOD_DONE,
            "MOD_STATE must transition to MOD_DONE even after a panic"
        );
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn forwarded_exports_return_fail_sentinel_without_unwinding_when_unattached() {
        // OWN_MODULE is null in unit tests, so real_module() returns null and exports must return
        // their documented failure sentinel safely.
        assert_eq!(unsafe { XInputGetState(0, 0, 0, 0, 0, 0, 0, 0) }, NOT_CONNECTED);
        assert_eq!(unsafe { GetFileVersionInfoW(0, 0, 0, 0, 0, 0, 0, 0) }, 0);
    }

    #[test]
    fn only_the_known_names_are_forwarded() {
        assert_eq!(forward_target("XINPUT1_4.dll"), Some("xinput1_4.dll"));
        assert_eq!(forward_target("version.dll"), Some("version.dll"));
        assert_eq!(forward_target("dxgi.dll"), None);
    }
}

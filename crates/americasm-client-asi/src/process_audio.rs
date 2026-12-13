//! Mutes the game's own sound while no server session is running (after a kick or a disconnect),
//! so the world it left behind is not heard behind the server browser. The game, our voice chat
//! and our UI sounds all play from this process; Windows keeps one volume per process and device,
//! and this sets its mute flag on every active output device.
//!
//! All session-audio mute/restore work is owned by a single serialized worker (`SessionAudioOwner`)
//! so rapid disconnect/reconnect transitions can never finish out of order, obsolete transitions
//! are cancelled before touching COM audio sessions, and sessions the user had already muted
//! before disconnect retain their original mute state on reconnect.
//!
//! Issue #49 ("Sound Loss") crash- and restart-safety:
//! - Windows persists `ISimpleAudioVolume::SetMute(TRUE)` in the Registry across process exits and
//!   reboots, keyed by `IAudioSessionControl2::GetSessionIdentifier()` (stable across PIDs), NOT
//!   `GetSessionInstanceIdentifier()` (which embeds a per-PID suffix).
//! - Before muting any unmuted session, its `{dev_id}::{GetSessionIdentifier()}` key is durably
//!   persisted to `<data-mp>\audio-muted-sessions.txt`.
//! - On startup (`init_and_recover_on_boot`) — and retried on world entry (`set_muted(false)`) if
//!   the game had not yet opened its WASAPI render session at DLL attach — AmericasM restores ONLY
//!   sessions recorded in that ledger and removes the ledger once drained.
//! - A one-time migration marker (`<data-mp>\audio-v04-unmute-migrated.flag`) automatically unmutes
//!   existing Issue #49 victims stuck muted by older builds on first launch, then preserves manual
//!   user mutes on every subsequent launch.
//! - Clean exits (`leave_on_window_close`, `detach`) call `shutdown_and_restore_sync` so Windows
//!   never retains a stale AmericasM mute after exit.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Persistent crash-recovery ledger stored inside `<data-mp>\`.
pub const MUTED_SESSIONS_LEDGER_FILENAME: &str = "audio-muted-sessions.txt";

/// One-time migration flag stored inside `<data-mp>\` after clearing legacy Issue #49 stuck mutes.
pub const LEGACY_UNMUTE_FLAG_FILENAME: &str = "audio-v04-unmute-migrated.flag";

/// Narrow abstraction over the OS per-process audio session API so mute/restore ordering,
/// cancellation, crash/restart persistence, and prior-mute preservation can be tested
/// deterministically without touching live system audio.
trait SessionAudioBackend: Send + Sync + 'static {
    /// Mutes all currently-unmuted render sessions owned by `pid`, recording their persistent
    /// `{dev_id}::{session_identifier}` keys in `muted_by_us`. Calls `on_ledger_changed` BEFORE
    /// applying OS mute so an immediate crash still leaves a durable recovery ledger. Sessions
    /// already muted by the user are left untouched and are NOT added to `muted_by_us`.
    fn mute_unmuted_sessions(
        &self,
        pid: u32,
        muted_by_us: &mut HashSet<String>,
        should_cancel: &dyn Fn() -> bool,
        on_ledger_changed: &dyn Fn(&HashSet<String>),
    ) -> Result<usize, String>;

    /// Unmutes ONLY sessions previously recorded in `muted_by_us` for `pid`, leaving any
    /// user-muted sessions and unrelated processes untouched.
    ///
    /// Returns `(unmuted_count, saw_any_session_for_pid)`. When `clear_unmatched` is `true`,
    /// leftover keys for closed sessions are cleared; when `false` (early boot recovery before
    /// the game creates its WASAPI session), unmatched keys stay in `muted_by_us` for retry.
    fn restore_muted_sessions(
        &self,
        pid: u32,
        muted_by_us: &mut HashSet<String>,
        clear_unmatched: bool,
    ) -> Result<(usize, bool), String>;

    /// One-time migration for existing Issue #49 victims whose Windows Volume Mixer Registry mute
    /// bit was stuck `TRUE` by older builds without a ledger. Returns `(unmuted_count, saw_any)`.
    fn unmute_all_for_legacy_migration(&self, pid: u32) -> Result<(usize, bool), String>;
}

#[derive(Default)]
struct OwnerState {
    /// `None` = never requested; `Some(true)` = want muted; `Some(false)` = want restored.
    desired: Option<bool>,
    /// Last state applied by the serialized worker (`None` before any mute/restore has run).
    applied: Option<bool>,
    /// True while the worker is actively executing a backend call.
    busy: bool,
    /// True once the single serialized worker thread has been spawned.
    worker_started: bool,
    /// Set on `Drop` to stop the worker thread cleanly (used by unit tests).
    shutdown: bool,
    /// Monotonic request generation so repeated recovery/shutdown restore passes always run.
    request_gen: u64,
    /// Highest `request_gen` completed by the worker.
    applied_gen: u64,
    /// Isolated `<data-mp>` directory for ledger + migration flag persistence.
    storage_dir: Option<PathBuf>,
    /// Persistent session keys loaded from `<data-mp>\audio-muted-sessions.txt` on boot.
    pending_recovered_keys: HashSet<String>,
    /// True while persisted keys from a previous run have not yet been restored/drained.
    has_pending_recovery: bool,
    /// True until the one-time legacy Issue #49 migration completes and writes its flag file.
    legacy_unmute_pending: bool,
    /// True when a synchronous shutdown restore is running (finalizes unmatched keys/migration).
    finalizing_shutdown: bool,
    /// True once `init_and_recover_on_boot` has been invoked for the configured directory.
    boot_initialized: bool,
}

/// Single serialized owner for this process's session-audio mute lifecycle.
struct SessionAudioOwner<B: SessionAudioBackend> {
    pid: u32,
    state: Arc<(Mutex<OwnerState>, Condvar)>,
    backend: Arc<B>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

fn ledger_path(dir: &Path) -> PathBuf {
    dir.join(MUTED_SESSIONS_LEDGER_FILENAME)
}

fn legacy_flag_path(dir: &Path) -> PathBuf {
    dir.join(LEGACY_UNMUTE_FLAG_FILENAME)
}

fn read_ledger_keys(dir: &Path) -> HashSet<String> {
    let path = ledger_path(dir);
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return HashSet::new();
    };
    contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn persist_ledger_keys(dir: Option<&Path>, keys: &HashSet<String>) {
    let Some(dir) = dir else {
        return;
    };
    let raw_path = ledger_path(dir);
    let Ok(safe_path) = crate::sp_isolation::guard_mp_write_path(&raw_path) else {
        return;
    };
    if keys.is_empty() {
        let _ = std::fs::remove_file(&safe_path);
        return;
    }
    if let Some(parent) = safe_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut sorted: Vec<&str> = keys.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let mut body = String::new();
    for k in sorted {
        body.push_str(k);
        body.push('\n');
    }
    let tmp_path = safe_path.with_extension("txt.tmp");
    let wrote_tmp = std::fs::File::create(&tmp_path)
        .and_then(|mut f| {
            f.write_all(body.as_bytes())?;
            f.sync_all()
        })
        .is_ok();
    if wrote_tmp {
        if std::fs::rename(&tmp_path, &safe_path).is_err() {
            let _ = std::fs::remove_file(&safe_path);
            if std::fs::rename(&tmp_path, &safe_path).is_err() {
                let _ = std::fs::write(&safe_path, body.as_bytes());
                let _ = std::fs::remove_file(&tmp_path);
            }
        }
    } else {
        let _ = std::fs::write(&safe_path, body.as_bytes());
    }
}

fn write_legacy_flag(dir: Option<&Path>) {
    let Some(dir) = dir else {
        return;
    };
    let raw_path = legacy_flag_path(dir);
    let Ok(safe_path) = crate::sp_isolation::guard_mp_write_path(&raw_path) else {
        return;
    };
    if let Some(parent) = safe_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&safe_path, b"migrated=1\n");
}

impl<B: SessionAudioBackend> SessionAudioOwner<B> {
    fn new(pid: u32, backend: Arc<B>) -> Self {
        Self {
            pid,
            state: Arc::new((Mutex::new(OwnerState::default()), Condvar::new())),
            backend,
            worker: Mutex::new(None),
        }
    }

    fn spawn_worker_if_needed(&self, need_spawn: bool) {
        if !need_spawn {
            return;
        }
        let pid = self.pid;
        let state = Arc::clone(&self.state);
        let backend = Arc::clone(&self.backend);
        match std::thread::Builder::new()
            .name("americasm-mute".into())
            .spawn(move || Self::worker_loop(pid, state, backend))
        {
            Ok(handle) => {
                *self.worker.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
            }
            Err(e) => {
                let (lock, _) = &*self.state;
                let mut st = lock.lock().unwrap_or_else(|err| err.into_inner());
                st.worker_started = false;
                crate::diag_log::log("process_audio", &format!("worker spawn error={e}"));
            }
        }
    }

    /// Configures `<data-mp>` storage and triggers crash/restart recovery + one-time legacy
    /// Issue #49 stuck-mute recovery if needed. Idempotent once initialized.
    fn init_and_recover_on_boot(&self, data_mp_dir: &Path) {
        let recovered = read_ledger_keys(data_mp_dir);
        let legacy_needed = !legacy_flag_path(data_mp_dir).exists();

        let (lock, cv) = &*self.state;
        let need_spawn = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st.boot_initialized {
                return;
            }
            st.boot_initialized = true;
            st.storage_dir = Some(data_mp_dir.to_path_buf());
            if !recovered.is_empty() {
                st.pending_recovered_keys.extend(recovered);
                st.has_pending_recovery = true;
            }
            st.legacy_unmute_pending = legacy_needed;

            if !st.has_pending_recovery && !st.legacy_unmute_pending {
                return;
            }
            // Only schedule a boot restore if nothing has already asked to mute this run.
            if st.desired != Some(true) {
                st.desired = Some(false);
                st.request_gen = st.request_gen.saturating_add(1);
                let spawn = !st.worker_started;
                if spawn {
                    st.worker_started = true;
                }
                cv.notify_all();
                spawn
            } else {
                false
            }
        };
        self.spawn_worker_if_needed(need_spawn);
    }

    /// Requests muting (`true`) or restoring (`false`) this process's audio sessions.
    /// Returns immediately; work executes serially on the single owner worker thread.
    fn set_muted(&self, muted: bool) {
        let (lock, cv) = &*self.state;
        let need_spawn = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            let pending_recovery = st.has_pending_recovery || st.legacy_unmute_pending;
            // Unmuting before anything was ever muted AND with no persisted/legacy recovery
            // pending has nothing to undo (preserves V04 zero-touch guarantee).
            if st.desired.is_none() && !muted && !pending_recovery {
                return;
            }
            // If `muted == false` and boot recovery is still pending (e.g. WASAPI session wasn't
            // open yet at DLL attach, now entering world), force another restore pass!
            if st.desired == Some(muted) && (muted || !pending_recovery) {
                return;
            }
            st.desired = Some(muted);
            st.request_gen = st.request_gen.saturating_add(1);
            let spawn = !st.worker_started;
            if spawn {
                st.worker_started = true;
            }
            cv.notify_all();
            spawn
        };

        self.spawn_worker_if_needed(need_spawn);
    }

    /// Synchronously unmutes any sessions muted by AmericasM (and drains the on-disk ledger)
    /// before process exit, waiting up to `timeout`. Returns `true` when restore completed
    /// (or nothing needed restoring), `false` if timed out.
    fn shutdown_and_restore_sync(&self, timeout: Duration) -> bool {
        let (lock, cv) = &*self.state;
        let (need_spawn, target_gen) = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            let needs_work = st.desired == Some(true)
                || st.applied == Some(true)
                || st.busy
                || st.has_pending_recovery
                || st.legacy_unmute_pending;
            if !needs_work {
                return true;
            }
            st.desired = Some(false);
            st.finalizing_shutdown = true;
            st.request_gen = st.request_gen.saturating_add(1);
            let req_gen = st.request_gen;
            let spawn = !st.worker_started;
            if spawn {
                st.worker_started = true;
            }
            cv.notify_all();
            (spawn, req_gen)
        };

        self.spawn_worker_if_needed(need_spawn);

        let deadline = Instant::now() + timeout;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        while st.busy || st.applied_gen < target_gen {
            let now = Instant::now();
            if now >= deadline {
                crate::diag_log::log(
                    "process_audio",
                    &format!("shutdown_restore=timeout timeout_ms={}", timeout.as_millis()),
                );
                return false;
            }
            let (next_st, wait_res) = cv
                .wait_timeout(st, deadline.saturating_duration_since(now))
                .unwrap_or_else(|e| e.into_inner());
            st = next_st;
            if wait_res.timed_out() && (st.busy || st.applied_gen < target_gen) {
                crate::diag_log::log(
                    "process_audio",
                    &format!("shutdown_restore=timeout timeout_ms={}", timeout.as_millis()),
                );
                return false;
            }
        }
        true
    }

    fn worker_loop(pid: u32, state: Arc<(Mutex<OwnerState>, Condvar)>, backend: Arc<B>) {
        let mut muted_by_us: HashSet<String> = HashSet::new();
        let (lock, cv) = &*state;
        loop {
            let (target, req_gen, storage_dir, legacy_pending, finalizing) = {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if st.shutdown {
                        return;
                    }
                    if !st.pending_recovered_keys.is_empty() {
                        for k in st.pending_recovered_keys.drain() {
                            muted_by_us.insert(k);
                        }
                    }
                    if let Some(want) = st.desired {
                        let gen_pending = st.applied_gen < st.request_gen;
                        let already_matched = st.applied == Some(want) && !gen_pending;
                        if !already_matched {
                            // If `want == false` and we never actually muted anything (e.g. an
                            // earlier `set_muted(true)` was superseded before running) AND no
                            // persisted/legacy recovery is pending, cancel without touching the
                            // backend at all (preserves V04 cancellation guarantee).
                            if !want && muted_by_us.is_empty() && !st.legacy_unmute_pending {
                                st.applied = Some(false);
                                st.applied_gen = st.request_gen;
                                st.has_pending_recovery = false;
                                cv.notify_all();
                                continue;
                            }
                            st.busy = true;
                            break (
                                want,
                                st.request_gen,
                                st.storage_dir.clone(),
                                st.legacy_unmute_pending,
                                st.finalizing_shutdown,
                            );
                        }
                    }
                    st = cv.wait(st).unwrap_or_else(|e| e.into_inner());
                }
            };

            let should_cancel = || {
                let st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.shutdown || st.desired != Some(target)
            };

            let mut legacy_completed = false;
            if target {
                let on_ledger_changed = |keys: &HashSet<String>| {
                    persist_ledger_keys(storage_dir.as_deref(), keys);
                };
                match backend.mute_unmuted_sessions(
                    pid,
                    &mut muted_by_us,
                    &should_cancel,
                    &on_ledger_changed,
                ) {
                    Ok(n) => crate::diag_log::log(
                        "process_audio",
                        &format!("muted=true sessions={n} tracked={}", muted_by_us.len()),
                    ),
                    Err(e) => {
                        crate::diag_log::log("process_audio", &format!("muted=true error={e}"))
                    }
                }
            } else {
                if legacy_pending {
                    match backend.unmute_all_for_legacy_migration(pid) {
                        Ok((n, saw_any)) => {
                            crate::diag_log::log(
                                "process_audio",
                                &format!(
                                    "legacy_migration=true unmuted={n} saw_session={saw_any} finalizing={finalizing}"
                                ),
                            );
                            // SYNC-QA-04: mark legacy migration complete only when we actually
                            // unmuted a stuck session (`n > 0`) or during final shutdown, so an
                            // early unmuted voice session on `eCommunications` cannot prematurely
                            // end migration before the game opens its `eConsole` render session.
                            if n > 0 || finalizing {
                                write_legacy_flag(storage_dir.as_deref());
                                legacy_completed = true;
                            }
                        }
                        Err(e) => {
                            crate::diag_log::log(
                                "process_audio",
                                &format!("legacy_migration error={e}"),
                            );
                        }
                    }
                }
                if !muted_by_us.is_empty() {
                    // SYNC-QA-04: `restore_muted_sessions` removes every matched key on active
                    // render devices. Keep unmatched keys pending during boot/world-entry (do NOT
                    // clear on first `saw_any`) so a voice session opening first on `eCommunications`
                    // cannot discard a game render session's recovery key on `eConsole`. Final
                    // shutdown (`finalizing == true`) clears any permanently retired device keys.
                    match backend.restore_muted_sessions(pid, &mut muted_by_us, finalizing) {
                        Ok((n, saw_any)) => {
                            persist_ledger_keys(storage_dir.as_deref(), &muted_by_us);
                            crate::diag_log::log(
                                "process_audio",
                                &format!(
                                    "muted=false sessions={n} saw_session={saw_any} remaining={}",
                                    muted_by_us.len()
                                ),
                            );
                        }
                        Err(e) => {
                            crate::diag_log::log("process_audio", &format!("muted=false error={e}"))
                        }
                    }
                } else {
                    persist_ledger_keys(storage_dir.as_deref(), &muted_by_us);
                }
            }

            {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                if target && should_cancel_unlocked(&st, target) && muted_by_us.is_empty() {
                    st.applied = Some(false);
                } else {
                    st.applied = Some(target);
                }
                if legacy_completed {
                    st.legacy_unmute_pending = false;
                }
                st.has_pending_recovery = !muted_by_us.is_empty() || !st.pending_recovered_keys.is_empty();
                st.applied_gen = st.applied_gen.max(req_gen);
                st.busy = false;
                cv.notify_all();
            }
        }
    }

    #[cfg(test)]
    fn wait_idle(&self) {
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().unwrap();
        while st.busy || st.applied_gen < st.request_gen || (st.desired.is_some() && st.applied != st.desired) {
            st = cv.wait(st).unwrap();
        }
    }
}

fn should_cancel_unlocked(st: &OwnerState, target: bool) -> bool {
    st.shutdown || st.desired != Some(target)
}

impl<B: SessionAudioBackend> Drop for SessionAudioOwner<B> {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.state;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.shutdown = true;
            cv.notify_all();
        }
        if let Some(handle) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

struct OsSessionAudioBackend;

impl SessionAudioBackend for OsSessionAudioBackend {
    fn mute_unmuted_sessions(
        &self,
        pid: u32,
        muted_by_us: &mut HashSet<String>,
        should_cancel: &dyn Fn() -> bool,
        on_ledger_changed: &dyn Fn(&HashSet<String>),
    ) -> Result<usize, String> {
        #[cfg(windows)]
        {
            unsafe { apply_windows_mute(pid, muted_by_us, should_cancel, on_ledger_changed) }
        }
        #[cfg(not(windows))]
        {
            let _ = (pid, muted_by_us, should_cancel, on_ledger_changed);
            Ok(0)
        }
    }

    fn restore_muted_sessions(
        &self,
        pid: u32,
        muted_by_us: &mut HashSet<String>,
        clear_unmatched: bool,
    ) -> Result<(usize, bool), String> {
        #[cfg(windows)]
        {
            unsafe { apply_windows_restore(pid, muted_by_us, clear_unmatched) }
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            if clear_unmatched {
                muted_by_us.clear();
            }
            Ok((0, false))
        }
    }

    fn unmute_all_for_legacy_migration(&self, pid: u32) -> Result<(usize, bool), String> {
        #[cfg(windows)]
        {
            unsafe { apply_windows_legacy_unmute(pid) }
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            Ok((0, false))
        }
    }
}

static OWNER: OnceLock<SessionAudioOwner<OsSessionAudioBackend>> = OnceLock::new();

fn owner() -> &'static SessionAudioOwner<OsSessionAudioBackend> {
    OWNER.get_or_init(|| SessionAudioOwner::new(std::process::id(), Arc::new(OsSessionAudioBackend)))
}

/// Initializes `<data-mp>` audio mute persistence and recovers any sessions left muted by a
/// previous crash/exit (plus one-time migration for legacy Issue #49 victims).
pub fn init_and_recover_on_boot(data_mp_dir: &Path) {
    owner().init_and_recover_on_boot(data_mp_dir);
}

/// Mutes or restores this process's sound. Returns at once; work runs serially on a single
/// session-audio owner thread and preserves any mute the user had set prior to disconnect.
pub fn set_muted(muted: bool) {
    owner().set_muted(muted);
}

/// Synchronously restores any sessions muted by AmericasM before process exit (`leave_on_window_close`
/// / `detach`), waiting up to `timeout`.
pub fn shutdown_and_restore_sync(timeout: Duration) -> bool {
    owner().shutdown_and_restore_sync(timeout)
}

#[cfg(windows)]
unsafe fn take_pwstr(p: windows::core::PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let text = unsafe { p.to_string().ok() };
    unsafe {
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const std::ffi::c_void));
    }
    text
}

/// Builds the persistent Windows Volume Mixer session key (`{dev_id}::{GetSessionIdentifier()}`).
/// Unlike `GetSessionInstanceIdentifier()`, `GetSessionIdentifier()` is stable across process
/// restarts (no per-PID suffix), matching how Windows persists mute state in the Registry.
#[cfg(windows)]
unsafe fn persistent_session_key(
    dev_id: &str,
    control: &windows::Win32::Media::Audio::IAudioSessionControl2,
    fallback_idx: i32,
) -> (String, Option<String>) {
    let persistent = unsafe {
        control
            .GetSessionIdentifier()
            .ok()
            .and_then(|p| take_pwstr(p))
    };
    let instance = unsafe {
        control
            .GetSessionInstanceIdentifier()
            .ok()
            .and_then(|p| take_pwstr(p))
    };
    let primary = persistent
        .or_else(|| instance.clone())
        .unwrap_or_else(|| format!("sess{fallback_idx}"));
    let primary_key = format!("{dev_id}::{primary}");
    let instance_key = instance.map(|id| format!("{dev_id}::{id}"));
    (primary_key, instance_key)
}

/// # Safety
/// Plain COM calls on the dedicated serialized audio-mute thread.
#[cfg(windows)]
unsafe fn apply_windows_mute(
    pid: u32,
    muted_by_us: &mut HashSet<String>,
    should_cancel: &dyn Fn() -> bool,
    on_ledger_changed: &dyn Fn(&HashSet<String>),
) -> Result<usize, String> {
    use windows::Win32::Media::Audio::{
        DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::core::Interface;

    if should_cancel() {
        return Ok(0);
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let list = devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|e| e.to_string())?;
        let mut changed = 0;
        for d in 0..list.GetCount().map_err(|e| e.to_string())? {
            if should_cancel() {
                break;
            }
            let Ok(device) = list.Item(d) else { continue };
            let dev_id = device
                .GetId()
                .ok()
                .and_then(|p| take_pwstr(p))
                .unwrap_or_else(|| format!("dev{d}"));
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            for s in 0..sessions.GetCount().unwrap_or(0) {
                if should_cancel() {
                    break;
                }
                let Ok(session) = sessions.GetSession(s) else {
                    continue;
                };
                let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if control.GetProcessId().ok() != Some(pid) {
                    continue;
                }
                let Ok(volume) = session.cast::<ISimpleAudioVolume>() else {
                    continue;
                };
                // Preserve the user's prior mute state: only mute sessions that are currently
                // unmuted, and only record sessions that *we* muted so reconnect/restart restores them.
                let was_muted = volume.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                if was_muted {
                    continue;
                }
                if should_cancel() {
                    break;
                }
                let (key, _instance_key) = persistent_session_key(&dev_id, &control, s);
                // Persist BEFORE muting so an immediate crash right after SetMute(true) still
                // recovers cleanly on the next launch.
                let inserted = muted_by_us.insert(key.clone());
                on_ledger_changed(muted_by_us);
                if volume.SetMute(true, std::ptr::null()).is_ok() {
                    changed += 1;
                } else if inserted {
                    muted_by_us.remove(&key);
                    on_ledger_changed(muted_by_us);
                }
            }
        }
        Ok(changed)
    }
}

/// # Safety
/// Plain COM calls on the dedicated serialized audio-mute thread.
#[cfg(windows)]
unsafe fn apply_windows_restore(
    pid: u32,
    muted_by_us: &mut HashSet<String>,
    clear_unmatched: bool,
) -> Result<(usize, bool), String> {
    use windows::Win32::Media::Audio::{
        DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::core::Interface;

    if muted_by_us.is_empty() {
        return Ok((0, false));
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let list = devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|e| e.to_string())?;
        let mut changed = 0;
        let mut saw_any = false;
        for d in 0..list.GetCount().map_err(|e| e.to_string())? {
            let Ok(device) = list.Item(d) else { continue };
            let dev_id = device
                .GetId()
                .ok()
                .and_then(|p| take_pwstr(p))
                .unwrap_or_else(|| format!("dev{d}"));
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            for s in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(session) = sessions.GetSession(s) else {
                    continue;
                };
                let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if control.GetProcessId().ok() != Some(pid) {
                    continue;
                }
                saw_any = true;
                let (key, instance_key) = persistent_session_key(&dev_id, &control, s);
                let matched = muted_by_us.remove(&key)
                    || instance_key
                        .as_deref()
                        .is_some_and(|ik| muted_by_us.remove(ik));
                if !matched {
                    continue;
                }
                if let Ok(volume) = session.cast::<ISimpleAudioVolume>()
                    && volume.SetMute(false, std::ptr::null()).is_ok()
                {
                    changed += 1;
                }
            }
        }
        if clear_unmatched {
            muted_by_us.clear();
        }
        Ok((changed, saw_any))
    }
}

/// # Safety
/// Plain COM calls on the dedicated serialized audio-mute thread.
#[cfg(windows)]
unsafe fn apply_windows_legacy_unmute(pid: u32) -> Result<(usize, bool), String> {
    use windows::Win32::Media::Audio::{
        DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::core::Interface;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let list = devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|e| e.to_string())?;
        let mut changed = 0;
        let mut saw_any = false;
        for d in 0..list.GetCount().map_err(|e| e.to_string())? {
            let Ok(device) = list.Item(d) else { continue };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            for s in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(session) = sessions.GetSession(s) else {
                    continue;
                };
                let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if control.GetProcessId().ok() != Some(pid) {
                    continue;
                }
                saw_any = true;
                if let Ok(volume) = session.cast::<ISimpleAudioVolume>()
                    && volume.GetMute().map(|b| b.as_bool()).unwrap_or(false)
                    && volume.SetMute(false, std::ptr::null()).is_ok()
                {
                    changed += 1;
                }
            }
        }
        Ok((changed, saw_any))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn unique_temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "americasm-audio-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[derive(Clone, Debug)]
    struct MockSession {
        /// Persistent `{dev_id}::{GetSessionIdentifier()}` key (stable across PID restarts).
        key: String,
        pid: u32,
        muted: bool,
        volume: f32,
    }

    struct MockAudioBackend {
        sessions: Mutex<Vec<MockSession>>,
        mute_delay: Duration,
        restore_delay: Duration,
        gate: Option<Arc<(Mutex<bool>, Condvar)>>,
        calls: Mutex<Vec<(String, bool)>>,
    }

    impl MockAudioBackend {
        fn new(sessions: Vec<MockSession>) -> Self {
            Self {
                sessions: Mutex::new(sessions),
                mute_delay: Duration::ZERO,
                restore_delay: Duration::ZERO,
                gate: None,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn with_mute_delay(mut self, delay: Duration) -> Self {
            self.mute_delay = delay;
            self
        }

        fn with_restore_delay(mut self, delay: Duration) -> Self {
            self.restore_delay = delay;
            self
        }

        fn with_gate(mut self, gate: Arc<(Mutex<bool>, Condvar)>) -> Self {
            self.gate = Some(gate);
            self
        }

        fn set_sessions(&self, next: Vec<MockSession>) {
            *self.sessions.lock().unwrap() = next;
        }

        fn is_muted(&self, key: &str) -> bool {
            self.sessions
                .lock()
                .unwrap()
                .iter()
                .find(|s| s.key == key)
                .unwrap()
                .muted
        }

        fn volume(&self, key: &str) -> f32 {
            self.sessions
                .lock()
                .unwrap()
                .iter()
                .find(|s| s.key == key)
                .unwrap()
                .volume
        }

        fn calls(&self) -> Vec<(String, bool)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl SessionAudioBackend for MockAudioBackend {
        fn mute_unmuted_sessions(
            &self,
            pid: u32,
            muted_by_us: &mut HashSet<String>,
            should_cancel: &dyn Fn() -> bool,
            on_ledger_changed: &dyn Fn(&HashSet<String>),
        ) -> Result<usize, String> {
            if let Some(ref gate) = self.gate {
                let (lock, cv) = &**gate;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = cv.wait(open).unwrap();
                }
            }
            if should_cancel() {
                return Ok(0);
            }
            if !self.mute_delay.is_zero() {
                std::thread::sleep(self.mute_delay);
            }
            let mut changed = 0;
            let keys: Vec<(String, bool)> = {
                let sessions = self.sessions.lock().unwrap();
                sessions
                    .iter()
                    .filter(|s| s.pid == pid)
                    .map(|s| (s.key.clone(), s.muted))
                    .collect()
            };
            for (key, was_muted) in keys {
                if was_muted {
                    continue;
                }
                if should_cancel() {
                    break;
                }
                muted_by_us.insert(key.clone());
                on_ledger_changed(muted_by_us);
                let mut sessions = self.sessions.lock().unwrap();
                if let Some(s) = sessions.iter_mut().find(|s| s.key == key && s.pid == pid) {
                    s.muted = true;
                }
                self.calls.lock().unwrap().push((key, true));
                changed += 1;
            }
            Ok(changed)
        }

        fn restore_muted_sessions(
            &self,
            pid: u32,
            muted_by_us: &mut HashSet<String>,
            clear_unmatched: bool,
        ) -> Result<(usize, bool), String> {
            if !self.restore_delay.is_zero() {
                std::thread::sleep(self.restore_delay);
            }
            let mut changed = 0;
            let mut saw_any = false;
            let mut sessions = self.sessions.lock().unwrap();
            for s in sessions.iter_mut().filter(|s| s.pid == pid) {
                saw_any = true;
                if muted_by_us.remove(&s.key) {
                    s.muted = false;
                    self.calls.lock().unwrap().push((s.key.clone(), false));
                    changed += 1;
                }
            }
            if clear_unmatched {
                muted_by_us.clear();
            }
            Ok((changed, saw_any))
        }

        fn unmute_all_for_legacy_migration(&self, pid: u32) -> Result<(usize, bool), String> {
            let mut changed = 0;
            let mut saw_any = false;
            let mut sessions = self.sessions.lock().unwrap();
            for s in sessions.iter_mut().filter(|s| s.pid == pid) {
                saw_any = true;
                if s.muted {
                    s.muted = false;
                    self.calls.lock().unwrap().push((s.key.clone(), false));
                    changed += 1;
                }
            }
            Ok((changed, saw_any))
        }
    }

    #[test]
    fn v04_disconnect_reconnect_preserves_prior_user_mute() {
        let backend = Arc::new(MockAudioBackend::new(vec![
            MockSession {
                key: "dev0::user-muted".into(),
                pid: 42,
                muted: true,
                volume: 0.75,
            },
            MockSession {
                key: "dev0::unmuted".into(),
                pid: 42,
                muted: false,
                volume: 0.50,
            },
        ]));
        let owner = SessionAudioOwner::new(42, Arc::clone(&backend));

        owner.set_muted(true);
        owner.wait_idle();
        assert!(backend.is_muted("dev0::user-muted"));
        assert!(backend.is_muted("dev0::unmuted"));

        owner.set_muted(false);
        owner.wait_idle();
        assert!(
            !backend.is_muted("dev0::unmuted"),
            "session muted by disconnect must be restored on reconnect"
        );
        assert!(
            backend.is_muted("dev0::user-muted"),
            "user's original mute state must be preserved across disconnect/reconnect"
        );
        assert_eq!(backend.volume("dev0::user-muted"), 0.75);
        assert_eq!(backend.volume("dev0::unmuted"), 0.50);
    }

    #[test]
    fn v04_rapid_disconnect_then_reconnect_cannot_finish_out_of_order() {
        let backend = Arc::new(
            MockAudioBackend::new(vec![MockSession {
                key: "dev0::game".into(),
                pid: 42,
                muted: false,
                volume: 1.0,
            }])
            .with_mute_delay(Duration::from_millis(50)),
        );
        let owner = SessionAudioOwner::new(42, Arc::clone(&backend));

        owner.set_muted(true);
        std::thread::sleep(Duration::from_millis(5));
        owner.set_muted(false);
        owner.wait_idle();

        assert!(
            !backend.is_muted("dev0::game"),
            "slow disconnect mute must NEVER finish after reconnect unmute and leave game muted"
        );
    }

    #[test]
    fn v04_obsolete_mute_cancelled_when_superseded_before_applying() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let backend = Arc::new(
            MockAudioBackend::new(vec![MockSession {
                key: "dev0::game".into(),
                pid: 42,
                muted: false,
                volume: 0.8,
            }])
            .with_gate(Arc::clone(&gate)),
        );
        let owner = SessionAudioOwner::new(42, Arc::clone(&backend));

        owner.set_muted(true);
        owner.set_muted(false);
        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        owner.wait_idle();

        assert!(!backend.is_muted("dev0::game"));
        assert!(
            backend.calls().is_empty(),
            "obsolete disconnect mute superseded by reconnect should be cancelled without touching audio sessions, got {:?}",
            backend.calls()
        );
    }

    #[test]
    fn v04_unrelated_process_sessions_and_volume_preserved() {
        let backend = Arc::new(MockAudioBackend::new(vec![
            MockSession {
                key: "dev0::game".into(),
                pid: 42,
                muted: false,
                volume: 0.9,
            },
            MockSession {
                key: "dev0::browser".into(),
                pid: 999,
                muted: false,
                volume: 0.4,
            },
        ]));
        let owner = SessionAudioOwner::new(42, Arc::clone(&backend));

        owner.set_muted(true);
        owner.wait_idle();
        assert!(backend.is_muted("dev0::game"));
        assert!(!backend.is_muted("dev0::browser"));
        assert_eq!(backend.volume("dev0::browser"), 0.4);

        owner.set_muted(false);
        owner.wait_idle();
        assert!(!backend.is_muted("dev0::game"));
        assert!(!backend.is_muted("dev0::browser"));
        assert_eq!(backend.volume("dev0::game"), 0.9);
        assert_eq!(backend.volume("dev0::browser"), 0.4);
    }

    #[test]
    fn v04_repeated_disconnect_reconnect_cycles_preserve_each_sessions_prior_state() {
        let backend = Arc::new(MockAudioBackend::new(vec![
            MockSession {
                key: "dev0::game".into(),
                pid: 42,
                muted: false,
                volume: 0.85,
            },
            MockSession {
                key: "dev1::user-muted".into(),
                pid: 42,
                muted: true,
                volume: 0.65,
            },
        ]));
        let owner = SessionAudioOwner::new(42, Arc::clone(&backend));

        owner.set_muted(false);
        owner.wait_idle();
        assert!(backend.calls().is_empty());
        assert!(backend.is_muted("dev1::user-muted"));

        for _ in 0..3 {
            owner.set_muted(true);
            owner.wait_idle();
            assert!(backend.is_muted("dev0::game"));
            assert!(backend.is_muted("dev1::user-muted"));

            owner.set_muted(false);
            owner.wait_idle();
            assert!(!backend.is_muted("dev0::game"));
            assert!(backend.is_muted("dev1::user-muted"));
        }
    }

    #[test]
    fn snd01_crash_recovery_persists_session_identifier_and_unmutes_across_pid_restart() {
        let dir = unique_temp_dir("crash-recover");
        // Pre-seed migration flag so this test isolates ledger recovery only.
        std::fs::write(legacy_flag_path(&dir), b"migrated=1\n").unwrap();

        let backend = Arc::new(MockAudioBackend::new(vec![
            MockSession {
                key: "dev0::app-session-guid-main".into(),
                pid: 42,
                muted: false,
                volume: 0.9,
            },
            MockSession {
                key: "dev0::app-session-guid-user-muted".into(),
                pid: 42,
                muted: true,
                volume: 0.5,
            },
            MockSession {
                key: "dev0::other-app".into(),
                pid: 999,
                muted: true,
                volume: 0.3,
            },
        ]));

        // Run 1 (PID 42): disconnect mutes game session, then process crashes without restoring.
        {
            let owner1 = SessionAudioOwner::new(42, Arc::clone(&backend));
            owner1.init_and_recover_on_boot(&dir);
            owner1.set_muted(true);
            owner1.wait_idle();
        }
        assert!(backend.is_muted("dev0::app-session-guid-main"));
        let ledger = std::fs::read_to_string(ledger_path(&dir)).expect("ledger persisted on mute");
        assert!(ledger.contains("dev0::app-session-guid-main"));
        assert!(!ledger.contains("user-muted"));
        assert!(!ledger.contains("other-app"));

        // Run 2 (NEW PID 1337): Windows Registry carried the mute over onto the new PID with the
        // same persistent GetSessionIdentifier() key.
        backend.set_sessions(vec![
            MockSession {
                key: "dev0::app-session-guid-main".into(),
                pid: 1337,
                muted: true,
                volume: 0.9,
            },
            MockSession {
                key: "dev0::app-session-guid-user-muted".into(),
                pid: 1337,
                muted: true,
                volume: 0.5,
            },
            MockSession {
                key: "dev0::other-app".into(),
                pid: 999,
                muted: true,
                volume: 0.3,
            },
        ]);

        let owner2 = SessionAudioOwner::new(1337, Arc::clone(&backend));
        owner2.init_and_recover_on_boot(&dir);
        owner2.wait_idle();

        assert!(
            !backend.is_muted("dev0::app-session-guid-main"),
            "SND-01: session muted by previous crashed run must be unmuted on boot under new PID"
        );
        assert!(
            backend.is_muted("dev0::app-session-guid-user-muted"),
            "SND-01: session the user manually muted must stay muted across restart"
        );
        assert!(
            backend.is_muted("dev0::other-app"),
            "SND-01: unrelated process audio must never be touched"
        );
        assert!(
            !ledger_path(&dir).exists(),
            "SND-01: ledger must be removed once drained"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snd01_deferred_boot_recovery_unmutes_when_audio_session_opens_at_world_entry() {
        let dir = unique_temp_dir("deferred-recover");
        std::fs::write(legacy_flag_path(&dir), b"migrated=1\n").unwrap();
        std::fs::write(ledger_path(&dir), b"dev0::app-session-guid-main\n").unwrap();

        // At DLL attach time, the game engine has NOT opened its WASAPI render session yet.
        let backend = Arc::new(MockAudioBackend::new(vec![]));
        let owner = SessionAudioOwner::new(2048, Arc::clone(&backend));
        owner.init_and_recover_on_boot(&dir);
        owner.wait_idle();

        assert!(
            ledger_path(&dir).exists(),
            "SND-01: ledger must remain pending if no audio session existed yet at DLL attach"
        );

        // Later, game opens its WASAPI session (inheriting Windows Registry mute=true) and enters world.
        backend.set_sessions(vec![MockSession {
            key: "dev0::app-session-guid-main".into(),
            pid: 2048,
            muted: true,
            volume: 1.0,
        }]);
        owner.set_muted(false);
        owner.wait_idle();

        assert!(
            !backend.is_muted("dev0::app-session-guid-main"),
            "SND-01: deferred recovery on world entry must unmute persisted session"
        );
        assert!(!ledger_path(&dir).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snd01_one_time_legacy_victim_migration_unmutes_once_then_preserves_user_mutes() {
        let dir = unique_temp_dir("legacy-migration");
        assert!(!legacy_flag_path(&dir).exists());

        // Existing Issue #49 victim: no ledger file, but Windows Registry left game muted.
        let backend = Arc::new(MockAudioBackend::new(vec![MockSession {
            key: "dev0::game-main".into(),
            pid: 100,
            muted: true,
            volume: 1.0,
        }]));
        let owner1 = SessionAudioOwner::new(100, Arc::clone(&backend));
        owner1.init_and_recover_on_boot(&dir);
        owner1.wait_idle();

        assert!(
            !backend.is_muted("dev0::game-main"),
            "SND-01: one-time migration must recover existing Issue #49 victims stuck muted"
        );
        assert!(legacy_flag_path(&dir).exists());

        // Subsequent launch: user manually muted the game in Windows Volume Mixer.
        backend.set_sessions(vec![MockSession {
            key: "dev0::game-main".into(),
            pid: 200,
            muted: true,
            volume: 1.0,
        }]);
        let owner2 = SessionAudioOwner::new(200, Arc::clone(&backend));
        owner2.init_and_recover_on_boot(&dir);
        owner2.set_muted(false);
        owner2.wait_idle();

        assert!(
            backend.is_muted("dev0::game-main"),
            "SND-01: after one-time migration flag is set, manual user mutes must be preserved"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snd01_shutdown_and_restore_sync_unmutes_before_returning() {
        let dir = unique_temp_dir("shutdown-sync");
        std::fs::write(legacy_flag_path(&dir), b"migrated=1\n").unwrap();

        let backend = Arc::new(
            MockAudioBackend::new(vec![MockSession {
                key: "dev0::game-main".into(),
                pid: 42,
                muted: false,
                volume: 1.0,
            }])
            .with_restore_delay(Duration::from_millis(30)),
        );
        let owner = SessionAudioOwner::new(42, Arc::clone(&backend));
        owner.init_and_recover_on_boot(&dir);
        owner.set_muted(true);
        owner.wait_idle();
        assert!(backend.is_muted("dev0::game-main"));
        assert!(ledger_path(&dir).exists());

        // Synchronous restore on window close / Quit must finish BEFORE returning!
        assert!(owner.shutdown_and_restore_sync(Duration::from_millis(500)));
        assert!(
            !backend.is_muted("dev0::game-main"),
            "SND-01: shutdown_and_restore_sync must unmute synchronously before exit"
        );
        assert!(
            !ledger_path(&dir).exists(),
            "SND-01: shutdown_and_restore_sync must delete ledger before exit"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snd01_dual_device_voice_session_before_game_keeps_game_ledger_pending() {
        let dir = unique_temp_dir("dual-device-recover");
        std::fs::write(ledger_path(&dir), b"dev_console::game-main\n").unwrap();

        // At DLL attach, only americasm-voice opened an unmuted session on eCommunications;
        // the game has not opened its muted eConsole render session yet.
        let backend = Arc::new(MockAudioBackend::new(vec![MockSession {
            key: "dev_comm::voice".into(),
            pid: 4096,
            muted: false,
            volume: 1.0,
        }]));
        let owner = SessionAudioOwner::new(4096, Arc::clone(&backend));
        owner.init_and_recover_on_boot(&dir);
        owner.wait_idle();

        assert!(
            ledger_path(&dir).exists(),
            "SYNC-QA-04: seeing eCommunications voice session must not clear unmatched eConsole game key"
        );
        assert!(
            !legacy_flag_path(&dir).exists(),
            "SYNC-QA-04: unmuted voice session (n=0) must not mark legacy migration complete before game opens"
        );

        // Later on world entry, the game opens its muted eConsole session.
        backend.set_sessions(vec![
            MockSession {
                key: "dev_comm::voice".into(),
                pid: 4096,
                muted: false,
                volume: 1.0,
            },
            MockSession {
                key: "dev_console::game-main".into(),
                pid: 4096,
                muted: true,
                volume: 1.0,
            },
        ]);
        owner.set_muted(false);
        owner.wait_idle();

        assert!(
            !backend.is_muted("dev_console::game-main"),
            "SYNC-QA-04: eConsole game session must still be recovered on world entry"
        );
        assert!(!ledger_path(&dir).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

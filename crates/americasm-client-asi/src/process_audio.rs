//! Mutes the game's own sound while no server session is running (after a kick or a disconnect),
//! so the world it left behind is not heard behind the server browser. The game, our voice chat
//! and our UI sounds all play from this process; Windows keeps one volume per process and device,
//! and this sets its mute flag on every active output device.
//!
//! All session-audio mute/restore work is owned by a single serialized worker (`SessionAudioOwner`)
//! so rapid disconnect/reconnect transitions can never finish out of order, obsolete transitions
//! are cancelled before touching COM audio sessions, and sessions the user had already muted
//! before disconnect retain their original mute state on reconnect.

use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// Narrow abstraction over the OS per-process audio session API so mute/restore ordering,
/// cancellation, and prior-mute preservation can be tested deterministically without touching
/// live system audio.
trait SessionAudioBackend: Send + Sync + 'static {
    /// Mutes all currently-unmuted render sessions owned by `pid`, recording their keys in
    /// `muted_by_us`. Sessions that were already muted by the user are left untouched and are NOT
    /// added to `muted_by_us`. Returns early if `should_cancel()` becomes `true`.
    fn mute_unmuted_sessions(
        &self,
        pid: u32,
        muted_by_us: &mut HashSet<String>,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<usize, String>;

    /// Unmutes ONLY sessions previously recorded in `muted_by_us` for `pid`, leaving any
    /// user-muted sessions and unrelated processes untouched.
    fn restore_muted_sessions(
        &self,
        pid: u32,
        muted_by_us: &mut HashSet<String>,
    ) -> Result<usize, String>;
}

#[derive(Default)]
struct OwnerState {
    /// `None` = never requested; `Some(true)` = want muted; `Some(false)` = want restored.
    desired: Option<bool>,
    /// Last state applied by the serialized worker (`None` before any mute has been applied).
    applied: Option<bool>,
    /// True while the worker is actively executing a backend call.
    busy: bool,
    /// True once the single serialized worker thread has been spawned.
    worker_started: bool,
    /// Set on `Drop` to stop the worker thread cleanly (used by unit tests).
    shutdown: bool,
}

/// Single serialized owner for this process's session-audio mute lifecycle.
struct SessionAudioOwner<B: SessionAudioBackend> {
    pid: u32,
    state: Arc<(Mutex<OwnerState>, Condvar)>,
    backend: Arc<B>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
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

    /// Requests muting (`true`) or restoring (`false`) this process's audio sessions.
    /// Returns immediately; work executes serially on the single owner worker thread.
    fn set_muted(&self, muted: bool) {
        let (lock, cv) = &*self.state;
        let need_spawn = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            // Unmuting before anything was ever muted has nothing to undo.
            if st.desired.is_none() && !muted {
                return;
            }
            if st.desired == Some(muted) {
                return;
            }
            st.desired = Some(muted);
            let spawn = !st.worker_started;
            if spawn {
                st.worker_started = true;
            }
            cv.notify_all();
            spawn
        };

        if need_spawn {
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
                    let mut st = lock.lock().unwrap_or_else(|err| err.into_inner());
                    st.worker_started = false;
                    crate::diag_log::log("process_audio", &format!("worker spawn error={e}"));
                }
            }
        }
    }

    fn worker_loop(pid: u32, state: Arc<(Mutex<OwnerState>, Condvar)>, backend: Arc<B>) {
        let mut muted_by_us: HashSet<String> = HashSet::new();
        let (lock, cv) = &*state;
        loop {
            let target = {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if st.shutdown {
                        return;
                    }
                    if let Some(want) = st.desired {
                        // Nothing to do if we already match `want` and have no leftover mutes.
                        let already_matched = st.applied == Some(want)
                            && (want || muted_by_us.is_empty());
                        if !already_matched {
                            // If `want == false` and we never actually muted anything (e.g. an
                            // earlier `set_muted(true)` was superseded before running), cancel
                            // without touching the backend at all.
                            if !want && muted_by_us.is_empty() {
                                st.applied = Some(false);
                                cv.notify_all();
                                continue;
                            }
                            st.busy = true;
                            break want;
                        }
                    }
                    st = cv.wait(st).unwrap_or_else(|e| e.into_inner());
                }
            };

            let should_cancel = || {
                let st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.shutdown || st.desired != Some(target)
            };

            let result = if target {
                backend.mute_unmuted_sessions(pid, &mut muted_by_us, &should_cancel)
            } else {
                backend.restore_muted_sessions(pid, &mut muted_by_us)
            };

            match result {
                Ok(n) => crate::diag_log::log(
                    "process_audio",
                    &format!("muted={target} sessions={n} tracked={}", muted_by_us.len()),
                ),
                Err(e) => {
                    crate::diag_log::log("process_audio", &format!("muted={target} error={e}"))
                }
            }

            {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                // If a mute was cancelled before touching any session, stay unmuted so a follow-up
                // `set_muted(false)` cancels cleanly without a redundant restore pass.
                if target && should_cancel_unlocked(&st, target) && muted_by_us.is_empty() {
                    st.applied = Some(false);
                } else {
                    st.applied = Some(target);
                }
                st.busy = false;
                cv.notify_all();
            }
        }
    }

    #[cfg(test)]
    fn wait_idle(&self) {
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().unwrap();
        while st.busy || (st.desired.is_some() && st.applied != st.desired) {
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
    ) -> Result<usize, String> {
        #[cfg(windows)]
        {
            unsafe { apply_windows_mute(pid, muted_by_us, should_cancel) }
        }
        #[cfg(not(windows))]
        {
            let _ = (pid, muted_by_us, should_cancel);
            Ok(0)
        }
    }

    fn restore_muted_sessions(
        &self,
        pid: u32,
        muted_by_us: &mut HashSet<String>,
    ) -> Result<usize, String> {
        #[cfg(windows)]
        {
            unsafe { apply_windows_restore(pid, muted_by_us) }
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            muted_by_us.clear();
            Ok(0)
        }
    }
}

static OWNER: OnceLock<SessionAudioOwner<OsSessionAudioBackend>> = OnceLock::new();

fn owner() -> &'static SessionAudioOwner<OsSessionAudioBackend> {
    OWNER.get_or_init(|| SessionAudioOwner::new(std::process::id(), Arc::new(OsSessionAudioBackend)))
}

/// Mutes or restores this process's sound. Returns at once; work runs serially on a single
/// session-audio owner thread and preserves any mute the user had set prior to disconnect.
pub fn set_muted(muted: bool) {
    owner().set_muted(muted);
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

/// # Safety
/// Plain COM calls on the dedicated serialized audio-mute thread.
#[cfg(windows)]
unsafe fn apply_windows_mute(
    pid: u32,
    muted_by_us: &mut HashSet<String>,
    should_cancel: &dyn Fn() -> bool,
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
                // unmuted, and only record sessions that *we* muted so reconnect restores them.
                let was_muted = volume.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                if was_muted {
                    continue;
                }
                if should_cancel() {
                    break;
                }
                let sess_id = control
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .and_then(|p| take_pwstr(p))
                    .or_else(|| {
                        control
                            .GetSessionIdentifier()
                            .ok()
                            .and_then(|p| take_pwstr(p))
                    })
                    .unwrap_or_else(|| format!("sess{s}"));
                let key = format!("{dev_id}::{sess_id}");
                if volume.SetMute(true, std::ptr::null()).is_ok() {
                    muted_by_us.insert(key);
                    changed += 1;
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
) -> Result<usize, String> {
    use windows::Win32::Media::Audio::{
        DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::core::Interface;

    if muted_by_us.is_empty() {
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
                let sess_id = control
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .and_then(|p| take_pwstr(p))
                    .or_else(|| {
                        control
                            .GetSessionIdentifier()
                            .ok()
                            .and_then(|p| take_pwstr(p))
                    })
                    .unwrap_or_else(|| format!("sess{s}"));
                let key = format!("{dev_id}::{sess_id}");
                if !muted_by_us.remove(&key) {
                    continue;
                }
                if let Ok(volume) = session.cast::<ISimpleAudioVolume>()
                    && volume.SetMute(false, std::ptr::null()).is_ok()
                {
                    changed += 1;
                }
            }
        }
        // Any remaining keys belonged to audio sessions that have since closed.
        muted_by_us.clear();
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[derive(Clone, Debug)]
    struct MockSession {
        key: String,
        pid: u32,
        muted: bool,
        volume: f32,
    }

    struct MockAudioBackend {
        sessions: Mutex<Vec<MockSession>>,
        /// Optional delay injected on muting to deterministically expose out-of-order completion
        /// if mute and unmute were allowed to race.
        mute_delay: Duration,
        /// Optional gate holding the worker at the start of mute until released, to verify
        /// cancellation of obsolete transitions superseded by an immediate reconnect.
        gate: Option<Arc<(Mutex<bool>, Condvar)>>,
        calls: Mutex<Vec<(String, bool)>>,
    }

    impl MockAudioBackend {
        fn new(sessions: Vec<MockSession>) -> Self {
            Self {
                sessions: Mutex::new(sessions),
                mute_delay: Duration::ZERO,
                gate: None,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn with_mute_delay(mut self, delay: Duration) -> Self {
            self.mute_delay = delay;
            self
        }

        fn with_gate(mut self, gate: Arc<(Mutex<bool>, Condvar)>) -> Self {
            self.gate = Some(gate);
            self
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
                let mut sessions = self.sessions.lock().unwrap();
                if let Some(s) = sessions.iter_mut().find(|s| s.key == key) {
                    s.muted = true;
                }
                muted_by_us.insert(key.clone());
                self.calls.lock().unwrap().push((key, true));
                changed += 1;
            }
            Ok(changed)
        }

        fn restore_muted_sessions(
            &self,
            pid: u32,
            muted_by_us: &mut HashSet<String>,
        ) -> Result<usize, String> {
            let mut changed = 0;
            let mut sessions = self.sessions.lock().unwrap();
            for s in sessions.iter_mut().filter(|s| s.pid == pid) {
                if muted_by_us.remove(&s.key) {
                    s.muted = false;
                    self.calls.lock().unwrap().push((s.key.clone(), false));
                    changed += 1;
                }
            }
            muted_by_us.clear();
            Ok(changed)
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

        // Disconnect mutes our process, reconnect restores it.
        owner.set_muted(true);
        owner.wait_idle();
        assert!(backend.is_muted("dev0::user-muted"));
        assert!(backend.is_muted("dev0::unmuted"));

        owner.set_muted(false);
        owner.wait_idle();
        // The session that was unmuted before disconnect is restored; the session the user
        // had already muted before disconnect MUST remain muted!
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

        // Force disconnect followed almost immediately by reconnect.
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

        // Queue mute, then immediately reconnect (unmute) before the gated mute applies.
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

        // Unmute before first mute is a strict no-op (never spawns or touches user mute).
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
}

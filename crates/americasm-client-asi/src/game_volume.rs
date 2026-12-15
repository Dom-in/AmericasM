//! The game's own sound volume, as resource scripts set it (`SetPlayerGameVolume`,
//! `SetPlayerAudioMuted`).
//!
//! Windows keeps one volume per audio session. The game plays in this process's default
//! session; voice chat and script sounds play in AmericasM's own session
//! ([`americasm_voice::AUX_AUDIO_SESSION_GUID`]), so turning the game down here leaves them
//! audible. The volume scale is used, never the mute flag, so this never fights the
//! disconnect mute in [`crate::process_audio`].
//!
//! Windows remembers a session's volume across launches. Before a session is turned down, its
//! own volume goes into `<data-mp>\audio-script-volume.txt`; it is put back when scripts return
//! to full volume, on disconnect, on exit and, after a crash, on the next launch.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Ledger of session volumes to put back, in `<data-mp>`.
pub const SCRIPT_VOLUME_LEDGER_FILENAME: &str = "audio-script-volume.txt";

/// Below this the scale counts as turned down.
const FULL_GAIN: f32 = 0.999;
/// A session whose volume moved this far from what was set was changed by the player.
const USER_CHANGE_EPS: f32 = 0.02;
/// How often sessions are checked while the game is turned down (new sessions, device changes).
const ACTIVE_POLL: Duration = Duration::from_secs(2);
/// How often sessions still owed a restore are looked for once scripts are back at full volume.
const RESTORE_POLL: Duration = Duration::from_secs(30);

/// One game audio session as seen in one pass: its persistent key and current volume.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionVolume {
    pub key: String,
    pub volume: f32,
}

/// Decides session volumes; no Windows calls, so it can be tested anywhere.
#[derive(Debug, Default)]
pub struct GameVolumeCore {
    /// Each turned-down session's own volume, to put back.
    originals: BTreeMap<String, f32>,
    /// What was last written per session, to notice a player changing it by hand.
    last_set: BTreeMap<String, f32>,
}

impl GameVolumeCore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads volumes owed from a previous run.
    pub fn with_originals(originals: BTreeMap<String, f32>) -> Self {
        Self {
            originals,
            last_set: BTreeMap::new(),
        }
    }

    pub fn owes_restore(&self) -> bool {
        !self.originals.is_empty()
    }

    pub fn originals(&self) -> &BTreeMap<String, f32> {
        &self.originals
    }

    /// One pass over the game's sessions at `gain` (`0.0..=1.0`). Returns the volumes to write
    /// and whether the ledger changed. A new original is recorded before its first write.
    pub fn plan(&mut self, sessions: &[SessionVolume], gain: f32) -> (Vec<(String, f32)>, bool) {
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mut writes = Vec::new();
        let mut ledger_changed = false;
        for s in sessions {
            let cur = s.volume.clamp(0.0, 1.0);
            if gain < FULL_GAIN {
                let original = match self.originals.get(&s.key) {
                    Some(&o) => {
                        let hand_changed = self
                            .last_set
                            .get(&s.key)
                            .is_some_and(|&set| (cur - set).abs() > USER_CHANGE_EPS);
                        if hand_changed && gain > 0.0 {
                            // The player moved the slider: take it as their new level.
                            let o = (cur / gain).clamp(0.0, 1.0);
                            self.originals.insert(s.key.clone(), o);
                            ledger_changed = true;
                            o
                        } else {
                            o
                        }
                    }
                    None => {
                        self.originals.insert(s.key.clone(), cur);
                        ledger_changed = true;
                        cur
                    }
                };
                let target = original * gain;
                if (cur - target).abs() > 0.001 {
                    writes.push((s.key.clone(), target));
                }
                self.last_set.insert(s.key.clone(), target);
            } else if let Some(original) = self.originals.remove(&s.key) {
                ledger_changed = true;
                self.last_set.remove(&s.key);
                if (cur - original).abs() > 0.001 {
                    writes.push((s.key.clone(), original));
                }
            }
        }
        (writes, ledger_changed)
    }

    /// A write failed: the session keeps its volume, so nothing is owed for it if it was new.
    pub fn write_failed(&mut self, key: &str, was_restore: bool) {
        if !was_restore {
            self.last_set.remove(key);
        }
    }
}

fn ledger_path(dir: &Path) -> PathBuf {
    dir.join(SCRIPT_VOLUME_LEDGER_FILENAME)
}

/// Reads `key<TAB>volume` lines.
pub fn parse_ledger(text: &str) -> BTreeMap<String, f32> {
    text.lines()
        .filter_map(|line| {
            let (key, vol) = line.rsplit_once('\t')?;
            let vol: f32 = vol.trim().parse().ok()?;
            (!key.is_empty() && vol.is_finite()).then(|| (key.to_owned(), vol.clamp(0.0, 1.0)))
        })
        .collect()
}

pub fn format_ledger(originals: &BTreeMap<String, f32>) -> String {
    let mut out = String::new();
    for (k, v) in originals {
        if !k.contains(['\t', '\n', '\r']) {
            out.push_str(&format!("{k}\t{v:.4}\n"));
        }
    }
    out
}

fn persist_ledger(dir: Option<&Path>, originals: &BTreeMap<String, f32>) {
    let Some(dir) = dir else {
        return;
    };
    let Ok(path) = crate::sp_isolation::guard_mp_write_path(&ledger_path(dir)) else {
        return;
    };
    if originals.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("txt.tmp");
    let body = format_ledger(originals);
    let ok = std::fs::File::create(&tmp)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(body.as_bytes())?;
            f.sync_all()
        })
        .is_ok();
    if !ok || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::write(&path, body.as_bytes());
        let _ = std::fs::remove_file(&tmp);
    }
}

#[derive(Default)]
struct State {
    gain: f32,
    storage_dir: Option<PathBuf>,
    /// Bumped on every change, so the worker runs a pass now.
    request_gen: u64,
    applied_gen: u64,
    worker_started: bool,
    busy: bool,
    pending_originals: Option<BTreeMap<String, f32>>,
}

struct Owner {
    state: Arc<(Mutex<State>, Condvar)>,
}

static OWNER: OnceLock<Owner> = OnceLock::new();

fn owner() -> &'static Owner {
    OWNER.get_or_init(|| Owner {
        state: Arc::new((
            Mutex::new(State {
                gain: 1.0,
                ..State::default()
            }),
            Condvar::new(),
        )),
    })
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

impl Owner {
    fn request(&self, f: impl FnOnce(&mut State)) {
        let (m, cv) = &*self.state;
        let spawn = {
            let mut st = lock(m);
            f(&mut st);
            st.request_gen = st.request_gen.wrapping_add(1);
            let spawn = !st.worker_started;
            st.worker_started = true;
            cv.notify_all();
            spawn
        };
        if spawn {
            let state = Arc::clone(&self.state);
            let spawned = std::thread::Builder::new()
                .name("americasm-game-volume".into())
                .spawn(move || worker(state));
            if spawned.is_err() {
                lock(m).worker_started = false;
            }
        }
    }
}

fn worker(state: Arc<(Mutex<State>, Condvar)>) {
    let pid = std::process::id();
    let mut core = GameVolumeCore::new();
    let (m, cv) = &*state;
    loop {
        let (gain, dir, target_gen) = {
            let mut st = lock(m);
            if let Some(owed) = st.pending_originals.take() {
                let mut merged = core.originals().clone();
                for (k, v) in owed {
                    merged.entry(k).or_insert(v);
                }
                core = GameVolumeCore::with_originals(merged);
            }
            let idle = st.applied_gen == st.request_gen;
            if idle {
                let wait = if st.gain < FULL_GAIN {
                    Some(ACTIVE_POLL)
                } else if core.owes_restore() {
                    Some(RESTORE_POLL)
                } else {
                    None
                };
                st = match wait {
                    Some(d) => cv.wait_timeout(st, d).unwrap_or_else(|e| e.into_inner()).0,
                    None => cv.wait(st).unwrap_or_else(|e| e.into_inner()),
                };
            }
            st.busy = true;
            (st.gain, st.storage_dir.clone(), st.request_gen)
        };
        if gain < FULL_GAIN || core.owes_restore() {
            let sessions = list_game_sessions(pid);
            let (writes, ledger_changed) = core.plan(&sessions, gain);
            if ledger_changed {
                // Recorded before any write, so a crash right after still restores.
                persist_ledger(dir.as_deref(), core.originals());
            }
            for (key, vol) in writes {
                if !set_session_volume(pid, &key, vol) {
                    core.write_failed(&key, gain >= FULL_GAIN);
                }
            }
        }
        let mut st = lock(m);
        st.busy = false;
        st.applied_gen = target_gen;
        cv.notify_all();
    }
}

/// Loads volumes left owed by a crash and starts putting them back. Call once `<data-mp>` is
/// known.
pub fn init_and_recover_on_boot(data_mp_dir: &Path) {
    let owed = std::fs::read_to_string(ledger_path(data_mp_dir))
        .map(|t| parse_ledger(&t))
        .unwrap_or_default();
    let dir = data_mp_dir.to_path_buf();
    owner().request(move |st| {
        if st.storage_dir.is_none() {
            st.storage_dir = Some(dir);
        }
        if !owed.is_empty() {
            st.pending_originals = Some(owed);
        }
    });
}

/// Sets the scale applied to the game's sound (`0.0` = silent, `1.0` = the player's own level).
pub fn set_game_gain(gain: f32) {
    let gain = if gain.is_finite() {
        gain.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let (m, _) = &*owner().state;
    let unchanged = {
        let st = lock(m);
        (st.gain - gain).abs() < 0.0005 && st.worker_started
    };
    if unchanged || (gain >= FULL_GAIN && !lock(m).worker_started) {
        return;
    }
    owner().request(move |st| st.gain = gain);
}

/// Puts the game back at the player's level and waits up to `timeout` for it (exit paths).
pub fn shutdown_and_restore_sync(timeout: Duration) -> bool {
    let (m, cv) = &*owner().state;
    if !lock(m).worker_started {
        return true;
    }
    owner().request(|st| st.gain = 1.0);
    let target = lock(m).request_gen;
    let deadline = Instant::now() + timeout;
    let mut st = lock(m);
    while st.busy || st.applied_gen != target {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        st = cv
            .wait_timeout(st, deadline - now)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    true
}

#[cfg(windows)]
fn is_aux_session(identifier: &str) -> bool {
    identifier
        .to_ascii_uppercase()
        .contains(americasm_voice::AUX_AUDIO_SESSION_GUID_STR)
}

#[cfg(windows)]
unsafe fn take_pwstr(p: windows::core::PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let text = unsafe { p.to_string().ok() };
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const std::ffi::c_void)) };
    text
}

/// Calls `f(key, volume)` for every game session of `pid` on every active output device.
#[cfg(windows)]
unsafe fn for_each_game_session(
    pid: u32,
    mut f: impl FnMut(&str, &windows::Win32::Media::Audio::ISimpleAudioVolume),
) {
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
        let Ok(devices) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let Ok(list) = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return;
        };
        for d in 0..list.GetCount().unwrap_or(0) {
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
                let Some(ident) = control.GetSessionIdentifier().ok().and_then(|p| take_pwstr(p))
                else {
                    continue;
                };
                if is_aux_session(&ident) {
                    continue;
                }
                let Ok(volume) = session.cast::<ISimpleAudioVolume>() else {
                    continue;
                };
                f(&format!("{dev_id}::{ident}"), &volume);
            }
        }
    }
}

fn list_game_sessions(pid: u32) -> Vec<SessionVolume> {
    #[cfg(windows)]
    {
        let mut out = Vec::new();
        unsafe {
            for_each_game_session(pid, |key, vol| {
                if let Ok(v) = vol.GetMasterVolume() {
                    out.push(SessionVolume {
                        key: key.to_owned(),
                        volume: v,
                    });
                }
            });
        }
        out
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        Vec::new()
    }
}

fn set_session_volume(pid: u32, key: &str, volume: f32) -> bool {
    #[cfg(windows)]
    {
        let mut ok = false;
        unsafe {
            for_each_game_session(pid, |k, vol| {
                if k == key {
                    ok |= vol
                        .SetMasterVolume(volume.clamp(0.0, 1.0), std::ptr::null())
                        .is_ok();
                }
            });
        }
        ok
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, key, volume);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(key: &str, volume: f32) -> SessionVolume {
        SessionVolume {
            key: key.to_owned(),
            volume,
        }
    }

    #[test]
    fn turning_down_records_the_players_level_first_and_restores_it() {
        let mut core = GameVolumeCore::new();
        let (w, changed) = core.plan(&[s("a", 0.8)], 0.5);
        assert!(changed);
        assert_eq!(w, vec![("a".to_owned(), 0.4)]);
        assert_eq!(core.originals().get("a"), Some(&0.8));
        // Next pass at the same gain: nothing to do.
        let (w, changed) = core.plan(&[s("a", 0.4)], 0.5);
        assert!(w.is_empty() && !changed);
        // Muted.
        let (w, _) = core.plan(&[s("a", 0.4)], 0.0);
        assert_eq!(w, vec![("a".to_owned(), 0.0)]);
        // Back to full: the player's own 0.8, and nothing owed afterwards.
        let (w, changed) = core.plan(&[s("a", 0.0)], 1.0);
        assert!(changed);
        assert_eq!(w, vec![("a".to_owned(), 0.8)]);
        assert!(!core.owes_restore());
    }

    #[test]
    fn a_session_that_comes_back_later_is_still_restored() {
        let mut owed = BTreeMap::new();
        owed.insert("game".to_owned(), 0.9);
        let mut core = GameVolumeCore::with_originals(owed);
        let (w, _) = core.plan(&[], 1.0);
        assert!(w.is_empty());
        assert!(core.owes_restore(), "kept until the session shows up");
        let (w, _) = core.plan(&[s("game", 0.0)], 1.0);
        assert_eq!(w, vec![("game".to_owned(), 0.9)]);
        assert!(!core.owes_restore());
    }

    #[test]
    fn a_slider_moved_by_hand_becomes_the_new_level() {
        let mut core = GameVolumeCore::new();
        core.plan(&[s("a", 1.0)], 0.5);
        let (w, changed) = core.plan(&[s("a", 0.3)], 0.5);
        assert!(changed);
        assert!(w.is_empty(), "the player's 0.3 is kept, not fought");
        assert_eq!(core.originals().get("a"), Some(&0.6));
    }

    #[test]
    fn ledger_round_trip() {
        let mut m = BTreeMap::new();
        m.insert("{0.0.0}.{dev}::sess|game.exe%b{00}".to_owned(), 0.75);
        let text = format_ledger(&m);
        assert_eq!(parse_ledger(&text), m);
        assert!(parse_ledger("junk\nno-tab 0.5\nk\tNaN\n").is_empty());
    }
}

//! A game that AmericasM.exe starts for one join (`AMERICASM_HANDOFF` names a status file).
//!
//! The game boots hidden and muted and writes how the join goes to the status file, which the
//! menu shows in its join popup, and its window, which the menu puts inside its own: AmericasM is
//! one window. Once the world loads the game shows there and plays (a game the menu did not
//! take in goes where the menu window is, `AMERICASM_HANDOFF_RECT`). When the player leaves the
//! server the game writes why and closes: the menu comes back, and the next join starts a fresh
//! game. Without `AMERICASM_HANDOFF` nothing here runs.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::overlay_ui::OverlayScreen;

/// Status file the menu reads. Set by AmericasM.exe for a game it starts.
pub const HANDOFF_ENV: &str = "AMERICASM_HANDOFF";
/// The menu window's handle: it keeps the keyboard while this game loads out of sight.
pub const HANDOFF_MENU_ENV: &str = "AMERICASM_HANDOFF_MENU";

static STATUS_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);

/// The status file of this game, when AmericasM.exe started it for a join.
pub fn status_path() -> Option<&'static Path> {
    STATUS_PATH
        .get_or_init(|| {
            std::env::var_os(HANDOFF_ENV)
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
        })
        .as_deref()
}

/// Whether this game was started by the menu for one join.
pub fn active() -> bool {
    status_path().is_some()
}

/// What the menu needs to know about the join, read from the in-game overlay.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HandoffView {
    pub screen: Option<OverlayScreen>,
    pub join_stage: u8,
    pub synced: usize,
    pub total: usize,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub failures: usize,
    pub server_name: String,
    pub reason: Option<String>,
    /// The server's own loading screen, as one line of JSON.
    pub theme: Option<String>,
}

/// One status the game reports.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HandoffStatus {
    /// `booting`, `joining`, `shown` or `left`.
    pub phase: &'static str,
    pub view: HandoffView,
    pub shaders: Option<(u64, u64)>,
    /// The game's main window, for the menu to take in.
    pub window: Option<isize>,
}

impl HandoffStatus {
    /// `key=value` lines; values never hold a line break.
    pub fn to_text(&self) -> String {
        let v = &self.view;
        let mut out = format!(
            "phase={}\njoin_stage={}\nsynced={}\ntotal={}\nfiles_done={}\nfiles_total={}\nbytes_done={}\nbytes_total={}\nfailures={}\n",
            self.phase,
            v.join_stage,
            v.synced,
            v.total,
            v.files_done,
            v.files_total,
            v.bytes_done,
            v.bytes_total,
            v.failures
        );
        if let Some((done, total)) = self.shaders {
            out.push_str(&format!("shaders_done={done}\nshaders_total={total}\n"));
        }
        if let Some(hwnd) = self.window {
            out.push_str(&format!("window={hwnd}\n"));
        }
        if !v.server_name.is_empty() {
            out.push_str("server_name=");
            out.push_str(&v.server_name.replace(['\r', '\n'], " "));
            out.push('\n');
        }
        if let Some(theme) = &v.theme {
            out.push_str("theme=");
            out.push_str(&theme.replace(['\r', '\n'], " "));
            out.push('\n');
        }
        if let Some(reason) = &v.reason {
            out.push_str("reason=");
            out.push_str(&reason.replace(['\r', '\n'], " "));
            out.push('\n');
        }
        out
    }
}

/// The phase for a view: the game is in the menu only before its join started; once it joined,
/// or when a join failed faster than this watcher looks, the menu screen means the player left.
pub fn phase_for(view: Option<&HandoffView>, joined: bool, shown: bool) -> &'static str {
    let screen = view.and_then(|v| v.screen);
    let failed = view.is_some_and(|v| v.reason.is_some());
    match screen {
        Some(OverlayScreen::StartupBrowser) if joined || failed => "left",
        Some(OverlayScreen::Loading | OverlayScreen::InWorld) if shown => "shown",
        Some(OverlayScreen::Loading | OverlayScreen::InWorld) => "joining",
        _ => "booting",
    }
}

/// Whether the game shows: the player is in the world, or the join needs them (resources that
/// failed to load). Until then the menu window shows the join and the loading screen.
pub fn should_show(view: &HandoffView) -> bool {
    match view.screen {
        Some(OverlayScreen::InWorld) => true,
        Some(OverlayScreen::Loading) => view.failures > 0,
        _ => false,
    }
}

/// Writes the status so the menu never reads half a file.
fn write_status(path: &Path, status: &HandoffStatus) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, status.to_text()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Starts the handoff watcher once, when the menu started this game.
/// As early as the mod starts: a game the menu started keeps its windows out of sight.
pub fn hide_windows_early() {
    if active() {
        windows::hide_on_show();
    }
}

pub fn start() {
    let Some(path) = status_path().map(Path::to_path_buf) else {
        return;
    };
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    // Hide each window of this game the moment it shows, so no empty window flashes up.
    windows::hide_on_show();
    crate::diag_log::log("handoff", &format!("started status={}", path.display()));
    let _ = std::thread::Builder::new()
        .name("cta-handoff".to_owned())
        .spawn(move || watch(&path));
}

/// True when this round has nothing to say: the overlay was busy and a status is already out.
/// Only the first status may come without the overlay (the game is still booting).
fn keep_last_status(view: Option<&HandoffView>, last: &str) -> bool {
    view.is_none() && !last.is_empty()
}

fn watch(path: &Path) {
    let mut hidden = windows::HiddenWindows::default();
    let mut joined = false;
    let mut shown = false;
    let mut last = String::new();
    let mut last_mute = None::<Instant>;
    let menu = std::env::var(HANDOFF_MENU_ENV)
        .ok()
        .and_then(|raw| raw.trim().parse::<isize>().ok());
    loop {
        if !shown {
            hidden.hide_own();
            if let Some(menu) = menu {
                windows::give_focus_back(menu);
            }
            if last_mute.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                crate::process_audio::set_muted(true);
                last_mute = Some(Instant::now());
            }
        }
        let view = crate::overlay_d3d12::handoff_view();
        // The overlay is busy this instant: keep the last status rather than report an empty
        // one (the menu would flash back to its own loading screen for that frame).
        if keep_last_status(view.as_ref(), &last) {
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }
        if view.as_ref().is_some_and(|v| {
            matches!(
                v.screen,
                Some(OverlayScreen::Loading | OverlayScreen::InWorld)
            )
        }) {
            joined = true;
        }
        if !shown && view.as_ref().is_some_and(should_show) {
            windows::stop_hiding();
            hidden.show_all();
            crate::process_audio::set_muted(false);
            shown = true;
            crate::diag_log::log("handoff", "shown");
        }
        let phase = phase_for(view.as_ref(), joined, shown);
        let status = HandoffStatus {
            phase,
            view: view.unwrap_or_default(),
            shaders: crate::host_pipelines::snapshot()
                .filter(|b| b.building())
                .map(|b| (b.peak.saturating_sub(b.remaining), b.peak)),
            window: hidden.main(),
        };
        let text = status.to_text();
        if text != last {
            write_status(path, &status);
            last = text;
        }
        if phase == "left" {
            // Every join is a fresh game: leaving the server closes this one.
            crate::diag_log::log(
                "handoff",
                &format!(
                    "left reason={}",
                    status.view.reason.as_deref().unwrap_or("")
                ),
            );
            crate::runtime::detach();
            std::process::exit(0);
        }
        std::thread::sleep(if shown {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(40)
        });
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetParent, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
        SetForegroundWindow,
    };

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// True until the world loads: windows of this game that show get hidden at once.
    static HOLD: AtomicBool = AtomicBool::new(true);
    static HOOKED: AtomicBool = AtomicBool::new(false);
    /// Windows the show hook hid, for `HiddenWindows` to show later.
    static SEEN: Mutex<Vec<isize>> = Mutex::new(Vec::new());

    const EVENT_OBJECT_SHOW: u32 = 0x8002;
    const WINEVENT_OUTOFCONTEXT: u32 = 0;
    const GA_ROOT: u32 = 2;

    type WinEventProc = unsafe extern "system" fn(isize, u32, HWND, i32, i32, u32, u32);

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWinEventHook(
            event_min: u32,
            event_max: u32,
            module: isize,
            proc_: Option<WinEventProc>,
            process: u32,
            thread: u32,
            flags: u32,
        ) -> isize;
        fn GetAncestor(hwnd: HWND, flags: u32) -> HWND;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: HWND,
            attr: u32,
            value: *const core::ffi::c_void,
            size: u32,
        ) -> i32;
    }

    const DWMWA_CLOAK: u32 = 13;

    /// Cloaked windows stay out of sight at once, even while the game's own thread is too busy
    /// loading to act on a hide; the game still draws into them.
    fn cloak(hwnd: HWND, on: bool) {
        let value: i32 = on.into();
        // SAFETY: a window of this process; `value` outlives the call.
        unsafe {
            DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const value).cast(), 4);
        }
    }

    /// Takes a window out of sight. Only cloaked, never hidden: the game keeps its windows
    /// exactly as when started on its own (a hidden main window makes it open another one).
    fn hide(hwnd: HWND) {
        cloak(hwnd, true);
    }

    unsafe extern "system" fn on_show(
        _hook: isize,
        _event: u32,
        hwnd: HWND,
        object: i32,
        child: i32,
        _thread: u32,
        _time: u32,
    ) {
        // Only whole windows (OBJID_WINDOW, CHILDID_SELF) while the game is still held back.
        if object != 0 || child != 0 || hwnd.is_null() || !HOLD.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: plain user32 queries and a hide on a window handle the system just gave us.
        unsafe {
            let parent = GetParent(hwnd);
            let mut parent_pid = 0u32;
            if !parent.is_null() {
                GetWindowThreadProcessId(parent, &mut parent_pid);
            }
            // A top-level window, or the game's window inside the menu window (another process).
            let top = GetAncestor(hwnd, GA_ROOT) == hwnd;
            let embedded = !parent.is_null() && parent_pid != GetCurrentProcessId();
            if !(top || embedded) {
                return;
            }
        }
        hide(hwnd);
        if let Ok(mut seen) = SEEN.lock()
            && !seen.contains(&(hwnd as isize))
        {
            seen.push(hwnd as isize);
        }
    }

    /// Starts a thread whose event hook hides every window of this process that shows.
    pub fn hide_on_show() {
        if HOOKED.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("cta-handoff-hide".to_owned())
            .spawn(|| {
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    DispatchMessageW, GetMessageW, MSG, TranslateMessage,
                };
                // SAFETY: out-of-context hook for this process; its callback runs on this
                // thread, which pumps messages for as long as the game runs.
                unsafe {
                    let hook = SetWinEventHook(
                        EVENT_OBJECT_SHOW,
                        EVENT_OBJECT_SHOW,
                        0,
                        Some(on_show),
                        GetCurrentProcessId(),
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    );
                    if hook == 0 {
                        return;
                    }
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            });
    }

    /// A cloaked window of this game took the keyboard (Windows activates a new game's first
    /// window): hand it back to the menu window the player looks at.
    pub fn give_focus_back(menu: isize) {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        // SAFETY: plain user32 queries; `menu` is a window of another process or gone.
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, &mut pid);
            if pid == GetCurrentProcessId() {
                SetForegroundWindow(menu as HWND);
            }
        }
    }

    /// The world loaded: windows may show from now on.
    pub fn stop_hiding() {
        HOLD.store(false, Ordering::Release);
    }

    /// The game's own windows, hidden until the world loads.
    #[derive(Default)]
    pub struct HiddenWindows {
        hidden: Vec<isize>,
    }

    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` is the `Vec` handed to `EnumWindows` below, alive for the call.
        let out = unsafe { &mut *(lparam as *mut Vec<isize>) };
        let mut pid = 0u32;
        // SAFETY: plain user32 queries on a window handle from `EnumWindows`.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == GetCurrentProcessId() && IsWindowVisible(hwnd) != 0 {
                out.push(hwnd as isize);
            }
        }
        1
    }

    impl HiddenWindows {
        /// Cloaks every visible top-level window of this process.
        pub fn hide_own(&mut self) {
            let mut found: Vec<isize> = SEEN.lock().map(|s| s.clone()).unwrap_or_default();
            // SAFETY: `collect` only writes to `found`, which outlives the call.
            unsafe {
                EnumWindows(Some(collect), &mut found as *mut Vec<isize> as LPARAM);
            }
            for hwnd in found {
                hide(hwnd as HWND);
                if !self.hidden.contains(&hwnd) {
                    self.hidden.push(hwnd);
                }
            }
        }

        /// The biggest hidden window that is not this mod's own: the game's.
        pub fn main(&self) -> Option<isize> {
            let game = self
                .hidden
                .iter()
                .copied()
                .filter(|&h| !is_mod_window(h as HWND));
            game.max_by_key(|&hwnd| {
                let mut rc: RECT = unsafe { std::mem::zeroed() };
                // SAFETY: a window of this process; a closed one leaves `rc` empty.
                unsafe {
                    GetWindowRect(hwnd as HWND, &mut rc);
                }
                i64::from(rc.right - rc.left) * i64::from(rc.bottom - rc.top)
            })
        }

        /// Shows the game as it set itself up: every window loses its cloak.
        pub fn show_all(&mut self) {
            for &hwnd in &self.hidden {
                cloak(hwnd as HWND, false);
            }
            if let Some(main) = self.main() {
                // SAFETY: a window of this process.
                unsafe {
                    SetForegroundWindow(main as HWND);
                }
            }
        }
    }

    /// Windows of this mod (its in-game browser host and the like) use classes named after it.
    fn is_mod_window(hwnd: HWND) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
        let mut buf = [0u16; 64];
        // SAFETY: `buf` outlives the call and its length is passed.
        let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
            .to_ascii_lowercase()
            .starts_with("americasm")
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
mod windows {
    #[derive(Default)]
    pub struct HiddenWindows;

    pub fn hide_on_show() {}
    pub fn give_focus_back(_menu: isize) {}
    pub fn stop_hiding() {}

    impl HiddenWindows {
        pub fn main(&self) -> Option<isize> {
            None
        }
        pub fn hide_own(&mut self) {}
        pub fn show_all(&mut self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_overlay_never_resets_the_status_to_booting() {
        // Before anything was written, the game reports that it boots.
        assert!(!keep_last_status(None, ""));
        // Mid-join, a busy overlay keeps the last status (theme, stage) as it was.
        assert!(keep_last_status(None, "phase=joining\ntheme={}\n"));
        assert!(!keep_last_status(
            Some(&HandoffView::default()),
            "phase=joining\n"
        ));
    }
    use crate::overlay_ui::LoadingStage;

    fn view(screen: OverlayScreen, stage: LoadingStage) -> HandoffView {
        HandoffView {
            screen: Some(screen),
            join_stage: stage.step_index(),
            ..HandoffView::default()
        }
    }

    #[test]
    fn the_game_shows_once_the_world_loads_or_the_player_is_needed() {
        assert!(!should_show(&view(
            OverlayScreen::StartupBrowser,
            LoadingStage::Resolving
        )));
        assert!(!should_show(&view(
            OverlayScreen::Loading,
            LoadingStage::SyncingResources
        )));
        assert!(!should_show(&view(
            OverlayScreen::Loading,
            LoadingStage::LoadingWorld
        )));
        assert!(!should_show(&view(
            OverlayScreen::Loading,
            LoadingStage::EnteringWorld
        )));
        assert!(should_show(&view(
            OverlayScreen::InWorld,
            LoadingStage::EnteringWorld
        )));
        let mut failing = view(OverlayScreen::Loading, LoadingStage::SyncingResources);
        failing.failures = 1;
        assert!(should_show(&failing));
    }

    #[test]
    fn the_menu_screen_means_left_only_after_the_join_started() {
        let browser = view(OverlayScreen::StartupBrowser, LoadingStage::Resolving);
        assert_eq!(phase_for(None, false, false), "booting");
        assert_eq!(phase_for(Some(&browser), false, false), "booting");
        let loading = view(OverlayScreen::Loading, LoadingStage::Connecting);
        assert_eq!(phase_for(Some(&loading), true, false), "joining");
        assert_eq!(phase_for(Some(&loading), true, true), "shown");
        assert_eq!(phase_for(Some(&browser), true, true), "left");
        let failed_fast = HandoffView {
            reason: Some("No answer".to_owned()),
            ..browser
        };
        assert_eq!(phase_for(Some(&failed_fast), false, false), "left");
    }

    #[test]
    fn the_status_reads_back_as_lines() {
        let status = HandoffStatus {
            phase: "left",
            view: HandoffView {
                reason: Some("Kicked\r\nby admin".to_owned()),
                ..HandoffView::default()
            },
            shaders: Some((40, 80)),
            window: Some(4242),
        };
        let text = status.to_text();
        assert!(text.contains("phase=left\n"));
        assert!(text.contains("shaders_done=40\nshaders_total=80\n"));
        assert!(text.contains("reason=Kicked  by admin\n"));
        assert!(text.contains("window=4242\n"));
    }
}

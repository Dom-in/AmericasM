//! The AmericasM menu window: the in-game menu (server browser and join popup) in a window of
//! its own.
//!
//! Joining a server starts a fresh game, hidden. Its window goes inside this one, so AmericasM is
//! one window. The join popup shows the game starting ("Building shaders x/y" on a first start),
//! then the join's own steps as the game reports them (`americasm::game_handoff`). Once the
//! world loads the game shows in this window. When the player leaves the server the game closes
//! and this menu is back, so every join is a fresh game.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Child;
use std::ptr::{null, null_mut};
use std::time::Instant;

use americasm::game_handoff::{HANDOFF_ENV, HANDOFF_MENU_ENV};
use americasm::join_gate::LoadingDownload;
use americasm::overlay_input::{InputTracker, process_window_message_scaled, read_clipboard_text};
use americasm::overlay_ui::{
    GameBoot, InWorldHudSnapshot, LoadingStage, OverlayCanvas, OverlayCommand, OverlayScreen,
    StandaloneOverlayUi,
};
use anyhow::Result;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, GetDC, PAINTSTRUCT,
    ReleaseDC, SetDIBitsToDevice,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, IDC_ARROW, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SM_CXSCREEN,
    SM_CYSCREEN, SW_HIDE, SW_MAXIMIZE, SW_SHOW, SetForegroundWindow, SetTimer, ShowWindow,
    TranslateMessage, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONDOWN, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSEXW, WS_CLIPCHILDREN,
    WS_OVERLAPPEDWINDOW,
};

const TIMER_FRAME: usize = 1;

/// The game started for the current join.
struct JoinGame {
    child: Child,
    status: PathBuf,
    /// The game's multiplayer data folder (its crash guard's file).
    data_dir: Option<PathBuf>,
    endpoint: String,
    server_name: String,
    /// The game is in the world and shows in place of this window.
    shown: bool,
    phase: String,
    reason: Option<String>,
}

struct Menu {
    hwnd: HWND,
    target_dir: PathBuf,
    ui: StandaloneOverlayUi,
    canvas: OverlayCanvas,
    tracker: InputTracker,
    bgra: Vec<u8>,
    hud: InWorldHudSnapshot,
    game: Option<JoinGame>,
    joins: u32,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

/// One status the game wrote: `key=value` lines.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct GameStatus {
    pub phase: String,
    pub join_stage: u8,
    pub synced: usize,
    pub total: usize,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub shaders: Option<(u64, u64)>,
    pub reason: Option<String>,
    pub window: Option<isize>,
    pub theme: Option<String>,
    pub server_name: Option<String>,
}

pub(crate) fn parse_status(text: &str) -> GameStatus {
    let mut st = GameStatus::default();
    let mut shaders = (None, None);
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let num = || v.trim().parse::<u64>().unwrap_or(0);
        match k {
            "phase" => st.phase = v.trim().to_owned(),
            "join_stage" => st.join_stage = num().min(6) as u8,
            "synced" => st.synced = num() as usize,
            "total" => st.total = num() as usize,
            "files_done" => st.files_done = num() as usize,
            "files_total" => st.files_total = num() as usize,
            "bytes_done" => st.bytes_done = num(),
            "bytes_total" => st.bytes_total = num(),
            "shaders_done" => shaders.0 = Some(num()),
            "shaders_total" => shaders.1 = Some(num()),
            "reason" => st.reason = Some(v.trim().to_owned()).filter(|r| !r.is_empty()),
            "server_name" => {
                st.server_name = Some(v.trim().to_owned()).filter(|n| !n.is_empty());
            }
            "theme" => st.theme = Some(v.trim().to_owned()).filter(|t| !t.is_empty()),
            "window" => st.window = v.trim().parse::<isize>().ok().filter(|&h| h != 0),
            _ => {}
        }
    }
    if let (Some(d), Some(t)) = shaders {
        st.shaders = Some((d, t));
    }
    st
}

fn stage_of(index: u8) -> LoadingStage {
    LoadingStage::ALL
        .get(usize::from(index.max(1)) - 1)
        .copied()
        .unwrap_or(LoadingStage::Resolving)
}

/// Shows the join as the game reports it: the popup while it starts and joins, then the loading
/// screen (the server's own when it has one) with the shaders the game builds.
fn apply_status(ui: &mut StandaloneOverlayUi, st: &GameStatus) {
    americasm::host_pipelines::set_reported(st.shaders.map(|(done, total)| {
        americasm::host_pipelines::PipelineBuild {
            remaining: total.saturating_sub(done),
            peak: total,
            free_ram_mb: None,
        }
    }));
    let theme = st
        .theme
        .as_deref()
        .and_then(americasm::overlay_ui::LoadingScreenTheme::from_json);
    if ui.loading_theme != theme {
        ui.set_loading_theme(theme);
    }
    // The game knows the server's name from the server itself.
    if let Some(name) = st.server_name.as_ref()
        && *name != ui.loading_endpoint
    {
        ui.loading_server_name.clone_from(name);
    }
    match st.phase.as_str() {
        "booting" | "" => {
            ui.game_boot = Some(GameBoot {
                ready: false,
                shaders: st.shaders,
            });
        }
        _ => {
            ui.game_boot = Some(GameBoot {
                ready: true,
                shaders: None,
            });
            ui.set_loading_stage(stage_of(st.join_stage));
            ui.set_loading_resource_progress(st.synced, st.total);
            ui.set_loading_download((st.files_total > 0).then(|| LoadingDownload {
                files_done: st.files_done,
                files_total: st.files_total,
                bytes_done: st.bytes_done,
                bytes_total: st.bytes_total,
                ..LoadingDownload::default()
            }));
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Opens the menu. `join` starts a join to that address at once (a link).
pub fn run_menu_window(target_dir: PathBuf, join: Option<String>) -> Result<()> {
    let data_mp = target_dir.join(americasm_installer::DATA_MP_SUBDIR);
    let mut ui = StandaloneOverlayUi::new(americasm::discovery::default_masterlist_url());
    ui.configure_known_servers_path(&data_mp.join("known_servers.json"));
    ui.configure_ui_storage_dir(&data_mp);
    ui.trigger_directory_refresh();

    unsafe {
        let hinstance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null());
        let class = wide("AmericasMMenuWnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0x0008, // CS_DBLCLKS
            lpfnWndProc: Some(menu_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: crate::gui::app_icon(hinstance, 32),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: crate::gui::app_icon(hinstance, 16),
        };
        RegisterClassExW(&wc);
        // 16:9 at most 80% of the screen, centered.
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let w = (sw * 8 / 10).min(sh * 8 / 10 * 16 / 9).max(960);
        let h = w * 9 / 16;
        let title = wide("AmericasM");
        // The size the window had when it last closed, if it is still on a screen.
        let placement_path = data_mp.join("config").join(PLACEMENT_FILE);
        let saved = std::fs::read_to_string(&placement_path)
            .ok()
            .and_then(|text| parse_placement(&text))
            .filter(placement_on_screen);
        let (x, y, w, h) = match saved {
            Some(p) => (p.x, p.y, p.w, p.h),
            None => ((sw - w) / 2, (sh - h) / 2, w, h),
        };
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        if hwnd.is_null() {
            anyhow::bail!("failed to create the AmericasM menu window");
        }
        crate::gui::dark_title_bar(hwnd);
        MENU.with(|m| {
            *m.borrow_mut() = Some(Menu {
                hwnd,
                target_dir,
                ui,
                canvas: OverlayCanvas::new(1280, 720),
                tracker: InputTracker::default(),
                bgra: Vec::new(),
                hud: InWorldHudSnapshot::default(),
                game: None,
                joins: 0,
            });
        });
        resize_canvas(hwnd);
        if let Some(address) = join {
            with_menu(|m| {
                if let Some(cmd) = m.ui.start_join_check_for_address(&address) {
                    m.handle(cmd);
                }
            });
        }
        let maximized = saved.map(|p| p.maximized).unwrap_or(false);
        ShowWindow(hwnd, if maximized { SW_MAXIMIZE } else { SW_SHOW });
        SetForegroundWindow(hwnd);
        SetTimer(hwnd, TIMER_FRAME, 16, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    MENU.with(|m| {
        if let Some(mut menu) = m.borrow_mut().take() {
            menu.stop_game();
        }
    });
    Ok(())
}

/// True when more mouse or key input is queued, so a burst of moves draws once.
fn more_input_waiting() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetQueueStatus, QS_KEY, QS_MOUSE};
    unsafe { (GetQueueStatus(QS_MOUSE | QS_KEY) >> 16) & (QS_MOUSE | QS_KEY) != 0 }
}

fn with_menu<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    MENU.with(|m| m.try_borrow_mut().ok()?.as_mut().map(f))
}

fn resize_canvas(hwnd: HWND) {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        GetClientRect(hwnd, &mut rc);
    }
    let (w, h) = ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1));
    with_menu(|m| {
        m.canvas.resize_physical(w as u32, h as u32);
        m.ui.invalidate_render_cache();
    });
}

impl Menu {
    fn handle(&mut self, cmd: OverlayCommand) {
        match cmd {
            OverlayCommand::Connect {
                endpoint,
                server_name,
            } => self.start_game(endpoint, server_name),
            OverlayCommand::CancelConnect => self.stop_game(),
            OverlayCommand::Quit => unsafe {
                DestroyWindow(self.hwnd);
            },
            _ => {}
        }
    }

    /// Starts a fresh game for the join, hidden under this window.
    fn start_game(&mut self, endpoint: String, server_name: String) {
        self.stop_game();
        let target = match americasm_installer::parse_americasm_deep_link(
            &americasm_installer::deeplink::build_join_link(&endpoint),
        ) {
            Ok(t) => t,
            Err(err) => {
                self.ui.show_disconnect_card(endpoint, server_name, err);
                return;
            }
        };
        self.joins += 1;
        let status = std::env::temp_dir().join(format!(
            "americasm-join-{}-{}.txt",
            std::process::id(),
            self.joins
        ));
        let _ = std::fs::remove_file(&status);
        crate::gui::set_extra_launch_env(vec![
            (
                HANDOFF_ENV.to_owned(),
                status.to_string_lossy().into_owned(),
            ),
            (
                HANDOFF_MENU_ENV.to_owned(),
                (self.hwnd as isize).to_string(),
            ),
        ]);
        self.ui.game_boot = Some(GameBoot::default());
        match crate::gui::spawn_game_silent_with_server(self.hwnd, &self.target_dir, Some(&target))
        {
            Ok(game) => {
                self.game = Some(JoinGame {
                    child: game.child,
                    status,
                    data_dir: game.data_dir,
                    endpoint,
                    server_name,
                    shown: false,
                    phase: String::new(),
                    reason: None,
                });
            }
            Err(err) => {
                self.ui.game_boot = None;
                self.ui
                    .show_disconnect_card(endpoint, server_name, format!("{err:#}"));
            }
        }
    }

    /// Closes the join's game (Cancel, or this window closing).
    fn stop_game(&mut self) {
        if let Some(mut game) = self.game.take() {
            let _ = game.child.kill();
            let _ = game.child.wait();
            let _ = std::fs::remove_file(&game.status);
            if let Some(dir) = &game.data_dir {
                americasm::boot_guard::record_closed_on_purpose(dir);
            }
        }
        self.ui.game_boot = None;
    }

    /// Follows the join's game: its status, its window and its end.
    fn poll_game(&mut self) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if let Ok(text) = std::fs::read_to_string(&game.status) {
            let st = parse_status(&text);
            if !game.shown && self.ui.screen == OverlayScreen::Loading {
                apply_status(&mut self.ui, &st);
            }
            // In the world: the game shows where this window was, and this window goes away
            // until the game closes.
            if st.phase == "shown" && !game.shown {
                game.shown = true;
                // This window has the keyboard: hand it to the game before going away.
                unsafe {
                    if let Some(window) = st.window {
                        SetForegroundWindow(window as HWND);
                    }
                    ShowWindow(self.hwnd, SW_HIDE);
                }
            }
            game.reason = st.reason.clone().or(game.reason.take());
            game.phase = st.phase;
        }
        let exited = matches!(game.child.try_wait(), Ok(Some(_)) | Err(_));
        if !exited {
            return;
        }
        let game = self.game.take().expect("a game");
        let _ = std::fs::remove_file(&game.status);
        self.ui.game_boot = None;
        self.ui.invalidate_render_cache();
        match (game.phase.as_str(), game.reason) {
            ("left", Some(reason)) if reason.contains("cancelled") => {
                self.ui.return_to_browser(Some(reason));
            }
            ("left", Some(reason)) => {
                self.ui
                    .show_disconnect_card(game.endpoint, game.server_name, reason);
            }
            ("left", None) => self.ui.return_to_browser(None),
            _ if game.shown => self.ui.show_disconnect_card(
                game.endpoint,
                game.server_name,
                "The game closed.".to_owned(),
            ),
            _ => self.ui.show_disconnect_card(
                game.endpoint,
                game.server_name,
                "The game closed before it joined the server.".to_owned(),
            ),
        }
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
            SetFocus(self.hwnd);
        }
    }

    fn frame(&mut self) {
        self.ui.poll_directory_results();
        if let Some(cmd) = self.ui.poll_join_check() {
            self.handle(cmd);
        }
        self.poll_game();
        self.render();
    }

    /// Draws the menu when something changed and paints it at once.
    fn render(&mut self) {
        if self.game.as_ref().is_some_and(|g| g.shown) {
            return;
        }
        if self.ui.render_if_dirty(&mut self.canvas, &self.hud, false) {
            let px = &self.canvas.pixels;
            self.bgra.resize(px.len(), 0);
            for (dst, src) in self.bgra.chunks_exact_mut(4).zip(px.chunks_exact(4)) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 0xFF;
            }
            unsafe {
                // Paint now (WM_PAINT would find the menu busy, as this runs inside it).
                let hdc = GetDC(self.hwnd);
                if !hdc.is_null() {
                    self.paint(hdc);
                    ReleaseDC(self.hwnd, hdc);
                }
            }
        }
    }

    fn paint(&self, hdc: windows_sys::Win32::Graphics::Gdi::HDC) {
        let (w, h) = (
            self.canvas.phys_width as i32,
            self.canvas.phys_height as i32,
        );
        if self.bgra.len() < (w * h * 4) as usize {
            return;
        }
        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { std::mem::zeroed() }
        };
        unsafe {
            SetDIBitsToDevice(
                hdc,
                0,
                0,
                w as u32,
                h as u32,
                0,
                0,
                0,
                h as u32,
                self.bgra.as_ptr().cast(),
                &bmi,
                DIB_RGB_COLORS,
            );
        }
    }

    fn input(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) {
        let mut rc: RECT = unsafe { std::mem::zeroed() };
        unsafe {
            GetClientRect(self.hwnd, &mut rc);
        }
        let res = process_window_message_scaled(
            &mut self.ui,
            &mut self.tracker,
            msg,
            wparam,
            lparam,
            Some((rc.right - rc.left, rc.bottom - rc.top)),
            (self.canvas.width, self.canvas.height),
            Instant::now(),
            read_clipboard_text,
        );
        if let Some(cmd) = res.command {
            self.handle(cmd);
        }
        // Answer hover and clicks now, not at the next timer tick.
        if !more_input_waiting() {
            self.render();
        }
    }
}

unsafe extern "system" fn menu_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER if wparam == TIMER_FRAME => {
            with_menu(Menu::frame);
            0
        }
        WM_SIZE => {
            resize_canvas(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            with_menu(|m| m.paint(hdc));
            unsafe {
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN
        | WM_MOUSEWHEEL | WM_KEYDOWN | WM_KEYUP | WM_CHAR | WM_SYSKEYDOWN => {
            // A double click is two clicks to the menu, as in the game.
            let msg = if msg == WM_LBUTTONDBLCLK {
                WM_LBUTTONDOWN
            } else {
                msg
            };
            with_menu(|m| m.input(msg, wparam, lparam));
            if msg == WM_SYSKEYDOWN {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            0
        }
        WM_CLOSE => {
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                save_placement(hwnd);
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Where the window remembers its size, under `data-mp/config`.
const PLACEMENT_FILE: &str = "menu-window.txt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Placement {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    maximized: bool,
}

/// `x,y,w,h,maximized` with maximized as 0 or 1.
fn parse_placement(text: &str) -> Option<Placement> {
    let parts: Vec<&str> = text.trim().split(',').map(str::trim).collect();
    let [x, y, w, h, max] = parts.as_slice() else {
        return None;
    };
    let p = Placement {
        x: x.parse().ok()?,
        y: y.parse().ok()?,
        w: w.parse().ok()?,
        h: h.parse().ok()?,
        maximized: *max == "1",
    };
    (p.w >= 640 && p.h >= 360).then_some(p)
}

fn format_placement(p: &Placement) -> String {
    format!("{},{},{},{},{}", p.x, p.y, p.w, p.h, u8::from(p.maximized))
}

/// True when the title bar of the saved window lands on some screen.
fn placement_on_screen(p: &Placement) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    let bar = RECT {
        left: p.x,
        top: p.y,
        right: p.x + p.w,
        bottom: p.y + 32,
    };
    unsafe { !MonitorFromRect(&bar, MONITOR_DEFAULTTONULL).is_null() }
}

/// Remembers the normal size and whether the window was maximized.
fn save_placement(hwnd: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT};
    let Some(dir) = with_menu(|m| {
        m.target_dir
            .join(americasm_installer::DATA_MP_SUBDIR)
            .join("config")
    }) else {
        return;
    };
    let mut wp: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
    wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
    if unsafe { GetWindowPlacement(hwnd, &mut wp) } == 0 {
        return;
    }
    let r = wp.rcNormalPosition;
    let p = Placement {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
        maximized: wp.showCmd == SW_MAXIMIZE as u32,
    };
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(PLACEMENT_FILE), format_placement(&p));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_round_trips_and_rejects_junk() {
        let p = Placement {
            x: 214,
            y: 87,
            w: 1536,
            h: 900,
            maximized: false,
        };
        assert_eq!(parse_placement(&format_placement(&p)), Some(p));
        assert_eq!(
            parse_placement("-1900,10,1280,720,1\r\n").map(|p| p.maximized),
            Some(true)
        );
        assert_eq!(parse_placement("1,2,3"), None);
        assert_eq!(parse_placement("0,0,100,100,0"), None);
        assert_eq!(parse_placement("a,b,c,d,0"), None);
    }

    #[test]
    fn the_game_status_reads_back() {
        let st = parse_status(
            "phase=joining\njoin_stage=4\nsynced=3\ntotal=29\nfiles_done=40\nfiles_total=150\nbytes_done=9\nbytes_total=10\nfailures=0\nshaders_done=2\nshaders_total=8\nreason=Kicked by admin\n",
        );
        assert_eq!(st.phase, "joining");
        assert_eq!(stage_of(st.join_stage), LoadingStage::SyncingResources);
        assert_eq!((st.files_done, st.files_total), (40, 150));
        assert_eq!(st.shaders, Some((2, 8)));
        assert_eq!(st.reason.as_deref(), Some("Kicked by admin"));
        assert_eq!(parse_status("window=1234\n").window, Some(1234));
        assert_eq!(parse_status("window=0\n").window, None);
        assert_eq!(parse_status("garbage\n=\nphase=booting").phase, "booting");
        assert_eq!(stage_of(0), LoadingStage::Resolving);
    }

    #[test]
    fn the_popup_follows_the_game_from_its_start_to_the_resources() {
        let mut ui = StandaloneOverlayUi::new("https://masterlist.example/servers");
        ui.begin_loading("127.0.0.1:30120", "Bay");
        apply_status(
            &mut ui,
            &GameStatus {
                phase: "booting".to_owned(),
                shaders: Some((10, 80)),
                ..GameStatus::default()
            },
        );
        assert_eq!(
            ui.game_boot,
            Some(GameBoot {
                ready: false,
                shaders: Some((10, 80))
            })
        );
        apply_status(
            &mut ui,
            &GameStatus {
                phase: "joining".to_owned(),
                join_stage: 4,
                files_done: 5,
                files_total: 9,
                ..GameStatus::default()
            },
        );
        assert!(ui.game_boot.as_ref().is_some_and(|b| b.ready));
        assert_eq!(ui.loading_theme, None);
        assert_eq!(ui.loading_stage, LoadingStage::SyncingResources);
        assert_eq!(ui.loading_download.as_ref().map(|d| d.files_done), Some(5));
    }
}

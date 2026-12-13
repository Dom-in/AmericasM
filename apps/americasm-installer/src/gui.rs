//! Native Win32 screens: Setup (install, update, repair, uninstall), the Play launcher window,
//! Quick Play (saved servers and direct connect), COM `IFileOpenDialog` / `IShellLinkW` wrappers,
//! and parent console attachment for CLI mode.
//!
//! Flat design: solid fills and 1px borders only, no gradients or glows. Every screen scales with
//! the monitor's DPI, works with the keyboard (Tab, Enter, Esc, Space) and explains errors in
//! plain words with a way to retry.
//!
//! All Win32/COM `unsafe` calls are strictly confined to this module behind safe Rust wrappers.

#![allow(unsafe_code)]

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use americasm_installer::hub::{
    alerts::{
        AlertBannerViewModel, AvailabilityAlertKind, AvailabilityAlertTracker,
        JoinConfirmationViewModel, PendingJoinConfirmation, WindowsDesktopNotifier,
        availability_alerts_path_for_target, load_alert_config, save_alert_config,
    },
    catalog::confirms_selection,
    media,
    news::{self, NewsFeed, NewsSource, ReaderLineKind},
    preflight::{self, PreflightCheck, PreflightReport, PreflightTone},
    refresh::{self, Update},
    theme::{self, LayoutRect},
};
use americasm_installer::{
    AppDataLayout, ConnectTarget, FolderValidation, FriendlyError, HubServerEntry, HubTab,
    LauncherConfig, PLAY_SHORTCUT_FILENAME, START_MENU_SUBDIR, ShortcutSpec, SignedInstallState,
    WizardAction, WizardMode, WizardOutcome, WizardPage, WizardState, auto_detect_install_dirs,
    backup_player_id, build_game_launch_spec_with_appdata, build_shortcut_specs,
    cleanup_stale_old_files, default_saved_path_file, export_redacted_crash_bundle,
    filter_hub_servers, friendly_error, guard_installer_mp_write_path, inspect_install,
    inspect_signed_install_state, is_portable_mode_enabled, known_servers_path_for_target,
    launch_watch, load_hub_servers, load_saved_install_path, most_recent_hub_server,
    perform_signed_github_update_with_progress, player_id_key_path,
    prepare_isolated_launch_dirs_with_appdata, program, read_appdata_launcher_config,
    read_launcher_config, read_player_id, refresh_keeps_shortcut,
    resolve_active_appdata_for_target, resolve_effective_launch_settings,
    resolve_effective_launch_settings_with, resolve_release_pubkey, restore_player_id,
    sanitize_direct_connect_addr, save_install_path, set_hub_server_favorite, shortcut_belongs_to,
    summarize_hub_live, uninstall, write_appdata_launcher_config, write_launcher_config,
};
use anyhow::{Context, Result};
use windows::Win32::Foundation::HWND as WinHwnd;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
    FileOpenDialog, IFileOpenDialog, IShellItem, IShellLinkW, KF_FLAG_DEFAULT,
    SHCreateItemFromParsingName, SHGetKnownFolderPath, SIGDN_FILESYSPATH, ShellLink,
};
use windows::core::{HSTRING, Interface, PCWSTR};
use windows_sys::Win32::Foundation::{
    COLORREF, FreeLibrary, GlobalFree, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT,
    RECT, SIZE, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AddFontMemResourceEx, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, BeginPaint, BitBlt, CLEARTYPE_QUALITY, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateRoundRectRgn,
    CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    GdiAlphaBlend, GetMonitorInfoW, GetStockObject, GetTextExtentPoint32W, HALFTONE, HBRUSH,
    HFONT, IntersectClipRect, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, NULL_BRUSH, PAINTSTRUCT, PS_SOLID, Polygon, Rectangle,
    RemoveFontMemResourceEx, RestoreDC, RoundRect, SRCCOPY, SaveDC, ScreenToClient, SelectClipRgn,
    SelectObject, SetBkColor, SetBkMode, SetBrushOrgEx, SetStretchBltMode, SetTextColor,
    StretchDIBits, TRANSPARENT,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::Controls::{EM_SETCUEBANNER, EM_SETSEL, WM_MOUSELEAVE};
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, DrawIconEx, EN_CHANGE,
    EN_KILLFOCUS, EN_SETFOCUS, GWLP_USERDATA, GetClientRect, GetMessageW, GetParent,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HICON, HMENU, HTCAPTION, HTCLIENT,
    IDC_ARROW, IDC_HAND, IMAGE_ICON, KillTimer, LR_SHARED, LoadCursorW, LoadImageW, MINMAXINFO,
    MSG, MoveWindow, PostMessageW, PostQuitMessage, RegisterClassExW, SPI_GETCLIENTAREAANIMATION,
    SPI_GETWORKAREA, SW_HIDE,
    SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SendMessageW, SetCursor, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW,
    TranslateMessage, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCHITTEST, WM_PAINT,
    WM_SETCURSOR, WM_SETFONT, WM_SETICON, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CHILD,
    WS_CLIPCHILDREN, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_POPUP, WS_SYSMENU,
    WS_TABSTOP, WS_THICKFRAME,
};

// -----------------------------------------------------------------------------
// Color tokens (sourced from hub::theme — AmericasM Design #2 official brand palette)
// -----------------------------------------------------------------------------

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    theme::rgb(r, g, b)
}

const COL_BG_SIDEBAR: COLORREF = theme::COL_BG_SIDEBAR;
const COL_BG_TOPBAR: COLORREF = theme::COL_BG_TOPBAR;
const COL_BG_CANVAS: COLORREF = theme::COL_BG_CANVAS;
const COL_BG_SURFACE: COLORREF = theme::COL_BG_SURFACE;
const COL_BG_SURFACE_HOVER: COLORREF = theme::COL_BG_SURFACE_HOVER;
const COL_BG_INSET: COLORREF = theme::COL_BG_INSET;
const COL_BG_PILL_PLAY: COLORREF = theme::COL_BG_PILL_PLAY;
const COL_BG_PILL_ACCENT: COLORREF = theme::COL_BG_PILL_ACCENT;
const COL_BG_PILL_OK: COLORREF = theme::COL_BG_PILL_OK;
const COL_BG_PILL_WARN: COLORREF = theme::COL_BG_PILL_WARN;
const COL_BORDER: COLORREF = theme::COL_BORDER;
const COL_BORDER_SUBTLE: COLORREF = theme::COL_BORDER_SUBTLE;
const COL_BORDER_ACTIVE: COLORREF = theme::COL_BORDER_ACTIVE;
const COL_TEXT_PRIMARY: COLORREF = theme::COL_TEXT_PRIMARY;
const COL_TEXT_SECONDARY: COLORREF = theme::COL_TEXT_SECONDARY;
const COL_TEXT_MUTED: COLORREF = theme::COL_TEXT_MUTED;
const COL_TEXT_ON_ACCENT: COLORREF = theme::COL_TEXT_ON_ACCENT;
const COL_ACCENT_PLAY: COLORREF = theme::COL_ACCENT_PLAY;
const COL_ACCENT_PLAY_HOVER: COLORREF = theme::COL_ACCENT_PLAY_HOVER;
const COL_ACCENT_PLAY_PRESS: COLORREF = theme::COL_ACCENT_PLAY_PRESS;
const COL_ACCENT_LIME: COLORREF = theme::COL_ACCENT_LIME;
const COL_ACCENT_BLUE: COLORREF = theme::COL_ACCENT_BLUE;
const COL_ACCENT_DANGER: COLORREF = theme::COL_ACCENT_DANGER;
const COL_ACCENT_DANGER_HOVER: COLORREF = theme::COL_ACCENT_DANGER_HOVER;
const COL_STATUS_OK: COLORREF = theme::COL_STATUS_OK;
const COL_STATUS_WARN: COLORREF = theme::COL_STATUS_WARN;
const COL_STATUS_DANGER: COLORREF = theme::COL_STATUS_DANGER;

#[path = "cover.rs"]
mod cover;

const DWMWA_BORDER_COLOR_ATTR: u32 = 34;
const DWMWA_CAPTION_COLOR_ATTR: u32 = 35;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DT_LEFT: u32 = 0x0000_0000;
const DT_CENTER: u32 = 0x0000_0001;
const DT_RIGHT: u32 = 0x0000_0002;
const DT_VCENTER: u32 = 0x0000_0004;
const DT_WORDBREAK: u32 = 0x0000_0010;
const DT_SINGLELINE: u32 = 0x0000_0020;
const DT_CALCRECT: u32 = 0x0000_0400;
const DT_NOPREFIX: u32 = 0x0000_0800;
const DT_EDITCONTROL: u32 = 0x0000_2000;
const DT_PATH_ELLIPSIS: u32 = 0x0000_4000;
const DT_END_ELLIPSIS: u32 = 0x0000_8000;
const ES_AUTOHSCROLL: u32 = 0x0080;
const CF_UNICODETEXT_FORMAT: u32 = 13;
const CS_DBLCLKS_STYLE: u32 = 0x0008;

/// Windows' built-in icon font (Windows 10 and 11): crisp, anti-aliased glyphs at any DPI.
const ICON_FONT_FACE: &str = "Segoe MDL2 Assets";
const ICON_CHECK: &str = "\u{E73E}";
const ICON_STAR: &str = "\u{E734}";
const ICON_STAR_FILL: &str = "\u{E735}";
const ICON_COMPLETED: &str = "\u{E930}";
const ICON_ERROR: &str = "\u{E783}";
const ICON_SEARCH: &str = "\u{E721}";
const ICON_HOME: &str = "\u{E80F}";
const ICON_SERVERS: &str = "\u{E774}";
const ICON_DIRECT: &str = "\u{E71B}";
const ICON_SETTINGS: &str = "\u{E713}";

const WM_APP_WORKER_EVENT: u32 = WM_APP + 1;
const TIMER_SMOOTH_PROGRESS: usize = 1;
const EDIT_PATH_ID: i32 = 1001;

// -----------------------------------------------------------------------------
// Parent Console Attachment for Explicit CLI Invocations
// -----------------------------------------------------------------------------

/// Attaches to the parent console ONLY when standard output/error are NOT already redirected
/// (e.g. piped by scripts or `Command::output()`) so interactive terminal CLI invocations print
/// cleanly while double-clicking `AmericasM-Setup.exe` or `--launch` opens ZERO console window.
/// Returns `true` when output reaches a console or a pipe: started from a terminal or a script,
/// not from Explorer or Settings.
pub fn attach_parent_console_if_needed() -> bool {
    unsafe {
        let out_h = GetStdHandle(STD_OUTPUT_HANDLE);
        let err_h = GetStdHandle(STD_ERROR_HANDLE);
        let out_redirected = !out_h.is_null()
            && out_h != INVALID_HANDLE_VALUE
            && GetFileType(out_h) != FILE_TYPE_UNKNOWN;
        let err_redirected = !err_h.is_null()
            && err_h != INVALID_HANDLE_VALUE
            && GetFileType(err_h) != FILE_TYPE_UNKNOWN;
        if !out_redirected && !err_redirected {
            return AttachConsole(ATTACH_PARENT_PROCESS) != 0;
        }
        true
    }
}

// -----------------------------------------------------------------------------
// COM Wrappers: Modern IFileOpenDialog, Known Folders, IShellLinkW Shortcuts
// -----------------------------------------------------------------------------

struct ComGuard(bool);

impl ComGuard {
    fn init() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn pick_folder_modern(owner: HWND, initial_dir: Option<&Path>) -> Option<PathBuf> {
    pick_folder_titled(
        owner,
        initial_dir,
        "Select your AmericasM host runtime folder",
    )
}

/// The folder dialog with its own title.
fn pick_folder_titled(owner: HWND, initial_dir: Option<&Path>, title: &str) -> Option<PathBuf> {
    let _com = ComGuard::init();
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .ok()?;
        let title = HSTRING::from(title);
        let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));

        if let Some(dir) = initial_dir
            && dir.is_dir()
        {
            let dir_h = HSTRING::from(dir.as_os_str());
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&dir_h, None) {
                let _ = dialog.SetFolder(&item);
            }
        }

        if dialog.Show(Some(WinHwnd(owner))).is_err() {
            return None;
        }
        let result = dialog.GetResult().ok()?;
        let pwstr = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.as_ptr().cast()));
        text.map(PathBuf::from).filter(|p| p.is_dir())
    }
}

/// Asks where the game is installed, when nothing on this PC says so. The folder must hold the
/// game executable: a wrong pick is explained and the question asked again. `None` when the
/// player cancels. The boxes belong to `owner` (the window that started the game), which stays
/// disabled meanwhile, so nothing stacks up behind them.
fn ask_for_game_folder(owner: HWND) -> Option<PathBuf> {
    let mut text = "Setup could not find your game. Choose the folder that holds \
                    game_scarlett_master.exe."
        .to_owned();
    loop {
        show_info_box_owned(owner, "AmericasM needs your game folder", &text);
        let chosen = pick_folder_titled(
            owner,
            None,
            "Select your game folder (it holds game_scarlett_master.exe)",
        )?;
        if americasm_installer::game_dir::is_game_dir(&chosen) {
            return Some(chosen);
        }
        text = format!(
            "game_scarlett_master.exe is not in\n{}\n\nChoose the folder that holds it.",
            chosen.display()
        );
    }
}

/// Asks for one file with the Windows file dialog.
fn pick_file_modern(owner: HWND, title: &str) -> Option<PathBuf> {
    let _com = ComGuard::init();
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .ok()?;
        let title = HSTRING::from(title);
        let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
        if let Some(desk) = known_desktop_dir() {
            let dir_h = HSTRING::from(desk.as_os_str());
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&dir_h, None) {
                let _ = dialog.SetFolder(&item);
            }
        }
        if dialog.Show(Some(WinHwnd(owner))).is_err() {
            return None;
        }
        let result = dialog.GetResult().ok()?;
        let pwstr = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.as_ptr().cast()));
        text.map(PathBuf::from).filter(|p| p.is_file())
    }
}

fn known_desktop_dir() -> Option<PathBuf> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
        let text = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.as_ptr().cast()));
        text.map(PathBuf::from)
    }
}

fn known_start_menu_programs_dir() -> Option<PathBuf> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None).ok()?;
        let text = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.as_ptr().cast()));
        text.map(PathBuf::from)
    }
}

fn create_windows_shortcut(spec: &ShortcutSpec) -> Result<()> {
    let _com = ComGuard::init();
    if let Some(parent) = spec.link_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create shortcut folder '{}'", parent.display()))?;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .context("CoCreateInstance(ShellLink)")?;
        let target_h = HSTRING::from(spec.target_exe.as_os_str());
        let args_h = HSTRING::from(&spec.arguments);
        let work_h = HSTRING::from(spec.working_dir.as_os_str());
        let icon_h = HSTRING::from(spec.icon_path.as_os_str());
        let desc_h = HSTRING::from(&spec.description);

        link.SetPath(PCWSTR(target_h.as_ptr()))
            .context("IShellLinkW::SetPath")?;
        link.SetArguments(PCWSTR(args_h.as_ptr()))
            .context("IShellLinkW::SetArguments")?;
        link.SetWorkingDirectory(PCWSTR(work_h.as_ptr()))
            .context("IShellLinkW::SetWorkingDirectory")?;
        link.SetIconLocation(PCWSTR(icon_h.as_ptr()), spec.icon_index)
            .context("IShellLinkW::SetIconLocation")?;
        link.SetDescription(PCWSTR(desc_h.as_ptr()))
            .context("IShellLinkW::SetDescription")?;

        let persist: IPersistFile = link.cast().context("QueryInterface(IPersistFile)")?;
        let link_h = HSTRING::from(spec.link_path.as_os_str());
        persist
            .Save(PCWSTR(link_h.as_ptr()), true)
            .with_context(|| format!("save shortcut '{}'", spec.link_path.display()))?;
    }
    Ok(())
}

/// Points the Desktop and Start menu shortcuts of the install in `target_dir` at
/// `AmericasM.exe` (earlier versions started `AmericasM-Setup.exe`). Shortcuts that already
/// start this folder are rewritten and a missing Start menu entry is added back (see
/// `refresh_keeps_shortcut`). Returns how many were written.
pub fn refresh_own_shortcuts(target_dir: &Path) -> usize {
    let all = americasm_installer::InstallOptions {
        create_desktop_shortcut: true,
        create_start_menu_shortcut: true,
        ..americasm_installer::InstallOptions::default()
    };
    let programs = known_start_menu_programs_dir();
    build_shortcut_specs(
        target_dir,
        &all,
        known_desktop_dir().as_deref(),
        programs.as_deref(),
    )
    .iter()
    .filter(|s| refresh_keeps_shortcut(s, target_dir, programs.as_deref()))
    .filter(|s| create_windows_shortcut(s).is_ok())
    .count()
}

/// Removes the Desktop and Start menu shortcuts of the install in `target_dir`. Shortcuts that
/// start another AmericasM install are left alone.
pub fn remove_user_shortcuts(target_dir: &Path) {
    if let Some(desktop) = known_desktop_dir() {
        let link = desktop.join(PLAY_SHORTCUT_FILENAME);
        if shortcut_belongs_to(&link, target_dir) {
            let _ = std::fs::remove_file(link);
        }
    }
    if let Some(programs) = known_start_menu_programs_dir() {
        let dir = programs.join(START_MENU_SUBDIR);
        let link = dir.join(PLAY_SHORTCUT_FILENAME);
        if shortcut_belongs_to(&link, target_dir) {
            let _ = std::fs::remove_file(link);
            // Only removed when empty.
            let _ = std::fs::remove_dir(&dir);
        }
    }
}

// -----------------------------------------------------------------------------
// Silent Game Spawner (Zero Console Flash, LARP_MP=0, Isolated data-mp\)
// -----------------------------------------------------------------------------

/// The game of this folder already runs: the launcher switched to its window instead of
/// starting a second copy.
#[derive(Debug)]
pub struct GameAlreadyRunning;

impl std::fmt::Display for GameAlreadyRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The game is already running.")
    }
}

impl std::error::Error for GameAlreadyRunning {}

/// `true` when two program paths name the same file (case and slashes ignored).
fn same_program_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('/', "\\")
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// A visible top-level window of a running `exe` (the same file), if there is one.
fn running_program_window(exe: &Path) -> Option<HWND> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    };

    struct Search<'a> {
        exe: &'a Path,
        own_pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        let search = unsafe { &mut *(lparam as *mut Search) };
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
        if pid == 0 || pid == search.own_pid {
            return 1;
        }
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return 1;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &raw mut len)
        };
        unsafe { CloseHandle(process) };
        if ok != 0 {
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
            if same_program_path(&path, search.exe) {
                search.found = hwnd;
                return 0;
            }
        }
        1
    }

    let mut search = Search {
        exe,
        own_pid: std::process::id(),
        found: null_mut(),
    };
    unsafe { EnumWindows(Some(each), (&raw mut search) as LPARAM) };
    (!search.found.is_null()).then_some(search.found)
}

/// Shows `hwnd` (restored if minimised) in front of other windows.
fn bring_to_front(hwnd: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow};
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
}

/// A game the launcher started: its process, the multiplayer data folder where the mod reports
/// how far the start got, and the log that gets the game's output.
pub struct LaunchedGame {
    pub child: std::process::Child,
    pub data_dir: Option<PathBuf>,
    pub log_file: PathBuf,
    pub started: std::time::SystemTime,
}

/// Spawns `larp.exe` silently with optional `AMERICASM_SERVER` forwarded from a validated
/// `americasm://connect/` deep link (never touches SP `data\`), resolving effective settings
/// consistently across Play, Quick Play, and deep links.
pub fn spawn_game_silent_with_server(
    owner: HWND,
    target_dir: &Path,
    connect_target: Option<&ConnectTarget>,
) -> Result<LaunchedGame> {
    let settings = resolve_effective_launch_settings(target_dir, connect_target.is_some());
    spawn_game_silent_with_options(owner, target_dir, connect_target, settings.series_s_mode)
}

/// Spawns `larp.exe` silently with optional `AMERICASM_SERVER` and optional Series S Mode
/// (`--console series-s`, else `--console series-x`), strictly isolated in `data-mp\`.
pub fn spawn_game_silent_with_options(
    owner: HWND,
    target_dir: &Path,
    connect_target: Option<&ConnectTarget>,
    series_s_mode: bool,
) -> Result<LaunchedGame> {
    let appdata = resolve_active_appdata_for_target(target_dir, connect_target.is_some());
    spawn_game_silent_with_appdata(
        owner,
        target_dir,
        connect_target,
        series_s_mode,
        appdata.as_ref(),
    )
}

/// Release key given with `--pubkey` for this run, used by the check before every launch.
static LAUNCH_PUBKEY_OVERRIDE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Records the `--pubkey` of this run for the launch check.
pub fn set_launch_pubkey_override(pubkey: Option<&str>) {
    if let Some(pk) = pubkey.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = LAUNCH_PUBKEY_OVERRIDE.set(pk.to_owned());
    }
}

/// Before a launch: any interrupted update must cleanly recover first, then the files the game
/// will load must match the installed release signatures (`verify_installed_release`). Unresolved
/// update recovery or a signature mismatch refuses the launch without destroying recovery state,
/// unless the developer switch `AMERICASM_ALLOW_UNVERIFIED_LAUNCH=1` is set (which skips only
/// signature verification, never an unresolved update transaction).
fn check_installed_files_before_launch(target_dir: &Path) -> Result<()> {
    americasm_installer::ensure_update_recovered_for(target_dir, "launch")?;
    if americasm_installer::unverified_launch_allowed() {
        return Ok(());
    }
    let pubkey = resolve_release_pubkey(LAUNCH_PUBKEY_OVERRIDE.get().map(String::as_str))
        .context("invalid Ed25519 release public key")?;
    americasm_installer::verify_installed_release(target_dir, &pubkey).map_err(|e| {
        anyhow::anyhow!("{e}. Open Setup and choose Repair to download a fresh copy.")
    })?;
    Ok(())
}

/// Spawns `larp.exe` silently with an explicit optional [`AppDataLayout`] (used by Quick-Play Hub
/// and deep-link launches so `LARP_DATA_DIR`, `AMERICASM_DATA_DIR`, and `americasm-play.log`
/// strictly follow AppData mode when active).
pub fn spawn_game_silent_with_appdata(
    owner: HWND,
    target_dir: &Path,
    connect_target: Option<&ConnectTarget>,
    series_s_mode: bool,
    appdata_layout: Option<&AppDataLayout>,
) -> Result<LaunchedGame> {
    check_installed_files_before_launch(target_dir)?;
    // VODKA's zip has no D3D12 runtime: say so now, not after the game window closes.
    if let Some(host) = americasm_installer::host::detect_host(target_dir) {
        americasm_installer::host::check_host_runtimes(&host)?;
    }
    // A host that ships no `configure.cmd` (VODKA) leaves `game-dir.txt` to us: find the game
    // folder, or offer an explicit repair choice when an existing `game-dir.txt` is unusable
    // (preserving the original until the replacement verifies). Never discard Unusable/Cancelled.
    match americasm_installer::game_dir::resolve_game_dir_for_launch(
        target_dir,
        || ask_for_game_folder(owner),
        |host_name, file_path, recorded| {
            let current = recorded.unwrap_or("<empty or unreadable>");
            let prompt = format!(
                "{host_name} cannot start because '{}' points to an unusable game folder:\n\n{current}\n\nChoose the folder that holds game_scarlett_master.exe to repair it? Your original file will be kept as a backup first.",
                file_path.display()
            );
            if ask_yes_no(owner, "Repair game folder setting", &prompt) {
                ask_for_game_folder(owner)
            } else {
                None
            }
        },
    )
    .context("prepare game-dir.txt for launch")?
    {
        americasm_installer::game_dir::GameDirLaunchCheck::Ready
        | americasm_installer::game_dir::GameDirLaunchCheck::Healed(_)
        | americasm_installer::game_dir::GameDirLaunchCheck::Repaired { .. } => {}
        americasm_installer::game_dir::GameDirLaunchCheck::NeedsRepair {
            host_name,
            file_path,
            recorded_value,
        } => {
            let detail = recorded_value
                .as_deref()
                .map(|v| format!(" (currently '{v}')"))
                .unwrap_or_default();
            anyhow::bail!(
                "{host_name} cannot start because '{}' is unusable{detail}; the existing file was left intact",
                file_path.display()
            );
        }
        americasm_installer::game_dir::GameDirLaunchCheck::Cancelled {
            host_name,
            file_path,
        } => {
            anyhow::bail!(
                "{host_name} needs '{}' pointing to your game folder before launching",
                file_path.display()
            );
        }
    }
    let mut spec = build_game_launch_spec_with_appdata(
        target_dir,
        connect_target,
        series_s_mode,
        appdata_layout,
    )
    .context("prepare isolated MP launch spec")?;
    // A second copy of the game would fight the first over its files: switch to the running one.
    if let Some(window) = running_program_window(&spec.larp_exe) {
        bring_to_front(window);
        return Err(GameAlreadyRunning.into());
    }
    prepare_isolated_launch_dirs_with_appdata(target_dir, appdata_layout)
        .context("prepare isolated data-mp directories")?;
    // The host's own picture settings (upscaler, frame generation, ...) come along (#38).
    let host_settings = match (
        americasm_installer::host::detect_host(target_dir),
        spec.env.get("AMERICASM_DATA_DIR").map(PathBuf::from),
    ) {
        (Some(host), Some(mp_data)) => Some(americasm_installer::host_settings::apply(
            target_dir,
            &host,
            &mp_data,
            std::env::var_os("APPDATA").map(PathBuf::from).as_deref(),
            &mut spec.env,
        )),
        _ => None,
    };

    let mut log_out = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&spec.log_file)
        .with_context(|| format!("open launch log '{}'", spec.log_file.display()))?;
    if let Some(line) = host_settings {
        use std::io::Write as _;
        let _ = writeln!(log_out, "[americasm-launcher] {line}");
    }
    let log_err = log_out.try_clone().context("clone launch log handle")?;

    let mut cmd = Command::new(&spec.larp_exe);
    cmd.current_dir(&spec.working_dir);
    cmd.args(&spec.args);
    // Strip inherited LARP_* and host-prefix variables (SP settings never leak into MP) and a
    // stray host-UI flag (it would switch AmericasM off).
    for (k, _) in std::env::vars() {
        if americasm_installer::wizard::is_inherited_env_to_strip(&k, &spec.env_prefix) {
            cmd.env_remove(&k);
        }
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::from(log_out));
    cmd.stderr(Stdio::from(log_err));
    cmd.creation_flags(CREATE_NO_WINDOW);

    let started = std::time::SystemTime::now();
    let child = cmd
        .spawn()
        .with_context(|| format!("launch '{}'", spec.larp_exe.display()))?;
    Ok(LaunchedGame {
        child,
        data_dir: spec.env.get("AMERICASM_DATA_DIR").map(PathBuf::from),
        log_file: spec.log_file,
        started,
    })
}

// -----------------------------------------------------------------------------
// Shared Win32 / GDI Helpers
// -----------------------------------------------------------------------------

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn to_wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn scale(px: i32, dpi: u32) -> i32 {
    (px * dpi as i32 + 48) / 96
}

fn mk_rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

fn inflate(r: &RECT, d: i32) -> RECT {
    RECT {
        left: r.left - d,
        top: r.top - d,
        right: r.right + d,
        bottom: r.bottom + d,
    }
}

fn pt_in_rect(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn lparam_point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam & 0xFFFF) as i16 as i32,
        ((lparam >> 16) & 0xFFFF) as i16 as i32,
    )
}

unsafe fn apply_dark_titlebar(hwnd: HWND) {
    let dark: u32 = 1;
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const dark).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    let caption = COL_BG_TOPBAR;
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR_ATTR,
            (&raw const caption).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    let border = COL_BORDER;
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR_ATTR,
            (&raw const border).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
}

unsafe fn load_app_icon(hinstance: *mut core::ffi::c_void, size: i32) -> HICON {
    // Win32 MAKEINTRESOURCEW(1) — resource ID 1 embedded by americasm-setup.rc.
    let icon_id = std::ptr::without_provenance::<u16>(1);
    unsafe { LoadImageW(hinstance, icon_id, IMAGE_ICON, size, size, LR_SHARED) as HICON }
}

/// Outer window size for a client area of `w`×`h` logical pixels at `dpi`.
fn outer_window_size(w: i32, h: i32, style: u32, dpi: u32) -> (i32, i32) {
    let mut r = mk_rect(0, 0, scale(w, dpi), scale(h, dpi));
    unsafe {
        AdjustWindowRectExForDpi(&raw mut r, style, 0, 0, dpi);
    }
    (r.right - r.left, r.bottom - r.top)
}

/// Enables Per-Monitor DPI Awareness v2 for crisp native scaling on every display (100%-200%+).
fn enable_per_monitor_dpi_v2() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Returns the usable monitor work area (`rcWork`, excluding taskbar) for `hwnd` (or primary).
fn monitor_work_area_for(hwnd: HWND) -> LayoutRect {
    unsafe {
        if !hwnd.is_null() {
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if !mon.is_null() {
                let mut info: MONITORINFO = std::mem::zeroed();
                info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(mon, &raw mut info) != 0 {
                    let w = info.rcWork;
                    return LayoutRect {
                        left: w.left,
                        top: w.top,
                        right: w.right,
                        bottom: w.bottom,
                    };
                }
            }
        }
        let mut work = mk_rect(0, 0, 1920, 1080);
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0);
        LayoutRect {
            left: work.left,
            top: work.top,
            right: work.right,
            bottom: work.bottom,
        }
    }
}

/// Queries Windows' client-area animation preference (`SPI_GETCLIENTAREAANIMATION`).
fn system_animations_enabled() -> bool {
    let mut enabled: i32 = 1;
    unsafe {
        let ok = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&raw mut enabled).cast(),
            0,
        );
        ok == 0 || enabled != 0
    }
}

/// Safely opens a strictly validated public `https://` website or Discord invite in the default browser.
fn open_validated_external_url(url: &str, is_discord: bool) -> bool {
    let clean = if is_discord {
        media::validate_discord_invite_url(url)
    } else {
        media::validate_website_url(url)
    };
    let Some(clean) = clean else {
        return false;
    };
    if clean.contains('"') || clean.contains('\'') {
        return false;
    }
    Command::new("rundll32.exe")
        .arg("url.dll,FileProtocolHandler")
        .arg(&clean)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// Decoded 32-bit BGRA raster image for server icons and banners (max 2048x2048).
struct DecodedImage {
    width: i32,
    height: i32,
    bgra: Vec<u8>,
}

/// Decodes a validated PNG or JPEG buffer into top-down 32-bit BGRA using Windows' built-in
/// `gdiplus.dll` + `ole32.dll` (zero external crates; returns `None` cleanly on any failure).
fn decode_image_bgra(bytes: &[u8]) -> Option<DecodedImage> {
    media::detect_image_kind(bytes)?;

    #[repr(C)]
    struct GdiplusStartupInput {
        gdiplus_version: u32,
        debug_event_callback: usize,
        suppress_background_thread: i32,
        suppress_external_codecs: i32,
    }
    #[repr(C)]
    struct GpRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }
    #[repr(C)]
    struct BitmapData {
        width: u32,
        height: u32,
        stride: i32,
        pixel_format: i32,
        scan0: *mut u8,
        reserved: usize,
    }
    #[repr(C)]
    struct IUnknownVtbl {
        _qi: usize,
        _add_ref: usize,
        release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    }

    type FnStartup = unsafe extern "system" fn(
        *mut usize,
        *const GdiplusStartupInput,
        *mut core::ffi::c_void,
    ) -> i32;
    type FnShutdown = unsafe extern "system" fn(usize);
    type FnCreateFromStream =
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> i32;
    type FnGetDim = unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> i32;
    type FnLockBits = unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GpRect,
        u32,
        i32,
        *mut BitmapData,
    ) -> i32;
    type FnUnlockBits =
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut BitmapData) -> i32;
    type FnDispose = unsafe extern "system" fn(*mut core::ffi::c_void) -> i32;
    type FnCreateStreamOnHGlobal =
        unsafe extern "system" fn(HANDLE, i32, *mut *mut core::ffi::c_void) -> i32;

    const MAX_DIM: u32 = 2048;
    const IMAGE_LOCK_MODE_READ: u32 = 1;
    const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;

    unsafe {
        let gdiplus = LoadLibraryW(to_wide("gdiplus.dll").as_ptr());
        if gdiplus.is_null() {
            return None;
        }
        let ole32 = LoadLibraryW(to_wide("ole32.dll").as_ptr());
        if ole32.is_null() {
            FreeLibrary(gdiplus);
            return None;
        }

        let startup: Option<FnStartup> = GetProcAddress(gdiplus, c"GdiplusStartup".as_ptr().cast())
            .map(|p| std::mem::transmute(p));
        let shutdown: Option<FnShutdown> =
            GetProcAddress(gdiplus, c"GdiplusShutdown".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let create_from_stream: Option<FnCreateFromStream> =
            GetProcAddress(gdiplus, c"GdipCreateBitmapFromStream".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let get_w: Option<FnGetDim> =
            GetProcAddress(gdiplus, c"GdipGetImageWidth".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let get_h: Option<FnGetDim> =
            GetProcAddress(gdiplus, c"GdipGetImageHeight".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let lock_bits: Option<FnLockBits> =
            GetProcAddress(gdiplus, c"GdipBitmapLockBits".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let unlock_bits: Option<FnUnlockBits> =
            GetProcAddress(gdiplus, c"GdipBitmapUnlockBits".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let dispose: Option<FnDispose> =
            GetProcAddress(gdiplus, c"GdipDisposeImage".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let create_stream: Option<FnCreateStreamOnHGlobal> =
            GetProcAddress(ole32, c"CreateStreamOnHGlobal".as_ptr().cast())
                .map(|p| std::mem::transmute(p));

        let (
            Some(startup),
            Some(shutdown),
            Some(create_from_stream),
            Some(get_w),
            Some(get_h),
            Some(lock_bits),
            Some(unlock_bits),
            Some(dispose),
            Some(create_stream),
        ) = (
            startup,
            shutdown,
            create_from_stream,
            get_w,
            get_h,
            lock_bits,
            unlock_bits,
            dispose,
            create_stream,
        )
        else {
            FreeLibrary(ole32);
            FreeLibrary(gdiplus);
            return None;
        };

        let mut token: usize = 0;
        let input = GdiplusStartupInput {
            gdiplus_version: 1,
            debug_event_callback: 0,
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        if startup(&raw mut token, &raw const input, null_mut()) != 0 {
            FreeLibrary(ole32);
            FreeLibrary(gdiplus);
            return None;
        }

        let mut decoded = None;
        let hglobal = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if !hglobal.is_null() {
            let locked = GlobalLock(hglobal);
            if !locked.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), locked.cast::<u8>(), bytes.len());
                GlobalUnlock(hglobal);
                let mut stream: *mut core::ffi::c_void = null_mut();
                if create_stream(hglobal, 1, &raw mut stream) == 0 && !stream.is_null() {
                    let mut bitmap: *mut core::ffi::c_void = null_mut();
                    if create_from_stream(stream, &raw mut bitmap) == 0 && !bitmap.is_null() {
                        let (mut w, mut h) = (0u32, 0u32);
                        if get_w(bitmap, &raw mut w) == 0
                            && get_h(bitmap, &raw mut h) == 0
                            && (1..=MAX_DIM).contains(&w)
                            && (1..=MAX_DIM).contains(&h)
                        {
                            let rect = GpRect {
                                x: 0,
                                y: 0,
                                width: w as i32,
                                height: h as i32,
                            };
                            let mut bd: BitmapData = std::mem::zeroed();
                            if lock_bits(
                                bitmap,
                                &raw const rect,
                                IMAGE_LOCK_MODE_READ,
                                PIXEL_FORMAT_32BPP_ARGB,
                                &raw mut bd,
                            ) == 0
                            {
                                let row_bytes = (w as usize) * 4;
                                let mut bgra = vec![0u8; row_bytes * (h as usize)];
                                if !bd.scan0.is_null() && bd.stride != 0 {
                                    for y in 0..(h as usize) {
                                        let src = if bd.stride > 0 {
                                            bd.scan0.add(y * (bd.stride as usize))
                                        } else {
                                            bd.scan0.sub(y * ((-bd.stride) as usize))
                                        };
                                        std::ptr::copy_nonoverlapping(
                                            src,
                                            bgra.as_mut_ptr().add(y * row_bytes),
                                            row_bytes,
                                        );
                                    }
                                    decoded = Some(DecodedImage {
                                        width: w as i32,
                                        height: h as i32,
                                        bgra,
                                    });
                                }
                                let _ = unlock_bits(bitmap, &raw mut bd);
                            }
                        }
                        let _ = dispose(bitmap);
                    }
                    // Release COM IStream (owns hglobal because fDeleteOnRelease == 1).
                    let vtbl = *(stream.cast::<*const IUnknownVtbl>());
                    ((*vtbl).release)(stream);
                } else {
                    GlobalFree(hglobal);
                }
            } else {
                GlobalFree(hglobal);
            }
        }

        shutdown(token);
        FreeLibrary(ole32);
        FreeLibrary(gdiplus);
        decoded
    }
}

/// High-resolution 2000x624 Hero artwork (`docs/media/banner.jpg`, right unobstructed coastal scene).
const HERO_BANNER_JPEG: &[u8] = include_bytes!("../../../docs/media/banner.jpg");

/// Decodes the embedded 2000x624 Hero banner JPEG once per process via GDI+.
fn hero_cover_image() -> Option<&'static DecodedImage> {
    static HERO: OnceLock<Option<DecodedImage>> = OnceLock::new();
    HERO.get_or_init(|| decode_image_bgra(HERO_BANNER_JPEG)).as_ref()
}

/// Scales a sub-rectangle `(sx, sy, sw, sh)` of `src` to `(dst_w, dst_h)` using GDI+
/// `InterpolationModeHighQualityBicubic` (7) and `PixelOffsetModeHighQuality` (4).
fn scale_image_bicubic_bgra(
    src: &DecodedImage,
    sx: i32,
    sy: i32,
    sw: i32,
    sh: i32,
    dst_w: i32,
    dst_h: i32,
) -> Option<DecodedImage> {
    if dst_w <= 0 || dst_h <= 0 || sw <= 0 || sh <= 0 || src.width <= 0 || src.height <= 0 {
        return None;
    }
    #[repr(C)]
    struct GdiplusStartupInput {
        gdiplus_version: u32,
        debug_event_callback: usize,
        suppress_background_thread: i32,
        suppress_external_codecs: i32,
    }
    #[repr(C)]
    struct GpRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }
    #[repr(C)]
    struct BitmapData {
        width: u32,
        height: u32,
        stride: i32,
        pixel_format: i32,
        scan0: *mut u8,
        reserved: usize,
    }

    type FnStartup = unsafe extern "system" fn(
        *mut usize,
        *const GdiplusStartupInput,
        *mut core::ffi::c_void,
    ) -> i32;
    type FnShutdown = unsafe extern "system" fn(usize);
    type FnCreateFromScan0 = unsafe extern "system" fn(
        i32,
        i32,
        i32,
        i32,
        *const u8,
        *mut *mut core::ffi::c_void,
    ) -> i32;
    type FnGetGraphics =
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> i32;
    type FnSetMode = unsafe extern "system" fn(*mut core::ffi::c_void, i32) -> i32;
    type FnDrawRectRectI = unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        *const core::ffi::c_void,
        *const core::ffi::c_void,
        *const core::ffi::c_void,
    ) -> i32;
    type FnDeleteGraphics = unsafe extern "system" fn(*mut core::ffi::c_void) -> i32;
    type FnLockBits = unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GpRect,
        u32,
        i32,
        *mut BitmapData,
    ) -> i32;
    type FnUnlockBits =
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut BitmapData) -> i32;
    type FnDispose = unsafe extern "system" fn(*mut core::ffi::c_void) -> i32;

    const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
    const INTERPOLATION_HIGH_QUALITY_BICUBIC: i32 = 7;
    const PIXEL_OFFSET_HIGH_QUALITY: i32 = 4;
    const UNIT_PIXEL: i32 = 2;
    const IMAGE_LOCK_MODE_READ: u32 = 1;

    unsafe {
        let gdiplus = LoadLibraryW(to_wide("gdiplus.dll").as_ptr());
        if gdiplus.is_null() {
            return None;
        }
        let startup: Option<FnStartup> = GetProcAddress(gdiplus, c"GdiplusStartup".as_ptr().cast())
            .map(|p| std::mem::transmute(p));
        let shutdown: Option<FnShutdown> =
            GetProcAddress(gdiplus, c"GdiplusShutdown".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let create_scan0: Option<FnCreateFromScan0> =
            GetProcAddress(gdiplus, c"GdipCreateBitmapFromScan0".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let get_gfx: Option<FnGetGraphics> =
            GetProcAddress(gdiplus, c"GdipGetImageGraphicsContext".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let set_interp: Option<FnSetMode> =
            GetProcAddress(gdiplus, c"GdipSetInterpolationMode".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let set_offset: Option<FnSetMode> =
            GetProcAddress(gdiplus, c"GdipSetPixelOffsetMode".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let draw_rr: Option<FnDrawRectRectI> =
            GetProcAddress(gdiplus, c"GdipDrawImageRectRectI".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let del_gfx: Option<FnDeleteGraphics> =
            GetProcAddress(gdiplus, c"GdipDeleteGraphics".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let lock_bits: Option<FnLockBits> =
            GetProcAddress(gdiplus, c"GdipBitmapLockBits".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let unlock_bits: Option<FnUnlockBits> =
            GetProcAddress(gdiplus, c"GdipBitmapUnlockBits".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let dispose: Option<FnDispose> =
            GetProcAddress(gdiplus, c"GdipDisposeImage".as_ptr().cast())
                .map(|p| std::mem::transmute(p));

        let (
            Some(startup),
            Some(shutdown),
            Some(create_scan0),
            Some(get_gfx),
            Some(set_interp),
            Some(set_offset),
            Some(draw_rr),
            Some(del_gfx),
            Some(lock_bits),
            Some(unlock_bits),
            Some(dispose),
        ) = (
            startup,
            shutdown,
            create_scan0,
            get_gfx,
            set_interp,
            set_offset,
            draw_rr,
            del_gfx,
            lock_bits,
            unlock_bits,
            dispose,
        )
        else {
            FreeLibrary(gdiplus);
            return None;
        };

        let mut token: usize = 0;
        let input = GdiplusStartupInput {
            gdiplus_version: 1,
            debug_event_callback: 0,
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        if startup(&raw mut token, &raw const input, null_mut()) != 0 {
            FreeLibrary(gdiplus);
            return None;
        }

        let mut result = None;
        let mut src_bmp: *mut core::ffi::c_void = null_mut();
        let mut dst_bmp: *mut core::ffi::c_void = null_mut();
        if create_scan0(
            src.width,
            src.height,
            src.width * 4,
            PIXEL_FORMAT_32BPP_ARGB,
            src.bgra.as_ptr(),
            &raw mut src_bmp,
        ) == 0
            && !src_bmp.is_null()
            && create_scan0(
                dst_w,
                dst_h,
                0,
                PIXEL_FORMAT_32BPP_ARGB,
                null(),
                &raw mut dst_bmp,
            ) == 0
            && !dst_bmp.is_null()
        {
            let mut gfx: *mut core::ffi::c_void = null_mut();
            if get_gfx(dst_bmp, &raw mut gfx) == 0 && !gfx.is_null() {
                let _ = set_interp(gfx, INTERPOLATION_HIGH_QUALITY_BICUBIC);
                let _ = set_offset(gfx, PIXEL_OFFSET_HIGH_QUALITY);
                if draw_rr(
                    gfx,
                    src_bmp,
                    0,
                    0,
                    dst_w,
                    dst_h,
                    sx,
                    sy,
                    sw,
                    sh,
                    UNIT_PIXEL,
                    null(),
                    null(),
                    null(),
                ) == 0
                {
                    let rect = GpRect {
                        x: 0,
                        y: 0,
                        width: dst_w,
                        height: dst_h,
                    };
                    let mut bd: BitmapData = std::mem::zeroed();
                    if lock_bits(
                        dst_bmp,
                        &raw const rect,
                        IMAGE_LOCK_MODE_READ,
                        PIXEL_FORMAT_32BPP_ARGB,
                        &raw mut bd,
                    ) == 0
                    {
                        let row_bytes = (dst_w as usize) * 4;
                        let mut bgra = vec![0u8; row_bytes * (dst_h as usize)];
                        if !bd.scan0.is_null() && bd.stride != 0 {
                            for y in 0..(dst_h as usize) {
                                let row_ptr = if bd.stride > 0 {
                                    bd.scan0.add(y * (bd.stride as usize))
                                } else {
                                    bd.scan0.sub(y * ((-bd.stride) as usize))
                                };
                                std::ptr::copy_nonoverlapping(
                                    row_ptr,
                                    bgra.as_mut_ptr().add(y * row_bytes),
                                    row_bytes,
                                );
                            }
                            result = Some(DecodedImage {
                                width: dst_w,
                                height: dst_h,
                                bgra,
                            });
                        }
                        let _ = unlock_bits(dst_bmp, &raw mut bd);
                    }
                }
                let _ = del_gfx(gfx);
            }
        }
        if !dst_bmp.is_null() {
            let _ = dispose(dst_bmp);
        }
        if !src_bmp.is_null() {
            let _ = dispose(src_bmp);
        }
        shutdown(token);
        FreeLibrary(gdiplus);
        result
    }
}

/// Computes an exact `object-fit: cover` crop inside source `region`.
fn compute_cover_crop_in_region(
    region: LayoutRect,
    dst: (i32, i32),
    focus: (f32, f32),
) -> (i32, i32, i32, i32) {
    let (rx, ry, rw, rh) = (region.left, region.top, region.width(), region.height());
    let (dst_w, dst_h) = dst;
    let (x_focus, y_focus) = focus;
    let (dw, dh) = (i64::from(dst_w.max(1)), i64::from(dst_h.max(1)));
    let (iw, ih) = (i64::from(rw.max(1)), i64::from(rh.max(1)));
    if dw * ih > dh * iw {
        let sw = rw.max(1);
        let sh = ((iw * dh) / dw).clamp(1, ih) as i32;
        let max_y = (rh - sh).max(0);
        let sy = ry + ((max_y as f32) * y_focus.clamp(0.0, 1.0)).round() as i32;
        (rx, sy.clamp(ry, ry + max_y), sw, sh)
    } else {
        let sh = rh.max(1);
        let sw = ((ih * dw) / dh).clamp(1, iw) as i32;
        let max_x = (rw - sw).max(0);
        let sx = rx + ((max_x as f32) * x_focus.clamp(0.0, 1.0)).round() as i32;
        (sx.clamp(rx, rx + max_x), ry, sw, sh)
    }
}

/// Cached pre-scaled `HighQualityBicubic` GDI bitmap for the Hero artwork so 60 FPS hover
/// animations never re-scale the 2000px banner unless `(dst_w, dst_h)` actually changes.
struct CachedHeroBitmap {
    dst_w: i32,
    dst_h: i32,
    hbitmap: *mut core::ffi::c_void,
}

impl Drop for CachedHeroBitmap {
    fn drop(&mut self) {
        if !self.hbitmap.is_null() {
            unsafe {
                DeleteObject(self.hbitmap);
            }
            self.hbitmap = null_mut();
        }
    }
}

/// Builds a 32-bit DIB section `HBITMAP` from a top-down BGRA `DecodedImage`.
unsafe fn create_hbitmap_from_bgra(
    hdc: *mut core::ffi::c_void,
    img: &DecodedImage,
) -> *mut core::ffi::c_void {
    if img.width <= 0 || img.height <= 0 {
        return null_mut();
    }
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: img.width,
        biHeight: -img.height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..Default::default()
    };
    let mut bits = null_mut();
    let dib = unsafe {
        CreateDIBSection(hdc, &raw const bmi, DIB_RGB_COLORS, &raw mut bits, null_mut(), 0)
    };
    if !dib.is_null() && !bits.is_null() {
        let expected = (img.width as usize) * (img.height as usize) * 4;
        if img.bgra.len() >= expected {
            unsafe {
                std::ptr::copy_nonoverlapping(img.bgra.as_ptr(), bits.cast::<u8>(), expected);
            }
        }
    }
    dib
}

/// Draws a `DecodedImage` into `rect` using GDI+ `HighQualityBicubic` scaling with true
/// aspect-preserving `object-fit: cover` cropping (falling back to `HALFTONE` `StretchDIBits`).
unsafe fn draw_decoded_image_cover(
    hdc: *mut core::ffi::c_void,
    rect: RECT,
    img: &DecodedImage,
    x_focus: f32,
    y_focus: f32,
) -> bool {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 || img.width <= 0 || img.height <= 0 {
        return false;
    }
    let (sx, sy, sw, sh) = compute_cover_crop_in_region(
        LayoutRect::new(0, 0, img.width, img.height),
        (w, h),
        (x_focus, y_focus),
    );
    if let Some(scaled) = scale_image_bicubic_bgra(img, sx, sy, sw, sh, w, h) {
        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: scaled.width,
            biHeight: -scaled.height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        };
        return unsafe {
            StretchDIBits(
                hdc,
                rect.left,
                rect.top,
                w,
                h,
                0,
                0,
                scaled.width,
                scaled.height,
                scaled.bgra.as_ptr().cast(),
                &raw const bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            ) != 0
        };
    }

    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: img.width,
        biHeight: -img.height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..Default::default()
    };
    unsafe {
        let saved = SaveDC(hdc);
        if saved == 0 {
            return false;
        }
        let ok = SetStretchBltMode(hdc, HALFTONE) != 0
            && SetBrushOrgEx(hdc, 0, 0, null_mut()) != 0
            && StretchDIBits(
                hdc,
                rect.left,
                rect.top,
                w,
                h,
                sx,
                sy,
                sw,
                sh,
                img.bgra.as_ptr().cast(),
                &raw const bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            ) != 0;
        RestoreDC(hdc, saved);
        ok
    }
}

/// Draws a `DecodedImage` centered with `object-fit: cover`.
unsafe fn draw_decoded_image(hdc: *mut core::ffi::c_void, rect: RECT, img: &DecodedImage) -> bool {
    unsafe { draw_decoded_image_cover(hdc, rect, img, 0.5, 0.5) }
}

/// Paints a smooth premultiplied alpha gradient scrim over Hero/Banner artwork using `GdiAlphaBlend`.
unsafe fn paint_alpha_scrim(
    hdc: *mut core::ffi::c_void,
    rect: RECT,
    base_color: COLORREF,
    horizontal: bool,
) {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 {
        return;
    }
    let (src_w, src_h) = if horizontal { (256, 1) } else { (1, 64) };
    let r = (base_color & 0xFF) as f32;
    let g = ((base_color >> 8) & 0xFF) as f32;
    let b = ((base_color >> 16) & 0xFF) as f32;
    unsafe {
        let mem = CreateCompatibleDC(hdc);
        if mem.is_null() {
            return;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: src_w,
            biHeight: -src_h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        };
        let mut bits = null_mut();
        let dib = CreateDIBSection(mem, &raw const bmi, DIB_RGB_COLORS, &raw mut bits, null_mut(), 0);
        if !dib.is_null() && !bits.is_null() {
            let count = (src_w * src_h) as usize;
            let px = std::slice::from_raw_parts_mut(bits.cast::<u8>(), count * 4);
            for i in 0..count {
                let t = i as f32 / (count.saturating_sub(1).max(1) as f32);
                let alpha = if horizontal {
                    // Solid-to-transparent left scrim: 100% solid behind left Hero text/buttons
                    // (0%..34%), melting smoothly across the coastal seam to 0% transparent by 60%
                    // so the 2000px orange car, white car, palms, and skyline shine razor-sharp.
                    let a255 = if t < 0.34 {
                        255.0
                    } else if t < 0.48 {
                        let u = (t - 0.34) / 0.14;
                        255.0 - u * 155.0
                    } else if t < 0.62 {
                        let u = (t - 0.48) / 0.14;
                        100.0 - u * 100.0
                    } else {
                        0.0
                    };
                    a255 / 255.0
                } else {
                    // Subtle bottom vignette grounding Hero / Server Banner edges cleanly.
                    if t < 0.60 {
                        0.0
                    } else {
                        let u = (t - 0.60) / 0.40;
                        u * u * 0.38
                    }
                };
                let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                let pm = f32::from(a) / 255.0;
                px[i * 4] = (b * pm).round() as u8;
                px[i * 4 + 1] = (g * pm).round() as u8;
                px[i * 4 + 2] = (r * pm).round() as u8;
                px[i * 4 + 3] = a;
            }
            let old = SelectObject(mem, dib);
            let bf = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = GdiAlphaBlend(hdc, rect.left, rect.top, w, h, mem, 0, 0, src_w, src_h, bf);
            SelectObject(mem, old);
            DeleteObject(dib);
        }
        DeleteDC(mem);
    }
}

/// Top-left corner that centers a `w`×`h` window in the primary work area.
fn centered_origin(w: i32, h: i32) -> (i32, i32) {
    let mut work = mk_rect(0, 0, 1920, 1080);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0);
    }
    (
        work.left + ((work.right - work.left) - w).max(0) / 2,
        work.top + ((work.bottom - work.top) - h).max(0) / 2,
    )
}

/// Moves a window to the rectangle Windows suggests in `WM_DPICHANGED`.
unsafe fn apply_suggested_rect(hwnd: HWND, lparam: LPARAM) {
    if lparam == 0 {
        return;
    }
    let r = unsafe { &*(lparam as *const RECT) };
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Resizes a freshly created window when it landed on a monitor whose DPI differs from the
/// system DPI used to size it.
unsafe fn fit_window_to_dpi(hwnd: HWND, client_w: i32, client_h: i32, style: u32, dpi: u32) {
    let (w, h) = outer_window_size(client_w, client_h, style, dpi);
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE,
        );
    }
}

/// Runs the message loop for one top-level window. Tab, Enter and Escape typed into a child
/// edit box go to the window itself, so the keyboard works the same everywhere; Ctrl+A selects
/// all text in an edit box. `arrow_child` also forwards Up/Down from that edit box.
unsafe fn run_window_loop(main: HWND, arrow_child: HWND) {
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    unsafe {
        while GetMessageW(&raw mut msg, null_mut(), 0, 0) > 0 {
            if !msg.hwnd.is_null() && msg.hwnd != main && GetParent(msg.hwnd) == main {
                if msg.message == WM_KEYDOWN
                    && msg.wParam == usize::from(b'A')
                    && GetKeyState(i32::from(VK_CONTROL)) < 0
                {
                    SendMessageW(msg.hwnd, EM_SETSEL, 0, -1);
                    continue;
                }
                if msg.message == WM_CHAR && msg.wParam == 1 {
                    // Ctrl+A character: already handled above; swallow it so the edit doesn't beep.
                    continue;
                }
                let forward = match msg.message {
                    WM_KEYDOWN => {
                        let vk = msg.wParam as u16;
                        matches!(vk, VK_TAB | VK_RETURN | VK_ESCAPE)
                            || (msg.hwnd == arrow_child && matches!(vk, VK_UP | VK_DOWN))
                    }
                    WM_CHAR => matches!(msg.wParam, 9 | 13 | 27),
                    _ => false,
                };
                if forward {
                    msg.hwnd = main;
                }
            }
            TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}

/// Puts `text` on the clipboard. Returns `false` when the clipboard is busy.
fn copy_text_to_clipboard(owner: HWND, text: &str) -> bool {
    let wide = to_wide(text);
    unsafe {
        if OpenClipboard(owner) == 0 {
            return false;
        }
        EmptyClipboard();
        let mut ok = false;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * std::mem::size_of::<u16>());
        if !hmem.is_null() {
            let dst = GlobalLock(hmem).cast::<u16>();
            if !dst.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                GlobalUnlock(hmem);
                ok = !SetClipboardData(CF_UNICODETEXT_FORMAT, hmem).is_null();
            }
            if !ok {
                GlobalFree(hmem);
            }
        }
        CloseClipboard();
        ok
    }
}

fn to_rect(r: LayoutRect) -> RECT {
    RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// Embedded Inter TTF weights (SIL OFL 1.1) registered in-memory via `AddFontMemResourceEx`.
const INTER_REGULAR_TTF: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_MEDIUM_TTF: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
const INTER_SEMIBOLD_TTF: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");

/// RAII handle for in-memory Inter font registration (`AddFontMemResourceEx` /
/// `RemoveFontMemResourceEx`). Never installs anything system-wide and cleans up on Drop.
struct InterFontPack {
    handles: Vec<HANDLE>,
}

impl InterFontPack {
    fn load() -> Self {
        let mut handles = Vec::with_capacity(3);
        for bytes in [INTER_REGULAR_TTF, INTER_MEDIUM_TTF, INTER_SEMIBOLD_TTF] {
            let mut installed = 0u32;
            let h = unsafe {
                AddFontMemResourceEx(
                    bytes.as_ptr().cast(),
                    bytes.len() as u32,
                    null_mut(),
                    &raw mut installed,
                )
            };
            if !h.is_null() && installed > 0 {
                handles.push(h);
            }
        }
        Self { handles }
    }

    fn face_name(&self) -> &'static str {
        if self.handles.is_empty() {
            "Segoe UI"
        } else {
            "Inter"
        }
    }
}

impl Drop for InterFontPack {
    fn drop(&mut self) {
        for h in self.handles.drain(..) {
            if !h.is_null() {
                unsafe {
                    RemoveFontMemResourceEx(h);
                }
            }
        }
    }
}

struct FontSet {
    _inter: InterFontPack,
    #[cfg(test)]
    ui_face: &'static str,
    hero: HFONT,
    title: HFONT,
    section: HFONT,
    body: HFONT,
    body_bold: HFONT,
    small: HFONT,
    micro: HFONT,
    mono: HFONT,
    icon_small: HFONT,
    icon: HFONT,
    icon_large: HFONT,
}

impl FontSet {
    fn create(dpi: u32) -> Self {
        let inter = InterFontPack::load();
        let ui_face = inter.face_name();
        let make = |face: &str, px: i32, weight: i32| -> HFONT {
            let face_w = to_wide(face);
            unsafe {
                CreateFontW(
                    -scale(px, dpi),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    CLEARTYPE_QUALITY as u32,
                    0,
                    face_w.as_ptr(),
                )
            }
        };
        Self {
            _inter: inter,
            #[cfg(test)]
            ui_face,
            hero: make(ui_face, 30, 700),
            title: make(ui_face, 22, 700),
            section: make(ui_face, 17, 700),
            body: make(ui_face, 15, 400),
            body_bold: make(ui_face, 15, 600),
            small: make(ui_face, 14, 400),
            micro: make(ui_face, 12, 600),
            mono: make("Consolas", 13, 400),
            icon_small: make(ICON_FONT_FACE, 12, 400),
            icon: make(ICON_FONT_FACE, 16, 400),
            icon_large: make(ICON_FONT_FACE, 40, 400),
        }
    }
    #[cfg(test)]
    fn ui_face(&self) -> &'static str {
        self.ui_face
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        for f in [
            self.hero,
            self.title,
            self.section,
            self.body,
            self.body_bold,
            self.small,
            self.micro,
            self.mono,
            self.icon_small,
            self.icon,
            self.icon_large,
        ] {
            if !f.is_null() {
                unsafe { DeleteObject(f) };
            }
        }
    }
}

unsafe fn fill_solid(hdc: *mut core::ffi::c_void, r: &RECT, col: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(col);
        FillRect(hdc, r, br);
        DeleteObject(br);
    }
}

unsafe fn draw_rounded_box(
    hdc: *mut core::ffi::c_void,
    r: &RECT,
    fill: COLORREF,
    border: COLORREF,
    radius: i32,
) {
    let rad = (radius * 2).max(2);
    unsafe {
        let br = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_br = SelectObject(hdc, br);
        let old_pen = SelectObject(hdc, pen);
        RoundRect(hdc, r.left, r.top, r.right, r.bottom, rad, rad);
        SelectObject(hdc, old_br);
        SelectObject(hdc, old_pen);
        DeleteObject(br);
        DeleteObject(pen);
    }
}

unsafe fn draw_rounded_outline(
    hdc: *mut core::ffi::c_void,
    r: &RECT,
    border: COLORREF,
    radius: i32,
) {
    let rad = (radius * 2).max(2);
    unsafe {
        let null_br = GetStockObject(NULL_BRUSH);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_br = SelectObject(hdc, null_br);
        let old_pen = SelectObject(hdc, pen);
        RoundRect(hdc, r.left, r.top, r.right, r.bottom, rad, rad);
        SelectObject(hdc, old_br);
        SelectObject(hdc, old_pen);
        DeleteObject(pen);
    }
}

unsafe fn draw_flat_box(hdc: *mut core::ffi::c_void, r: &RECT, fill: COLORREF, border: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_br = SelectObject(hdc, br);
        let old_pen = SelectObject(hdc, pen);
        Rectangle(hdc, r.left, r.top, r.right, r.bottom);
        SelectObject(hdc, old_br);
        SelectObject(hdc, old_pen);
        DeleteObject(br);
        DeleteObject(pen);
    }
}

/// Draws a `t`-pixel outline (no fill) inside `r`.
unsafe fn draw_frame(hdc: *mut core::ffi::c_void, r: &RECT, col: COLORREF, t: i32) {
    unsafe {
        fill_solid(hdc, &mk_rect(r.left, r.top, r.right - r.left, t), col);
        fill_solid(
            hdc,
            &mk_rect(r.left, r.bottom - t, r.right - r.left, t),
            col,
        );
        fill_solid(hdc, &mk_rect(r.left, r.top, t, r.bottom - r.top), col);
        fill_solid(hdc, &mk_rect(r.right - t, r.top, t, r.bottom - r.top), col);
    }
}

unsafe fn draw_hline(hdc: *mut core::ffi::c_void, x1: i32, x2: i32, y: i32, col: COLORREF) {
    unsafe { fill_solid(hdc, &mk_rect(x1, y, (x2 - x1).max(0), 1), col) };
}

unsafe fn draw_vline(hdc: *mut core::ffi::c_void, x: i32, y1: i32, y2: i32, col: COLORREF) {
    unsafe { fill_solid(hdc, &mk_rect(x, y1, 1, (y2 - y1).max(0)), col) };
}

unsafe fn draw_text(
    hdc: *mut core::ffi::c_void,
    font: HFONT,
    color: COLORREF,
    text: &str,
    mut rect: RECT,
    flags: u32,
) {
    unsafe {
        let old_font = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, color);
        let w = to_wide(text);
        DrawTextW(
            hdc,
            w.as_ptr(),
            (w.len() - 1) as i32,
            &raw mut rect,
            flags | DT_NOPREFIX,
        );
        SelectObject(hdc, old_font);
    }
}

unsafe fn measure_text(hdc: *mut core::ffi::c_void, font: HFONT, text: &str) -> i32 {
    unsafe {
        let old_font = SelectObject(hdc, font);
        let w = to_wide(text);
        let mut size = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(hdc, w.as_ptr(), (w.len() - 1) as i32, &raw mut size);
        SelectObject(hdc, old_font);
        size.cx
    }
}

unsafe fn measure_wrapped_height(
    hdc: *mut core::ffi::c_void,
    font: HFONT,
    text: &str,
    max_width: i32,
) -> i32 {
    if max_width <= 4 || text.is_empty() {
        return 0;
    }
    unsafe {
        let old_font = SelectObject(hdc, font);
        let w = to_wide(text);
        let mut rc = mk_rect(0, 0, max_width, 0);
        DrawTextW(
            hdc,
            w.as_ptr(),
            (w.len() - 1) as i32,
            &raw mut rc,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_CALCRECT,
        );
        SelectObject(hdc, old_font);
        (rc.bottom - rc.top).max(1)
    }
}

#[derive(Clone, Copy)]
struct PillStyle {
    fill: COLORREF,
    border: COLORREF,
    text: COLORREF,
}

/// Paints a compact status/version pill badge and returns its total width.
unsafe fn paint_pill(
    hdc: *mut core::ffi::c_void,
    font: HFONT,
    dpi: u32,
    origin: (i32, i32, i32),
    label: &str,
    style: PillStyle,
) -> i32 {
    let (x, y, h) = origin;
    let tw = unsafe { measure_text(hdc, font, label) };
    let pad_x = scale(8, dpi);
    let w = tw + pad_x * 2;
    let r = mk_rect(x, y, w, h);
    unsafe {
        draw_flat_box(hdc, &r, style.fill, style.border);
        draw_text(
            hdc,
            font,
            style.text,
            label,
            r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
    w
}

/// Draws the app icon, or a flat "A" emblem when no icon resource is available.
unsafe fn draw_brand_mark(hdc: *mut core::ffi::c_void, icon: HICON, x: i32, y: i32, size: i32) {
    if !icon.is_null() {
        unsafe {
            DrawIconEx(hdc, x, y, icon, size, size, 0, null_mut(), 0x0003);
        }
        return;
    }
    // The test executable and unpackaged builds may not carry the icon.
    // These are the six folds of assets/americasm-logo.svg in its 256px viewBox.
    for (color, points) in [
        (rgb(67, 108, 18), &[(148, 44), (126, 96), (138, 122)][..]),
        (
            COL_ACCENT_PLAY,
            &[(148, 44), (182, 122), (138, 122), (126, 96)],
        ),
        (
            rgb(220, 226, 232),
            &[(82, 212), (104, 158), (144, 136), (156, 168)],
        ),
        (rgb(181, 192, 204), &[(82, 212), (104, 158), (112, 174)]),
        (
            COL_TEXT_PRIMARY,
            &[(144, 136), (196, 154), (218, 212), (174, 212), (156, 168)],
        ),
        (
            COL_TEXT_PRIMARY,
            &[(38, 212), (108, 44), (148, 44), (82, 212)],
        ),
    ] {
        let mut scaled = [POINT { x: 0, y: 0 }; 5];
        for (pt, (px, py)) in scaled.iter_mut().zip(points) {
            *pt = POINT {
                x: x + (px * size + 128) / 256,
                y: y + (py * size + 128) / 256,
            };
        }
        unsafe {
            let brush = CreateSolidBrush(color);
            let pen = CreatePen(PS_SOLID, 1, color);
            let old_b = SelectObject(hdc, brush);
            let old_p = SelectObject(hdc, pen);
            Polygon(hdc, scaled.as_ptr(), points.len() as i32);
            SelectObject(hdc, old_b);
            SelectObject(hdc, old_p);
            DeleteObject(brush);
            DeleteObject(pen);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BtnKind {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

#[derive(Clone, Copy, Default)]
struct BtnState {
    hovered: bool,
    hover_t: f32,
    pressed: bool,
    focused: bool,
    disabled: bool,
}

unsafe fn button_width(
    hdc: *mut core::ffi::c_void,
    fonts: &FontSet,
    label: &str,
    kind: BtnKind,
    dpi: u32,
) -> i32 {
    let text_w = unsafe { measure_text(hdc, fonts.body_bold, label) };
    if kind == BtnKind::Ghost {
        text_w + scale(24, dpi)
    } else {
        (text_w + scale(36, dpi)).max(scale(96, dpi))
    }
}

unsafe fn paint_button(
    hdc: *mut core::ffi::c_void,
    fonts: &FontSet,
    dpi: u32,
    r: &RECT,
    label: &str,
    kind: BtnKind,
    st: BtnState,
) {
    let ht = if st.hovered {
        if st.hover_t > 0.0 { st.hover_t } else { 1.0 }
    } else {
        0.0
    };
    let (fill, border, text) = if st.disabled {
        (Some(COL_BG_INSET), COL_BORDER_SUBTLE, COL_TEXT_MUTED)
    } else {
        match kind {
            BtnKind::Primary => {
                let f = if st.pressed {
                    COL_ACCENT_PLAY_PRESS
                } else if ht > 0.0 {
                    theme::lerp_colorref(COL_ACCENT_PLAY, COL_ACCENT_PLAY_HOVER, ht)
                } else {
                    COL_ACCENT_PLAY
                };
                (Some(f), f, COL_TEXT_ON_ACCENT)
            }
            BtnKind::Danger => {
                let f = if st.pressed {
                    COL_ACCENT_DANGER_HOVER
                } else if ht > 0.0 {
                    theme::lerp_colorref(COL_ACCENT_DANGER, COL_ACCENT_DANGER_HOVER, ht)
                } else {
                    COL_ACCENT_DANGER
                };
                (Some(f), f, COL_TEXT_ON_ACCENT)
            }
            BtnKind::Secondary => {
                let f = if st.pressed {
                    COL_BG_INSET
                } else if ht > 0.0 {
                    theme::lerp_colorref(COL_BG_SURFACE, COL_BG_SURFACE_HOVER, ht)
                } else {
                    COL_BG_SURFACE
                };
                let b = if ht > 0.0 {
                    theme::lerp_colorref(COL_BORDER, COL_TEXT_MUTED, ht)
                } else {
                    COL_BORDER
                };
                (Some(f), b, COL_TEXT_PRIMARY)
            }
            BtnKind::Ghost => {
                if st.pressed || ht > 0.0 {
                    let f = if st.pressed {
                        COL_BG_SURFACE_HOVER
                    } else {
                        theme::lerp_colorref(COL_BG_CANVAS, COL_BG_SURFACE_HOVER, ht)
                    };
                    let txt = theme::lerp_colorref(COL_ACCENT_BLUE, COL_TEXT_PRIMARY, ht);
                    (Some(f), f, txt)
                } else {
                    (None, COL_BORDER, COL_ACCENT_BLUE)
                }
            }
        }
    };
    unsafe {
        if let Some(fill) = fill {
            draw_rounded_box(hdc, r, fill, border, scale(8, dpi));
        }
        let pad_x = scale(8, dpi);
        let text_r = RECT {
            left: (r.left + pad_x).min(r.right),
            top: r.top,
            right: (r.right - pad_x).max(r.left),
            bottom: r.bottom,
        };
        draw_text(
            hdc,
            fonts.body_bold,
            text,
            label,
            text_r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        if st.focused {
            draw_frame(hdc, &inflate(r, scale(3, dpi)), COL_ACCENT_BLUE, 1);
        }
    }
}

/// Square checkbox; returns its rectangle.
unsafe fn paint_checkbox(
    hdc: *mut core::ffi::c_void,
    fonts: &FontSet,
    dpi: u32,
    x: i32,
    cy: i32,
    checked: bool,
    hovered: bool,
) -> RECT {
    let sz = scale(18, dpi);
    let r = mk_rect(x, cy - sz / 2, sz, sz);
    unsafe {
        if checked {
            draw_flat_box(hdc, &r, COL_ACCENT_BLUE, COL_ACCENT_BLUE);
            draw_text(
                hdc,
                fonts.icon_small,
                COL_BG_INSET,
                ICON_CHECK,
                r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        } else {
            draw_flat_box(
                hdc,
                &r,
                COL_BG_INSET,
                if hovered { COL_TEXT_MUTED } else { COL_BORDER },
            );
        }
    }
    r
}

/// Square radio marker (flat style): a filled inner square when selected.
unsafe fn paint_radio(
    hdc: *mut core::ffi::c_void,
    dpi: u32,
    x: i32,
    cy: i32,
    selected: bool,
    accent: COLORREF,
    hovered: bool,
) {
    let sz = scale(16, dpi);
    let r = mk_rect(x, cy - sz / 2, sz, sz);
    let border = if selected {
        accent
    } else if hovered {
        COL_TEXT_MUTED
    } else {
        COL_BORDER
    };
    unsafe {
        draw_flat_box(hdc, &r, COL_BG_INSET, border);
        if selected {
            let inset = scale(4, dpi);
            fill_solid(
                hdc,
                &mk_rect(
                    r.left + inset,
                    r.top + inset,
                    sz - inset * 2,
                    sz - inset * 2,
                ),
                accent,
            );
        }
    }
}

fn validation_color(v: &FolderValidation) -> COLORREF {
    match v {
        FolderValidation::Valid { .. } => COL_STATUS_OK,
        FolderValidation::NeedsAttention { .. } => COL_STATUS_WARN,
        FolderValidation::Invalid { .. } => COL_STATUS_DANGER,
    }
}

/// Which "Play AmericasM" shortcuts exist right now, in words.
fn shortcut_summary(target_dir: &Path) -> String {
    let desktop = desktop_shortcut_exists(target_dir);
    let start = known_start_menu_programs_dir().is_some_and(|d| {
        shortcut_belongs_to(
            &d.join(START_MENU_SUBDIR).join(PLAY_SHORTCUT_FILENAME),
            target_dir,
        )
    });
    match (desktop, start) {
        (true, true) => "Desktop and Start menu",
        (true, false) => "Desktop",
        (false, true) => "Start menu",
        (false, false) => "In the game folder only",
    }
    .to_owned()
}

fn desktop_shortcut_exists(target_dir: &Path) -> bool {
    known_desktop_dir()
        .is_some_and(|d| shortcut_belongs_to(&d.join(PLAY_SHORTCUT_FILENAME), target_dir))
}

/// A plain Windows message box with an information icon and OK.
fn show_info_box(title: &str, text: &str) {
    show_info_box_owned(null_mut(), title, text);
}

/// [`show_info_box`] owned by `owner`, which is disabled while it is shown.
fn show_info_box_owned(owner: HWND, title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    let title = to_wide(title);
    let text = to_wide(text);
    unsafe {
        MessageBoxW(
            owner,
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// A Windows Yes/No question; true on Yes.
fn ask_yes_no(owner: HWND, title: &str, text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MessageBoxW,
    };
    let title = to_wide(title);
    let text = to_wide(text);
    unsafe {
        MessageBoxW(
            owner,
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) == IDYES
    }
}

/// Starts this program again on its Setup window.
fn open_setup_window() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|exe| Command::new(exe).arg("--setup").spawn().is_ok())
}

// -----------------------------------------------------------------------------
// Setup Wizard: one-click install, manage (update / repair / uninstall), progress, result
// -----------------------------------------------------------------------------

const WIZARD_CLIENT_W: i32 = 680;
const WIZARD_CLIENT_H: i32 = 500;
const WIZARD_HEADER_H: i32 = 64;
const WIZARD_FOOTER_H: i32 = 68;
const WIZARD_PAD: i32 = 28;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ControlId {
    BtnPrimary,
    BtnClose,
    BtnBack,
    BtnPlay,
    BtnOpenHub,
    BtnChangeFolder,
    BtnBrowse,
    BtnManage,
    BtnCopyDetails,
    ActionUpdate,
    ActionRepair,
    ActionUninstall,
    OptDesktop,
    OptStartMenu,
    OptAutoUpdate,
    OptPurgeDataMp,
    Candidate(usize),
    EditPath,
}

impl ControlId {
    fn shows_hand(self) -> bool {
        self != ControlId::EditPath
    }
}

#[derive(Clone, Copy)]
struct HitRegion {
    id: ControlId,
    rect: RECT,
}

enum WizardWorkerEvent {
    Progress(u8, String),
    Done(WizardOutcome),
}

struct WizardWindowState {
    hwnd: HWND,
    edit_hwnd: HWND,
    edit_bg_brush: HBRUSH,
    icon_small: HICON,
    dpi: u32,
    fonts: FontSet,
    wizard: WizardState,
    pubkey_override: Option<String>,
    force_install: bool,
    display_progress: f32,
    hits: Vec<HitRegion>,
    hovered: Option<ControlId>,
    pressed: Option<ControlId>,
    focus: Option<ControlId>,
    focus_visible: bool,
    tracking_mouse: bool,
    suppress_edit_change: bool,
    launch_after_close: bool,
    launch_just_updated: bool,
    open_hub_after_close: bool,
    candidate_tags: Vec<&'static str>,
    details_copied: bool,
    shortcut_summary: String,
}

impl WizardWindowState {
    fn s(&self, px: i32) -> i32 {
        scale(px, self.dpi)
    }

    fn client_size(&self) -> (i32, i32) {
        let mut rc = mk_rect(0, 0, 0, 0);
        unsafe {
            GetClientRect(self.hwnd, &raw mut rc);
        }
        (rc.right - rc.left, rc.bottom - rc.top)
    }

    fn edit_frame_rect(&self, w: i32) -> RECT {
        let pad = self.s(WIZARD_PAD);
        let top = self.s(WIZARD_HEADER_H);
        let browse_w = self.s(116);
        mk_rect(
            pad,
            top + self.s(96),
            w - pad * 2 - browse_w - self.s(10),
            self.s(38),
        )
    }

    fn set_dpi(&mut self, dpi: u32) {
        if dpi == self.dpi {
            return;
        }
        self.dpi = dpi;
        let old = std::mem::replace(&mut self.fonts, FontSet::create(dpi));
        if !self.edit_hwnd.is_null() {
            unsafe {
                SendMessageW(self.edit_hwnd, WM_SETFONT, self.fonts.mono as WPARAM, 1);
            }
        }
        drop(old);
    }

    /// Shows the folder edit box on the folder page (inside its painted frame) and hides it
    /// everywhere else.
    fn sync_edit(&mut self) {
        if self.edit_hwnd.is_null() {
            return;
        }
        unsafe {
            if self.wizard.page == WizardPage::InstallFolder {
                let (w, _) = self.client_size();
                let f = self.edit_frame_rect(w);
                let eh = self.s(20);
                let ex = f.left + self.s(12);
                MoveWindow(
                    self.edit_hwnd,
                    ex,
                    f.top + (f.bottom - f.top - eh) / 2,
                    f.right - ex - self.s(10),
                    eh,
                    1,
                );
                let cur = self.read_edit_text();
                let want = self.wizard.target_dir.to_string_lossy().into_owned();
                if cur != want {
                    self.suppress_edit_change = true;
                    SetWindowTextW(self.edit_hwnd, to_wide(&want).as_ptr());
                    self.suppress_edit_change = false;
                }
                ShowWindow(self.edit_hwnd, SW_SHOW);
            } else {
                if GetFocus() == self.edit_hwnd {
                    SetFocus(self.hwnd);
                }
                ShowWindow(self.edit_hwnd, SW_HIDE);
            }
        }
    }

    fn read_edit_text(&self) -> String {
        if self.edit_hwnd.is_null() {
            return String::new();
        }
        unsafe {
            let len = GetWindowTextLengthW(self.edit_hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let got = GetWindowTextW(self.edit_hwnd, buf.as_mut_ptr(), buf.len() as i32);
            String::from_utf16_lossy(&buf[..got.max(0) as usize])
        }
    }

    fn focus_edit(&mut self) {
        if self.edit_hwnd.is_null() || self.wizard.page != WizardPage::InstallFolder {
            return;
        }
        self.focus = Some(ControlId::EditPath);
        unsafe {
            SetFocus(self.edit_hwnd);
            SendMessageW(self.edit_hwnd, EM_SETSEL, 0, -1);
        }
        self.invalidate();
    }

    fn after_page_change(&mut self) {
        self.focus = None;
        self.hovered = None;
        self.pressed = None;
        self.details_copied = false;
        self.sync_edit();
        self.invalidate();
    }

    fn trigger_worker(&mut self) {
        let hwnd_raw = self.hwnd as usize;
        let target_dir = self.wizard.target_dir.clone();
        let action = self.wizard.action;
        let options = self.wizard.options.clone();
        let pubkey_override = self.pubkey_override.clone();
        let force =
            self.force_install || matches!(action, WizardAction::Install | WizardAction::Repair);

        self.display_progress = 2.0;
        unsafe {
            SetTimer(self.hwnd, TIMER_SMOOTH_PROGRESS, 30, None);
        }

        thread::spawn(move || {
            let send = |ev: WizardWorkerEvent| {
                let boxed = Box::into_raw(Box::new(ev));
                unsafe {
                    let ok =
                        PostMessageW(hwnd_raw as HWND, WM_APP_WORKER_EVENT, 0, boxed as LPARAM);
                    if ok == 0 {
                        drop(Box::from_raw(boxed));
                    }
                }
            };

            if action == WizardAction::Uninstall {
                send(WizardWorkerEvent::Progress(
                    20,
                    "Removing AmericasM files...".to_owned(),
                ));
                match uninstall(&target_dir, options.purge_data_mp_on_uninstall) {
                    Ok(rep) if !rep.failed.is_empty() => {
                        // Files of ours are still there (in use): the Installed apps entry and
                        // the record stay, so Uninstall can be run again to finish.
                        let _ = program::remove_after_exit(&rep.pending_after_exit);
                        let list: Vec<String> =
                            rep.failed.iter().map(|p| p.display().to_string()).collect();
                        send(WizardWorkerEvent::Done(WizardOutcome::Failed {
                            message: format!(
                                "Uninstall could not remove {} file(s), probably because the game is still running. Close the game and run Uninstall again.\n{}",
                                list.len(),
                                list.join("\n")
                            ),
                        }));
                    }
                    Ok(rep) => {
                        send(WizardWorkerEvent::Progress(
                            70,
                            "Removing shortcuts and the Installed apps entry...".to_owned(),
                        ));
                        remove_user_shortcuts(&target_dir);
                        let _ = program::remove_registry_entries(&target_dir);
                        // The running AmericasM.exe goes once this window closes.
                        let _ = program::remove_after_exit(&rep.pending_after_exit);
                        let done = if rep.kept_modified.is_empty() {
                            "AmericasM was removed.".to_owned()
                        } else {
                            format!(
                                "AmericasM was removed. {} changed file(s) were kept.",
                                rep.kept_modified.len()
                            )
                        };
                        send(WizardWorkerEvent::Progress(100, done));
                        send(WizardWorkerEvent::Done(WizardOutcome::Uninstalled {
                            removed_asi: rep.removed_asi,
                            purged_data_mp: rep.removed_data_mp,
                        }));
                    }
                    Err(err) => {
                        send(WizardWorkerEvent::Done(WizardOutcome::Failed {
                            message: format!("Uninstall failed: {err}"),
                        }));
                    }
                }
                return;
            }

            // Install / Update / Repair
            let pubkey = match resolve_release_pubkey(pubkey_override.as_deref()) {
                Ok(pk) => pk,
                Err(err) => {
                    send(WizardWorkerEvent::Done(WizardOutcome::Failed {
                        message: format!("Invalid Ed25519 release public key: {err}"),
                    }));
                    return;
                }
            };

            if let Some(sf) = default_saved_path_file() {
                let _ = save_install_path(&sf, &target_dir);
            }

            let update_res = perform_signed_github_update_with_progress(
                &target_dir,
                &pubkey,
                None,
                force,
                |pct, msg| send(WizardWorkerEvent::Progress(pct, msg.to_owned())),
            );

            match update_res {
                Ok(maybe_report) => {
                    send(WizardWorkerEvent::Progress(
                        94,
                        "Saving your settings...".to_owned(),
                    ));
                    let _ = write_launcher_config(
                        &target_dir,
                        &LauncherConfig {
                            auto_update_on_launch: options.auto_update_on_launch,
                            series_s_mode: read_launcher_config(&target_dir)
                                .map(|c| c.series_s_mode)
                                .unwrap_or(false),
                        },
                    );
                    // AmericasM.exe in the game folder, files of earlier versions removed,
                    // the record of installed files, then the protocol and Installed apps entry.
                    let tidy = program::tidy_install(&target_dir, true);
                    if let Some(exe) = &tidy.program_exe {
                        program::register_program(&target_dir, exe);
                    }

                    send(WizardWorkerEvent::Progress(
                        97,
                        "Creating shortcuts...".to_owned(),
                    ));
                    let programs = known_start_menu_programs_dir();
                    let mut specs = build_shortcut_specs(
                        &target_dir,
                        &options,
                        known_desktop_dir().as_deref(),
                        programs.as_deref(),
                    );
                    if action == WizardAction::Install {
                        // The player ticked these: replace a shortcut only if it is this
                        // folder's own or nothing is there yet.
                        specs.retain(|s| {
                            s.link_path.starts_with(&target_dir)
                                || !s.link_path.exists()
                                || shortcut_belongs_to(&s.link_path, &target_dir)
                        });
                    } else {
                        // Update and Repair refresh the shortcuts this folder already has and
                        // bring back a missing Start menu entry (Windows Search needs it). They
                        // don't bring back a deleted Desktop shortcut or take over another
                        // install's.
                        specs.retain(|s| {
                            refresh_keeps_shortcut(s, &target_dir, programs.as_deref())
                        });
                    }
                    let created = specs
                        .iter()
                        .filter(|spec| create_windows_shortcut(spec).is_ok())
                        .count();

                    let outcome = match maybe_report {
                        Some(rep) => {
                            let short = rep.asi_blake3_hex.chars().take(16).collect();
                            send(WizardWorkerEvent::Progress(
                                100,
                                format!("AmericasM {} is ready.", rep.installed_version),
                            ));
                            WizardOutcome::Installed {
                                version: rep.installed_version,
                                blake3_short: short,
                                already_up_to_date: false,
                                shortcuts_created: created,
                            }
                        }
                        None => {
                            let outcome = resolve_wizard_up_to_date_outcome(
                                &target_dir,
                                &pubkey,
                                created,
                            );
                            if let WizardOutcome::Installed { ref version, .. } = outcome {
                                send(WizardWorkerEvent::Progress(
                                    100,
                                    format!("AmericasM {version} is ready."),
                                ));
                            }
                            outcome
                        }
                    };
                    send(WizardWorkerEvent::Done(outcome));
                }
                Err(err) => {
                    send(WizardWorkerEvent::Done(WizardOutcome::Failed {
                        message: format!("{err}"),
                    }));
                }
            }
        });
    }

    fn close(&self) {
        if !self.wizard.operation_running {
            unsafe { DestroyWindow(self.hwnd) };
        }
    }

    /// The main button of each page (also what Enter does).
    fn primary_action(&mut self) {
        match self.wizard.page {
            WizardPage::Welcome | WizardPage::Options => {
                if self.wizard.start_now() {
                    self.after_page_change();
                    self.trigger_worker();
                } else if !self.wizard.operation_running {
                    self.wizard.open_folder_page();
                    self.after_page_change();
                    self.focus_edit();
                }
            }
            WizardPage::InstallFolder => {
                if self.wizard.confirm_folder() {
                    self.after_page_change();
                }
            }
            WizardPage::Progress => {}
            WizardPage::Complete => match &self.wizard.outcome {
                Some(WizardOutcome::Installed { .. }) => {
                    self.launch_after_close = true;
                    self.launch_just_updated = true;
                    self.close();
                }
                Some(WizardOutcome::Failed { .. }) => {
                    if self.wizard.retry() {
                        self.after_page_change();
                        self.trigger_worker();
                    }
                }
                _ => self.close(),
            },
        }
    }

    fn escape(&mut self) {
        if self.wizard.operation_running {
            return;
        }
        if self.wizard.page == WizardPage::InstallFolder {
            if self.wizard.back() {
                self.after_page_change();
            }
        } else {
            self.close();
        }
    }

    fn handle_click(&mut self, id: ControlId) {
        match id {
            ControlId::BtnPrimary => self.primary_action(),
            ControlId::BtnClose => self.close(),
            ControlId::BtnBack => {
                if self.wizard.back() {
                    self.after_page_change();
                }
            }
            ControlId::BtnPlay => {
                self.launch_after_close = true;
                self.close();
            }
            ControlId::BtnOpenHub => {
                self.open_hub_after_close = true;
                self.close();
            }
            ControlId::BtnChangeFolder => {
                self.wizard.open_folder_page();
                self.after_page_change();
                self.focus_edit();
            }
            ControlId::BtnBrowse => {
                let init = self
                    .wizard
                    .target_dir
                    .is_dir()
                    .then_some(self.wizard.target_dir.as_path());
                if let Some(chosen) = pick_folder_modern(self.hwnd, init) {
                    self.wizard.set_target_dir(chosen);
                    self.sync_edit();
                    self.invalidate();
                }
            }
            ControlId::BtnManage => {
                self.wizard.return_to_manage();
                self.after_page_change();
            }
            ControlId::BtnCopyDetails => {
                if let Some(WizardOutcome::Failed { message }) = &self.wizard.outcome {
                    let text = format!(
                        "AmericasM Setup {}\nFolder: {}\n{}",
                        env!("CARGO_PKG_VERSION"),
                        self.wizard.target_dir.display(),
                        message
                    );
                    self.details_copied = copy_text_to_clipboard(self.hwnd, &text);
                    self.invalidate();
                }
            }
            ControlId::ActionUpdate => {
                self.wizard.select_action(WizardAction::Update);
                self.invalidate();
            }
            ControlId::ActionRepair => {
                self.wizard.select_action(WizardAction::Repair);
                self.invalidate();
            }
            ControlId::ActionUninstall => {
                self.wizard.select_action(WizardAction::Uninstall);
                self.invalidate();
            }
            ControlId::OptDesktop => {
                self.wizard.options.create_desktop_shortcut =
                    !self.wizard.options.create_desktop_shortcut;
                self.invalidate();
            }
            ControlId::OptStartMenu => {
                self.wizard.options.create_start_menu_shortcut =
                    !self.wizard.options.create_start_menu_shortcut;
                self.invalidate();
            }
            ControlId::OptAutoUpdate => {
                self.wizard.options.auto_update_on_launch =
                    !self.wizard.options.auto_update_on_launch;
                self.invalidate();
            }
            ControlId::OptPurgeDataMp => {
                self.wizard.options.purge_data_mp_on_uninstall =
                    !self.wizard.options.purge_data_mp_on_uninstall;
                self.invalidate();
            }
            ControlId::Candidate(idx) => {
                if let Some(path) = self.wizard.detected_candidates.get(idx).cloned() {
                    self.wizard.set_target_dir(path);
                    self.sync_edit();
                    self.invalidate();
                }
            }
            ControlId::EditPath => self.focus_edit(),
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<ControlId> {
        self.hits
            .iter()
            .rev()
            .find(|h| pt_in_rect(&h.rect, x, y))
            .map(|h| h.id)
    }

    /// Tab / Shift+Tab through everything clickable on the page, in reading order.
    fn move_focus(&mut self, backwards: bool) {
        let mut order: Vec<ControlId> = Vec::new();
        for h in &self.hits {
            if !order.contains(&h.id) {
                order.push(h.id);
            }
        }
        if order.is_empty() {
            return;
        }
        let n = order.len();
        let next = match self.focus.and_then(|f| order.iter().position(|x| *x == f)) {
            Some(i) if backwards => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if backwards => n - 1,
            None => 0,
        };
        let id = order[next];
        self.focus_visible = true;
        if id == ControlId::EditPath {
            self.focus_edit();
        } else {
            self.focus = Some(id);
            unsafe {
                SetFocus(self.hwnd);
            }
        }
        self.invalidate();
    }

    fn is_focused(&self, id: ControlId) -> bool {
        self.focus_visible && self.focus == Some(id)
    }

    fn invalidate(&self) {
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    unsafe fn button(
        &mut self,
        hdc: *mut core::ffi::c_void,
        id: ControlId,
        r: RECT,
        label: &str,
        kind: BtnKind,
        enabled: bool,
    ) {
        let st = BtnState {
            hovered: enabled && self.hovered == Some(id),
            pressed: enabled && self.pressed == Some(id),
            focused: enabled && self.is_focused(id),
            disabled: !enabled,
            ..Default::default()
        };
        unsafe { paint_button(hdc, &self.fonts, self.dpi, &r, label, kind, st) };
        if enabled {
            self.hits.push(HitRegion { id, rect: r });
        }
    }

    /// Checkbox plus label; the whole row is clickable.
    unsafe fn check_row(
        &mut self,
        hdc: *mut core::ffi::c_void,
        id: ControlId,
        x: i32,
        y: i32,
        checked: bool,
        label: &str,
    ) {
        let row_h = self.s(28);
        let hovered = self.hovered == Some(id);
        unsafe {
            paint_checkbox(
                hdc,
                &self.fonts,
                self.dpi,
                x,
                y + row_h / 2,
                checked,
                hovered,
            );
            let tx = x + self.s(30);
            let tw = measure_text(hdc, self.fonts.body, label);
            draw_text(
                hdc,
                self.fonts.body,
                COL_TEXT_PRIMARY,
                label,
                mk_rect(tx, y, tw + self.s(4), row_h),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            let hit = mk_rect(x - self.s(6), y, tx - x + tw + self.s(14), row_h);
            if self.is_focused(id) {
                draw_frame(hdc, &hit, COL_ACCENT_BLUE, 1);
            }
            self.hits.push(HitRegion { id, rect: hit });
        }
    }

    fn paint(&mut self, hdc: *mut core::ffi::c_void, client: RECT) {
        self.hits.clear();
        let w = client.right - client.left;
        let h = client.bottom - client.top;
        let header_h = self.s(WIZARD_HEADER_H);
        let footer_h = self.s(WIZARD_FOOTER_H);
        let content_bottom = h - footer_h;

        unsafe {
            fill_solid(hdc, &client, COL_BG_CANVAS);

            // Header: brand, version, steps
            fill_solid(hdc, &mk_rect(0, 0, w, header_h), COL_BG_TOPBAR);
            draw_hline(hdc, 0, w, header_h - 1, COL_BORDER);
            let pad = self.s(WIZARD_PAD);
            draw_brand_mark(hdc, self.icon_small, pad, self.s(18), self.s(28));
            draw_text(
                hdc,
                self.fonts.section,
                COL_TEXT_PRIMARY,
                "AmericasM Setup",
                mk_rect(pad + self.s(40), self.s(13), self.s(220), self.s(22)),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_MUTED,
                &format!("Version {}", env!("CARGO_PKG_VERSION")),
                mk_rect(pad + self.s(40), self.s(34), self.s(220), self.s(18)),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            self.paint_steps(hdc, w, header_h);

            match self.wizard.page {
                WizardPage::Welcome | WizardPage::Options => {
                    self.paint_welcome(hdc, w, header_h);
                }
                WizardPage::InstallFolder => self.paint_folder(hdc, w, header_h, content_bottom),
                WizardPage::Progress => self.paint_progress(hdc, w, header_h, content_bottom),
                WizardPage::Complete => self.paint_complete(hdc, w, header_h, content_bottom),
            }

            fill_solid(hdc, &mk_rect(0, content_bottom, w, footer_h), COL_BG_TOPBAR);
            draw_hline(hdc, 0, w, content_bottom, COL_BORDER);
            self.paint_footer(hdc, w, content_bottom, footer_h);
        }
    }

    unsafe fn paint_steps(&mut self, hdc: *mut core::ffi::c_void, w: i32, header_h: i32) {
        let labels: [&str; 3] = if self.wizard.action.is_uninstall() {
            ["Choose", "Remove", "Done"]
        } else {
            ["Set up", "Install", "Play"]
        };
        let (current, failed) = match self.wizard.page {
            WizardPage::Welcome | WizardPage::InstallFolder | WizardPage::Options => {
                (0usize, false)
            }
            WizardPage::Progress => (1, false),
            WizardPage::Complete => match self.wizard.outcome {
                Some(WizardOutcome::Failed { .. }) => (1, true),
                _ => (3, false),
            },
        };
        let tile = self.s(20);
        let gap = self.s(8);
        let conn = self.s(16);
        let conn_margin = self.s(8);
        let widths: Vec<i32> = labels
            .iter()
            .map(|l| unsafe { measure_text(hdc, self.fonts.small, l) })
            .collect();
        let total: i32 = widths.iter().map(|lw| tile + gap + lw).sum::<i32>()
            + (labels.len() as i32 - 1) * (conn + conn_margin * 2);
        let mut x = w - self.s(WIZARD_PAD) - total;
        let cy = header_h / 2;
        for (i, label) in labels.iter().enumerate() {
            let r = mk_rect(x, cy - tile / 2, tile, tile);
            let done = i < current;
            let is_cur = i == current;
            let center = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
            unsafe {
                if done {
                    draw_flat_box(hdc, &r, COL_STATUS_OK, COL_STATUS_OK);
                    draw_text(
                        hdc,
                        self.fonts.icon_small,
                        COL_BG_INSET,
                        ICON_CHECK,
                        r,
                        center,
                    );
                } else if is_cur && failed {
                    draw_flat_box(hdc, &r, COL_STATUS_DANGER, COL_STATUS_DANGER);
                    draw_text(hdc, self.fonts.body_bold, COL_BG_INSET, "!", r, center);
                } else if is_cur {
                    draw_flat_box(hdc, &r, COL_ACCENT_BLUE, COL_ACCENT_BLUE);
                    draw_text(
                        hdc,
                        self.fonts.body_bold,
                        COL_BG_INSET,
                        &(i + 1).to_string(),
                        r,
                        center,
                    );
                } else {
                    draw_flat_box(hdc, &r, COL_BG_INSET, COL_BORDER);
                    draw_text(
                        hdc,
                        self.fonts.small,
                        COL_TEXT_MUTED,
                        &(i + 1).to_string(),
                        r,
                        center,
                    );
                }
                let label_col = if is_cur {
                    COL_TEXT_PRIMARY
                } else if done {
                    COL_TEXT_SECONDARY
                } else {
                    COL_TEXT_MUTED
                };
                draw_text(
                    hdc,
                    self.fonts.small,
                    label_col,
                    label,
                    mk_rect(x + tile + gap, cy - self.s(10), widths[i] + 2, self.s(20)),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
            }
            x += tile + gap + widths[i];
            if i + 1 < labels.len() {
                let col = if done { COL_STATUS_OK } else { COL_BORDER };
                unsafe { draw_hline(hdc, x + conn_margin, x + conn_margin + conn, cy, col) };
                x += conn + conn_margin * 2;
            }
        }
    }

    unsafe fn paint_title(
        &self,
        hdc: *mut core::ffi::c_void,
        x: i32,
        top: i32,
        width: i32,
        title: &str,
        subtitle: &str,
    ) {
        unsafe {
            draw_text(
                hdc,
                self.fonts.title,
                COL_TEXT_PRIMARY,
                title,
                mk_rect(x, top + self.s(22), width, self.s(32)),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            draw_text(
                hdc,
                self.fonts.body,
                COL_TEXT_SECONDARY,
                subtitle,
                mk_rect(x, top + self.s(56), width, self.s(20)),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }
    }

    unsafe fn paint_folder_card(&mut self, hdc: *mut core::ffi::c_void, r: RECT) {
        let dpi = self.dpi;
        unsafe {
            draw_flat_box(hdc, &r, COL_BG_SURFACE, COL_BORDER);
            let inner_l = r.left + self.s(16);
            let label = "Change…";
            let btn_w = button_width(hdc, &self.fonts, label, BtnKind::Secondary, dpi);
            let btn_h = self.s(34);
            let btn_r = mk_rect(
                r.right - self.s(16) - btn_w,
                r.top + (r.bottom - r.top - btn_h) / 2,
                btn_w,
                btn_h,
            );
            let text_w = btn_r.left - self.s(16) - inner_l;
            draw_text(
                hdc,
                self.fonts.micro,
                COL_TEXT_MUTED,
                "Game folder",
                mk_rect(inner_l, r.top + self.s(12), text_w, self.s(14)),
                DT_LEFT | DT_SINGLELINE,
            );
            let path = self.wizard.target_dir.to_string_lossy().into_owned();
            let path_r = mk_rect(inner_l, r.top + self.s(29), text_w, self.s(22));
            if path.is_empty() {
                draw_text(
                    hdc,
                    self.fonts.body,
                    COL_TEXT_SECONDARY,
                    "No game folder found yet",
                    path_r,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
            } else {
                draw_text(
                    hdc,
                    self.fonts.mono,
                    COL_TEXT_PRIMARY,
                    &path,
                    path_r,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS,
                );
            }
            let line_y = r.top + self.s(54);
            let dot = self.s(8);
            fill_solid(
                hdc,
                &mk_rect(inner_l, line_y + (self.s(18) - dot) / 2, dot, dot),
                validation_color(&self.wizard.validation),
            );
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_SECONDARY,
                self.wizard.validation.summary(),
                mk_rect(
                    inner_l + self.s(16),
                    line_y,
                    text_w - self.s(16),
                    self.s(18),
                ),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            self.button(
                hdc,
                ControlId::BtnChangeFolder,
                btn_r,
                label,
                BtnKind::Secondary,
                true,
            );
        }
    }

    unsafe fn paint_welcome(&mut self, hdc: *mut core::ffi::c_void, w: i32, top: i32) {
        let dpi = self.dpi;
        let pad = self.s(WIZARD_PAD);
        let cw = w - pad * 2;
        let existing = matches!(self.wizard.mode, WizardMode::ExistingInstall { .. });

        let title = match &self.wizard.mode {
            WizardMode::ExistingInstall {
                installed_version: Some(v),
                ..
            } => format!("AmericasM {v} is installed"),
            WizardMode::ExistingInstall { .. } => "AmericasM is installed".to_owned(),
            WizardMode::FreshInstall => "Install AmericasM".to_owned(),
        };
        let subtitle = if existing {
            "Update to the newest version, repair a broken install, or remove it."
        } else {
            "Choose the game folder and options, then press Install."
        };

        unsafe {
            self.paint_title(hdc, pad, top, cw, &title, subtitle);
            self.paint_folder_card(hdc, mk_rect(pad, top + self.s(92), cw, self.s(80)));

            let sec_y = top + self.s(194);
            if existing {
                draw_text(
                    hdc,
                    self.fonts.micro,
                    COL_TEXT_MUTED,
                    "Manage installation",
                    mk_rect(pad, sec_y, cw, self.s(14)),
                    DT_LEFT | DT_SINGLELINE,
                );
                let gap = self.s(12);
                let tile_w = (cw - gap * 2) / 3;
                let tile_y = sec_y + self.s(22);
                let tile_h = self.s(78);
                let tiles = [
                    (
                        ControlId::ActionUpdate,
                        WizardAction::Update,
                        "Update",
                        "Get the newest version.",
                    ),
                    (
                        ControlId::ActionRepair,
                        WizardAction::Repair,
                        "Repair",
                        "Download and replace every AmericasM file.",
                    ),
                    (
                        ControlId::ActionUninstall,
                        WizardAction::Uninstall,
                        "Uninstall",
                        "Remove AmericasM from this game folder.",
                    ),
                ];
                for (i, (id, act, name, desc)) in tiles.iter().enumerate() {
                    let r = mk_rect(pad + (i as i32) * (tile_w + gap), tile_y, tile_w, tile_h);
                    let selected = self.wizard.action == *act;
                    let hovered = self.hovered == Some(*id);
                    let accent = if *act == WizardAction::Uninstall {
                        COL_STATUS_DANGER
                    } else {
                        COL_ACCENT_BLUE
                    };
                    let fill = if selected || hovered {
                        COL_BG_SURFACE_HOVER
                    } else {
                        COL_BG_SURFACE
                    };
                    let border = if selected {
                        accent
                    } else if hovered {
                        COL_TEXT_MUTED
                    } else {
                        COL_BORDER
                    };
                    draw_flat_box(hdc, &r, fill, border);
                    if selected {
                        draw_frame(hdc, &inflate(&r, -1), accent, 1);
                    }
                    paint_radio(
                        hdc,
                        dpi,
                        r.left + self.s(14),
                        r.top + self.s(22),
                        selected,
                        accent,
                        hovered,
                    );
                    draw_text(
                        hdc,
                        self.fonts.body_bold,
                        COL_TEXT_PRIMARY,
                        name,
                        mk_rect(
                            r.left + self.s(38),
                            r.top + self.s(12),
                            tile_w - self.s(50),
                            self.s(20),
                        ),
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );
                    draw_text(
                        hdc,
                        self.fonts.small,
                        COL_TEXT_SECONDARY,
                        desc,
                        mk_rect(
                            r.left + self.s(14),
                            r.top + self.s(38),
                            tile_w - self.s(28),
                            self.s(34),
                        ),
                        DT_LEFT | DT_WORDBREAK,
                    );
                    if self.is_focused(*id) {
                        draw_frame(hdc, &inflate(&r, self.s(3)), COL_ACCENT_BLUE, 1);
                    }
                    self.hits.push(HitRegion { id: *id, rect: r });
                }
                let opt_y = tile_y + tile_h + self.s(18);
                if self.wizard.action.is_uninstall() {
                    self.check_row(
                        hdc,
                        ControlId::OptPurgeDataMp,
                        pad,
                        opt_y,
                        self.wizard.options.purge_data_mp_on_uninstall,
                        "Also delete multiplayer settings and saved servers",
                    );
                } else {
                    self.check_row(
                        hdc,
                        ControlId::OptAutoUpdate,
                        pad,
                        opt_y,
                        self.wizard.options.auto_update_on_launch,
                        "Keep AmericasM up to date automatically",
                    );
                }
            } else {
                draw_text(
                    hdc,
                    self.fonts.micro,
                    COL_TEXT_MUTED,
                    "Installation options",
                    mk_rect(pad, sec_y, cw, self.s(14)),
                    DT_LEFT | DT_SINGLELINE,
                );
                let art = mk_rect(w - pad - self.s(278), sec_y, self.s(278), self.s(124));
                if !cover::draw(hdc, art) {
                    draw_brand_mark(
                        hdc,
                        self.icon_small,
                        art.left + self.s(91),
                        art.top + self.s(14),
                        self.s(96),
                    );
                }
                let rows = [
                    (
                        ControlId::OptDesktop,
                        self.wizard.options.create_desktop_shortcut,
                        "Create a desktop shortcut",
                    ),
                    (
                        ControlId::OptStartMenu,
                        self.wizard.options.create_start_menu_shortcut,
                        "Add to the Start menu",
                    ),
                    (
                        ControlId::OptAutoUpdate,
                        self.wizard.options.auto_update_on_launch,
                        "Keep AmericasM up to date automatically",
                    ),
                ];
                for (i, (id, checked, label)) in rows.iter().enumerate() {
                    let y = sec_y + self.s(22) + (i as i32) * self.s(34);
                    self.check_row(hdc, *id, pad, y, *checked, label);
                }
            }
        }
    }

    unsafe fn paint_folder(&mut self, hdc: *mut core::ffi::c_void, w: i32, top: i32, bottom: i32) {
        let pad = self.s(WIZARD_PAD);
        let cw = w - pad * 2;
        unsafe {
            self.paint_title(
                hdc,
                pad,
                top,
                cw,
                "Choose your game folder",
                "Pick the folder your game runs from. It holds larp.exe (in bin) or vodka.exe.",
            );

            let f = self.edit_frame_rect(w);
            let edit_focused = !self.edit_hwnd.is_null() && GetFocus() == self.edit_hwnd;
            let frame_border = if edit_focused {
                COL_ACCENT_BLUE
            } else if self.hovered == Some(ControlId::EditPath) {
                COL_TEXT_MUTED
            } else {
                COL_BORDER
            };
            draw_flat_box(hdc, &f, COL_BG_INSET, frame_border);
            self.hits.push(HitRegion {
                id: ControlId::EditPath,
                rect: f,
            });
            let browse_r = mk_rect(f.right + self.s(10), f.top, self.s(116), f.bottom - f.top);
            self.button(
                hdc,
                ControlId::BtnBrowse,
                browse_r,
                "Browse…",
                BtnKind::Secondary,
                true,
            );

            let val_y = f.bottom + self.s(14);
            let dot = self.s(8);
            fill_solid(
                hdc,
                &mk_rect(pad, val_y + (self.s(20) - dot) / 2, dot, dot),
                validation_color(&self.wizard.validation),
            );
            draw_text(
                hdc,
                self.fonts.body,
                COL_TEXT_PRIMARY,
                self.wizard.validation.summary(),
                mk_rect(pad + self.s(16), val_y, cw - self.s(16), self.s(40)),
                DT_LEFT | DT_WORDBREAK,
            );

            let label_y = top + self.s(196);
            draw_text(
                hdc,
                self.fonts.micro,
                COL_TEXT_MUTED,
                "FOUND ON THIS PC",
                mk_rect(pad, label_y, cw, self.s(14)),
                DT_LEFT | DT_SINGLELINE,
            );
            let rows_top = label_y + self.s(22);
            if self.wizard.detected_candidates.is_empty() {
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_SECONDARY,
                    "Setup didn't find a game on this PC. Use Browse… to pick the folder.",
                    mk_rect(pad, rows_top, cw, self.s(20)),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                return;
            }
            let row_h = self.s(36);
            let step = self.s(42);
            let max_rows =
                (((bottom - self.s(10)) - rows_top + (step - row_h)) / step).max(1) as usize;
            let candidates = self.wizard.detected_candidates.clone();
            for (i, cand) in candidates.iter().take(max_rows).enumerate() {
                let id = ControlId::Candidate(i);
                let r = mk_rect(pad, rows_top + (i as i32) * step, cw, row_h);
                let selected = *cand == self.wizard.target_dir;
                let hovered = self.hovered == Some(id);
                let fill = if selected || hovered {
                    COL_BG_SURFACE_HOVER
                } else {
                    COL_BG_SURFACE
                };
                let border = if selected {
                    COL_ACCENT_BLUE
                } else if hovered {
                    COL_TEXT_MUTED
                } else {
                    COL_BORDER_SUBTLE
                };
                draw_flat_box(hdc, &r, fill, border);
                let cy = r.top + row_h / 2;
                paint_radio(
                    hdc,
                    self.dpi,
                    r.left + self.s(14),
                    cy,
                    selected,
                    COL_ACCENT_BLUE,
                    hovered,
                );
                let tag = self.candidate_tags.get(i).copied().unwrap_or("");
                let tag_w = measure_text(hdc, self.fonts.small, tag);
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_MUTED,
                    tag,
                    mk_rect(r.right - self.s(14) - tag_w, r.top, tag_w + 2, row_h),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                let text_l = r.left + self.s(40);
                draw_text(
                    hdc,
                    self.fonts.mono,
                    if selected {
                        COL_TEXT_PRIMARY
                    } else {
                        COL_TEXT_SECONDARY
                    },
                    &cand.to_string_lossy(),
                    mk_rect(text_l, r.top, r.right - self.s(28) - tag_w - text_l, row_h),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS,
                );
                if self.is_focused(id) {
                    draw_frame(hdc, &inflate(&r, self.s(3)), COL_ACCENT_BLUE, 1);
                }
                self.hits.push(HitRegion { id, rect: r });
            }
        }
    }

    unsafe fn paint_progress(
        &mut self,
        hdc: *mut core::ffi::c_void,
        w: i32,
        top: i32,
        bottom: i32,
    ) {
        let pad = self.s(WIZARD_PAD);
        let cw = w - pad * 2;
        let pct = self.display_progress.round().clamp(0.0, 100.0) as i32;
        unsafe {
            draw_text(
                hdc,
                self.fonts.title,
                COL_TEXT_PRIMARY,
                self.wizard.action.progress_heading(),
                mk_rect(pad, top + self.s(22), cw - self.s(90), self.s(32)),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                self.fonts.section,
                COL_ACCENT_BLUE,
                &format!("{pct}%"),
                mk_rect(
                    w - pad - self.s(90),
                    top + self.s(22),
                    self.s(90),
                    self.s(32),
                ),
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                self.fonts.body,
                COL_TEXT_SECONDARY,
                &self.wizard.status_headline,
                mk_rect(pad, top + self.s(56), cw, self.s(20)),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            let bar = mk_rect(pad, top + self.s(92), cw, self.s(8));
            draw_flat_box(hdc, &bar, COL_BG_INSET, COL_BORDER);
            let fill_w = ((cw - 2) * pct) / 100;
            if fill_w > 0 {
                fill_solid(
                    hdc,
                    &mk_rect(bar.left + 1, bar.top + 1, fill_w, bar.bottom - bar.top - 2),
                    COL_ACCENT_BLUE,
                );
            }

            // What has happened so far: finished steps get a check, the current one a dot.
            let mut steps: Vec<&str> = Vec::new();
            for line in &self.wizard.log_lines {
                if steps.last() != Some(&line.as_str()) {
                    steps.push(line.as_str());
                }
            }
            let list_top = top + self.s(124);
            let row_h = self.s(28);
            let max_rows = ((bottom - self.s(10) - list_top) / row_h).max(1) as usize;
            let start = steps.len().saturating_sub(max_rows);
            let running = self.wizard.operation_running;
            for (i, line) in steps[start..].iter().enumerate() {
                let y = list_top + (i as i32) * row_h;
                let is_current = running && start + i + 1 == steps.len();
                let icon_r = mk_rect(pad, y, self.s(20), row_h);
                if is_current {
                    let d = self.s(8);
                    fill_solid(
                        hdc,
                        &mk_rect(
                            icon_r.left + (self.s(20) - d) / 2,
                            y + (row_h - d) / 2,
                            d,
                            d,
                        ),
                        COL_ACCENT_BLUE,
                    );
                } else {
                    draw_text(
                        hdc,
                        self.fonts.icon_small,
                        COL_STATUS_OK,
                        ICON_CHECK,
                        icon_r,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                }
                draw_text(
                    hdc,
                    self.fonts.body,
                    if is_current {
                        COL_TEXT_PRIMARY
                    } else {
                        COL_TEXT_SECONDARY
                    },
                    line,
                    mk_rect(pad + self.s(30), y, cw - self.s(30), row_h),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
        }
    }

    unsafe fn paint_detail_rows(
        &self,
        hdc: *mut core::ffi::c_void,
        x: i32,
        y: i32,
        width: i32,
        rows: &[(&str, String, COLORREF)],
    ) {
        let row_h = self.s(30);
        let pad_v = self.s(8);
        let card = mk_rect(x, y, width, pad_v * 2 + row_h * rows.len() as i32);
        unsafe {
            draw_flat_box(hdc, &card, COL_BG_SURFACE, COL_BORDER);
            for (i, (label, value, col)) in rows.iter().enumerate() {
                let ry = y + pad_v + (i as i32) * row_h;
                if i > 0 {
                    draw_hline(
                        hdc,
                        x + self.s(16),
                        x + width - self.s(16),
                        ry,
                        COL_BORDER_SUBTLE,
                    );
                }
                draw_text(
                    hdc,
                    self.fonts.body,
                    COL_TEXT_MUTED,
                    label,
                    mk_rect(x + self.s(16), ry, self.s(150), row_h),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                draw_text(
                    hdc,
                    self.fonts.body,
                    *col,
                    value,
                    mk_rect(x + self.s(170), ry, width - self.s(186), row_h),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS,
                );
            }
        }
    }

    unsafe fn paint_complete(
        &mut self,
        hdc: *mut core::ffi::c_void,
        w: i32,
        top: i32,
        bottom: i32,
    ) {
        let pad = self.s(WIZARD_PAD);
        let cw = w - pad * 2;
        let text_x = pad + self.s(60);
        let text_w = w - pad - text_x;
        let icon_r = mk_rect(pad, top + self.s(24), self.s(44), self.s(44));
        let center = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        let outcome = self.wizard.outcome.clone();
        unsafe {
            match outcome {
                Some(WizardOutcome::Installed {
                    version,
                    already_up_to_date,
                    ..
                }) => {
                    draw_text(
                        hdc,
                        self.fonts.icon_large,
                        COL_STATUS_OK,
                        ICON_COMPLETED,
                        icon_r,
                        center,
                    );
                    let title = if already_up_to_date {
                        "AmericasM is up to date"
                    } else {
                        match self.wizard.action {
                            WizardAction::Update => "AmericasM was updated",
                            WizardAction::Repair => "AmericasM was repaired",
                            _ => "AmericasM is installed",
                        }
                    };
                    let subtitle = if desktop_shortcut_exists(&self.wizard.target_dir) {
                        "Start it with Play, or with the Play AmericasM shortcut."
                    } else {
                        "Start it with Play."
                    };
                    self.paint_title(hdc, text_x, top, text_w, title, subtitle);
                    let rows = [
                        ("Version", version, COL_TEXT_PRIMARY),
                        (
                            "Game folder",
                            self.wizard.target_dir.to_string_lossy().into_owned(),
                            COL_TEXT_PRIMARY,
                        ),
                        ("Shortcuts", self.shortcut_summary.clone(), COL_TEXT_PRIMARY),
                        (
                            "Updates",
                            if self.wizard.options.auto_update_on_launch {
                                "Automatic, checked each time you play".to_owned()
                            } else {
                                "Manual, run Setup to update".to_owned()
                            },
                            COL_TEXT_PRIMARY,
                        ),
                        ("Singleplayer saves", "Untouched".to_owned(), COL_STATUS_OK),
                    ];
                    self.paint_detail_rows(hdc, pad, top + self.s(100), cw, &rows);
                }
                Some(WizardOutcome::Uninstalled {
                    removed_asi,
                    purged_data_mp,
                }) => {
                    draw_text(
                        hdc,
                        self.fonts.icon_large,
                        COL_STATUS_OK,
                        ICON_COMPLETED,
                        icon_r,
                        center,
                    );
                    self.paint_title(
                        hdc,
                        text_x,
                        top,
                        text_w,
                        "AmericasM was removed",
                        "Your game and singleplayer saves were not changed.",
                    );
                    let rows = [
                        (
                            "AmericasM files",
                            if removed_asi {
                                "Removed"
                            } else {
                                "Already gone"
                            }
                            .to_owned(),
                            COL_TEXT_PRIMARY,
                        ),
                        (
                            "Multiplayer settings",
                            if purged_data_mp {
                                "Deleted"
                            } else {
                                "Kept in the data-mp folder"
                            }
                            .to_owned(),
                            COL_TEXT_PRIMARY,
                        ),
                        ("Shortcuts", "Removed".to_owned(), COL_TEXT_PRIMARY),
                        ("Singleplayer saves", "Untouched".to_owned(), COL_STATUS_OK),
                    ];
                    self.paint_detail_rows(hdc, pad, top + self.s(100), cw, &rows);
                }
                Some(WizardOutcome::Failed { message }) => {
                    let fe = friendly_error(&message);
                    draw_text(
                        hdc,
                        self.fonts.icon_large,
                        COL_STATUS_DANGER,
                        ICON_ERROR,
                        icon_r,
                        center,
                    );
                    draw_text(
                        hdc,
                        self.fonts.title,
                        COL_TEXT_PRIMARY,
                        fe.title,
                        mk_rect(text_x, top + self.s(22), text_w, self.s(32)),
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    draw_text(
                        hdc,
                        self.fonts.body,
                        COL_TEXT_SECONDARY,
                        fe.hint,
                        mk_rect(text_x, top + self.s(56), text_w, self.s(40)),
                        DT_LEFT | DT_WORDBREAK,
                    );

                    let box_top = top + self.s(112);
                    let box_h = (bottom - self.s(18) - box_top).min(self.s(200));
                    let details = mk_rect(pad, box_top, cw, box_h);
                    draw_flat_box(hdc, &details, COL_BG_INSET, COL_BORDER);
                    draw_text(
                        hdc,
                        self.fonts.micro,
                        COL_TEXT_MUTED,
                        "DETAILS",
                        mk_rect(
                            details.left + self.s(14),
                            details.top + self.s(12),
                            self.s(120),
                            self.s(14),
                        ),
                        DT_LEFT | DT_SINGLELINE,
                    );
                    let copy_label = if self.details_copied {
                        "Copied"
                    } else {
                        "Copy details"
                    };
                    let bw = button_width(hdc, &self.fonts, copy_label, BtnKind::Ghost, self.dpi);
                    let copy_r = mk_rect(
                        details.right - self.s(8) - bw,
                        details.top + self.s(6),
                        bw,
                        self.s(28),
                    );
                    self.button(
                        hdc,
                        ControlId::BtnCopyDetails,
                        copy_r,
                        copy_label,
                        BtnKind::Ghost,
                        true,
                    );
                    draw_text(
                        hdc,
                        self.fonts.mono,
                        COL_TEXT_SECONDARY,
                        &message,
                        mk_rect(
                            details.left + self.s(14),
                            details.top + self.s(40),
                            cw - self.s(28),
                            box_h - self.s(50),
                        ),
                        DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS,
                    );
                }
                None => {}
            }
        }
    }

    unsafe fn paint_footer(
        &mut self,
        hdc: *mut core::ffi::c_void,
        w: i32,
        foot_top: i32,
        foot_h: i32,
    ) {
        let can = self.wizard.validation.can_proceed();
        let existing = matches!(self.wizard.mode, WizardMode::ExistingInstall { .. });
        let needs_attention = matches!(
            self.wizard.validation,
            FolderValidation::NeedsAttention { .. }
        );
        let mut manage_link = false;
        let (buttons, note): (Vec<(ControlId, &str, BtnKind, bool)>, &str) = match self.wizard.page
        {
            WizardPage::Welcome | WizardPage::Options => {
                let primary = if !can {
                    (
                        ControlId::BtnPrimary,
                        "Choose folder…",
                        BtnKind::Primary,
                        true,
                    )
                } else if existing {
                    let kind = if self.wizard.action.is_uninstall() {
                        BtnKind::Danger
                    } else {
                        BtnKind::Primary
                    };
                    (
                        ControlId::BtnPrimary,
                        self.wizard.action.primary_verb(),
                        kind,
                        true,
                    )
                } else if needs_attention {
                    (
                        ControlId::BtnPrimary,
                        "Install anyway",
                        BtnKind::Primary,
                        true,
                    )
                } else {
                    (ControlId::BtnPrimary, "Install", BtnKind::Primary, true)
                };
                if existing {
                    (
                        vec![
                            primary,
                            (ControlId::BtnPlay, "Play", BtnKind::Secondary, true),
                            (ControlId::BtnClose, "Close", BtnKind::Secondary, true),
                        ],
                        "",
                    )
                } else {
                    (
                        vec![
                            primary,
                            (ControlId::BtnClose, "Cancel", BtnKind::Secondary, true),
                        ],
                        "Takes about a minute. Needs an internet connection.",
                    )
                }
            }
            WizardPage::InstallFolder => (
                vec![
                    (
                        ControlId::BtnPrimary,
                        "Use this folder",
                        BtnKind::Primary,
                        can,
                    ),
                    (ControlId::BtnBack, "Back", BtnKind::Secondary, true),
                ],
                "",
            ),
            WizardPage::Progress => (
                vec![(ControlId::BtnPrimary, "Working…", BtnKind::Secondary, false)],
                "Please keep this window open.",
            ),
            WizardPage::Complete => match self.wizard.outcome {
                Some(WizardOutcome::Installed { .. }) => {
                    manage_link = true;
                    (
                        vec![
                            (ControlId::BtnPrimary, "Play now", BtnKind::Primary, true),
                            (
                                ControlId::BtnOpenHub,
                                "Server browser",
                                BtnKind::Secondary,
                                true,
                            ),
                            (ControlId::BtnClose, "Close", BtnKind::Secondary, true),
                        ],
                        "",
                    )
                }
                Some(WizardOutcome::Failed { .. }) => (
                    vec![
                        (ControlId::BtnPrimary, "Try again", BtnKind::Primary, can),
                        (
                            ControlId::BtnChangeFolder,
                            "Change folder",
                            BtnKind::Secondary,
                            true,
                        ),
                        (ControlId::BtnClose, "Close", BtnKind::Secondary, true),
                    ],
                    "Your singleplayer saves were not changed.",
                ),
                _ => (
                    vec![(ControlId::BtnPrimary, "Close", BtnKind::Primary, true)],
                    "",
                ),
            },
        };

        let btn_h = self.s(36);
        let by = foot_top + (foot_h - btn_h) / 2;
        let mut right = w - self.s(WIZARD_PAD);
        unsafe {
            for (id, label, kind, enabled) in &buttons {
                let bw = button_width(hdc, &self.fonts, label, *kind, self.dpi);
                let r = mk_rect(right - bw, by, bw, btn_h);
                self.button(hdc, *id, r, label, *kind, *enabled);
                right -= bw + self.s(10);
            }
            let pad = self.s(WIZARD_PAD);
            if manage_link {
                let label = "Repair or uninstall";
                let bw = button_width(hdc, &self.fonts, label, BtnKind::Ghost, self.dpi);
                self.button(
                    hdc,
                    ControlId::BtnManage,
                    mk_rect(pad - self.s(12), by, bw, btn_h),
                    label,
                    BtnKind::Ghost,
                    true,
                );
            } else if !note.is_empty() {
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_MUTED,
                    note,
                    mk_rect(pad, foot_top, (right - pad).max(0), foot_h),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
        }
    }
}

/// Opens Setup: one click installs into the detected game folder; an existing install offers
/// Update, Repair and Uninstall.
pub fn run_setup_wizard(
    target: Option<PathBuf>,
    pubkey_override: Option<String>,
    force: bool,
) -> Result<()> {
    // A folder named with `--target` comes first, shown as it is even when no game is there,
    // so Setup never quietly works on another folder. Then Setup started from a game folder (or
    // its bin\) works on that folder, so a player with two installs manages the one they opened
    // Setup from. Otherwise: the remembered folder.
    let own_folder = std::env::current_exe()
        .ok()
        .and_then(|exe| program::own_install_folder(&exe));
    let remembered = default_saved_path_file()
        .as_deref()
        .and_then(load_saved_install_path);
    let detected = auto_detect_install_dirs();
    let wizard = WizardState::new(target.or(own_folder).or(remembered), detected);
    run_setup_wizard_with(wizard, pubkey_override, force)
}

/// Uninstall from Installed apps: Setup opens on `target_dir` with Uninstall chosen, so the
/// player sees what goes and confirms. A folder where AmericasM is no longer installed only
/// loses its Installed apps entry.
pub fn run_uninstall_wizard(target_dir: PathBuf) -> Result<()> {
    let installed = inspect_install(&target_dir, None)
        .map(|s| s.installed)
        .unwrap_or(false);
    if !installed {
        let _ = program::remove_registry_entries(&target_dir);
        remove_user_shortcuts(&target_dir);
        let leftovers = program::remove_program_files(&target_dir);
        let _ = program::remove_after_exit(&leftovers);
        show_info_box(
            "AmericasM",
            &format!(
                "AmericasM is not installed in {}.

It was removed from Installed apps.",
                target_dir.display()
            ),
        );
        return Ok(());
    }
    let mut wizard = WizardState::new(Some(target_dir), Vec::new());
    wizard.select_action(WizardAction::Uninstall);
    run_setup_wizard_with(wizard, None, false)
}

fn run_setup_wizard_with(
    wizard: WizardState,
    pubkey_override: Option<String>,
    force: bool,
) -> Result<()> {
    let (launch_target, open_hub_target) =
        run_wizard_window(wizard, pubkey_override.clone(), force)?;
    if let Some(target_dir) = open_hub_target {
        return run_quick_play_hub(Some(target_dir));
    }
    if let Some((target_dir, just_updated)) = launch_target {
        // Same path as the Play shortcut (visible progress and errors), without a second update
        // check right after Setup installed or updated.
        return run_launch_splash(Some(target_dir), pubkey_override, None, !just_updated);
    }
    Ok(())
}

fn run_wizard_window(
    wizard: WizardState,
    pubkey_override: Option<String>,
    force_install: bool,
) -> Result<(Option<(PathBuf, bool)>, Option<PathBuf>)> {
    let candidate_tags = wizard
        .detected_candidates
        .iter()
        .map(|p| {
            if inspect_install(p, None)
                .map(|s| s.installed)
                .unwrap_or(false)
            {
                "AmericasM installed"
            } else if americasm_installer::host::detect_host(p).is_some() {
                "Game found"
            } else {
                "Possible game"
            }
        })
        .collect();

    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide("AmericasMSetupWizardWnd");
        let icon_big = load_app_icon(hinstance, 32);
        let icon_small = load_app_icon(hinstance, 16);
        let cursor = LoadCursorW(null_mut(), IDC_ARROW);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0x0003, // CS_HREDRAW | CS_VREDRAW
            lpfnWndProc: Some(wizard_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon_big,
            hCursor: cursor,
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon_small,
        };
        RegisterClassExW(&wc);

        let sys_dpi = GetDpiForSystem().max(96);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let (win_w, win_h) = outer_window_size(WIZARD_CLIENT_W, WIZARD_CLIENT_H, style, sys_dpi);
        let (x, y) = centered_origin(win_w, win_h);

        let state = Box::new(WizardWindowState {
            hwnd: null_mut(),
            edit_hwnd: null_mut(),
            edit_bg_brush: CreateSolidBrush(COL_BG_INSET),
            icon_small: load_app_icon(hinstance, scale(28, sys_dpi)),
            dpi: sys_dpi,
            fonts: FontSet::create(sys_dpi),
            wizard,
            pubkey_override,
            force_install,
            display_progress: 0.0,
            hits: Vec::new(),
            hovered: None,
            pressed: None,
            focus: None,
            focus_visible: false,
            tracking_mouse: false,
            suppress_edit_change: false,
            launch_after_close: false,
            launch_just_updated: false,
            open_hub_after_close: false,
            candidate_tags,
            details_copied: false,
            shortcut_summary: String::new(),
        });
        let state_ptr = Box::into_raw(state);

        let title = to_wide("AmericasM Setup");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinstance,
            state_ptr.cast(),
        );
        if hwnd.is_null() {
            let st = Box::from_raw(state_ptr);
            DeleteObject(st.edit_bg_brush);
            anyhow::bail!("failed to create AmericasM Setup window");
        }

        apply_dark_titlebar(hwnd);
        if !icon_big.is_null() {
            SendMessageW(hwnd, WM_SETICON, 1, icon_big as LPARAM);
        }
        if !icon_small.is_null() {
            SendMessageW(hwnd, WM_SETICON, 0, icon_small as LPARAM);
        }
        ShowWindow(hwnd, SW_SHOW);

        run_window_loop(hwnd, null_mut());

        let final_state = Box::from_raw(state_ptr);
        DeleteObject(final_state.edit_bg_brush);
        let launch_dir = final_state.launch_after_close.then(|| {
            (
                final_state.wizard.target_dir.clone(),
                final_state.launch_just_updated,
            )
        });
        let hub_dir = final_state
            .open_hub_after_close
            .then(|| final_state.wizard.target_dir.clone());
        Ok((launch_dir, hub_dir))
    }
}

unsafe extern "system" fn wizard_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = lparam as *const windows_sys::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
            if !cs.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WizardWindowState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let st = &mut *ptr;

        match msg {
            WM_CREATE => {
                st.hwnd = hwnd;
                let dpi = GetDpiForWindow(hwnd).max(96);
                if dpi != st.dpi {
                    st.set_dpi(dpi);
                    fit_window_to_dpi(
                        hwnd,
                        WIZARD_CLIENT_W,
                        WIZARD_CLIENT_H,
                        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                        dpi,
                    );
                }
                let edit_cls = to_wide("EDIT");
                let init_text = to_wide_path(&st.wizard.target_dir);
                let hinst = GetModuleHandleW(null());
                st.suppress_edit_change = true;
                st.edit_hwnd = CreateWindowExW(
                    0,
                    edit_cls.as_ptr(),
                    init_text.as_ptr(),
                    WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL,
                    0,
                    0,
                    100,
                    24,
                    hwnd,
                    EDIT_PATH_ID as usize as HMENU,
                    hinst,
                    null(),
                );
                st.suppress_edit_change = false;
                if !st.edit_hwnd.is_null() {
                    SendMessageW(st.edit_hwnd, WM_SETFONT, st.fonts.mono as WPARAM, 1);
                    let cue = to_wide("Paste or type the folder path");
                    SendMessageW(st.edit_hwnd, EM_SETCUEBANNER, 1, cue.as_ptr() as LPARAM);
                }
                st.sync_edit();
                0
            }
            WM_DPICHANGED => {
                let dpi = (((wparam >> 16) & 0xFFFF) as u32).max(96);
                st.set_dpi(dpi);
                apply_suggested_rect(hwnd, lparam);
                st.sync_edit();
                st.invalidate();
                0
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &raw mut ps);
                let mut client: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &raw mut client);
                let w = (client.right - client.left).max(1);
                let h = (client.bottom - client.top).max(1);

                // Double-buffered paint: no flicker.
                let mem_dc = CreateCompatibleDC(hdc);
                let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
                let old_bmp = SelectObject(mem_dc, mem_bmp);
                st.paint(mem_dc, client);
                BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
                SelectObject(mem_dc, old_bmp);
                DeleteObject(mem_bmp);
                DeleteDC(mem_dc);
                EndPaint(hwnd, &ps);
                0
            }
            WM_CTLCOLOREDIT => {
                let hdc = wparam as *mut core::ffi::c_void;
                SetTextColor(hdc, COL_TEXT_PRIMARY);
                SetBkColor(hdc, COL_BG_INSET);
                st.edit_bg_brush as LRESULT
            }
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as i32;
                let code = ((wparam >> 16) & 0xFFFF) as u32;
                if id == EDIT_PATH_ID && !st.edit_hwnd.is_null() && lparam as HWND == st.edit_hwnd {
                    match code {
                        EN_CHANGE if !st.suppress_edit_change => {
                            let txt = st.read_edit_text();
                            st.wizard.set_target_dir(PathBuf::from(txt.trim()));
                            st.invalidate();
                        }
                        EN_SETFOCUS => {
                            st.focus = Some(ControlId::EditPath);
                            st.invalidate();
                        }
                        EN_KILLFOCUS => st.invalidate(),
                        _ => {}
                    }
                }
                0
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_point(lparam);
                if !st.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&raw mut tme);
                    st.tracking_mouse = true;
                }
                let hit = st.hit_test(x, y);
                if hit != st.hovered {
                    st.hovered = hit;
                    st.invalidate();
                }
                0
            }
            WM_MOUSELEAVE => {
                st.tracking_mouse = false;
                if st.hovered.is_some() {
                    st.hovered = None;
                    st.invalidate();
                }
                0
            }
            WM_SETCURSOR => {
                if (lparam & 0xFFFF) as u32 == HTCLIENT {
                    let cur_id = if st.hovered.is_some_and(ControlId::shows_hand) {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    };
                    SetCursor(LoadCursorW(null_mut(), cur_id));
                    return 1;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_point(lparam);
                st.focus_visible = false;
                let hit = st.hit_test(x, y);
                if hit != Some(ControlId::EditPath) {
                    SetFocus(hwnd);
                }
                if hit.is_some() {
                    SetCapture(hwnd);
                    st.pressed = hit;
                }
                st.invalidate();
                0
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lparam);
                let pressed = st.pressed.take();
                ReleaseCapture();
                if let Some(pid) = pressed {
                    if st.hit_test(x, y) == Some(pid) {
                        st.focus = Some(pid);
                        st.handle_click(pid);
                    } else {
                        st.invalidate();
                    }
                }
                0
            }
            WM_KEYDOWN => {
                let vk = wparam as u16;
                match vk {
                    VK_TAB => {
                        st.move_focus(GetKeyState(i32::from(VK_SHIFT)) < 0);
                        0
                    }
                    VK_RETURN => {
                        match st.focus {
                            Some(id) if st.focus_visible && id != ControlId::EditPath => {
                                st.handle_click(id);
                            }
                            _ => st.primary_action(),
                        }
                        0
                    }
                    VK_SPACE => {
                        if let Some(id) = st.focus
                            && st.focus_visible
                            && id != ControlId::EditPath
                        {
                            st.handle_click(id);
                        }
                        0
                    }
                    VK_ESCAPE => {
                        st.escape();
                        0
                    }
                    _ => DefWindowProcW(hwnd, msg, wparam, lparam),
                }
            }
            WM_CHAR => 0,
            WM_TIMER => {
                if wparam == TIMER_SMOOTH_PROGRESS && st.wizard.operation_running {
                    let target = st.wizard.progress_pct as f32;
                    if (target - st.display_progress).abs() > 0.4 {
                        st.display_progress += (target - st.display_progress) * 0.2;
                        st.invalidate();
                    }
                }
                0
            }
            WM_APP_WORKER_EVENT => {
                let ev = Box::from_raw(lparam as *mut WizardWorkerEvent);
                match *ev {
                    WizardWorkerEvent::Progress(pct, text) => {
                        st.wizard.push_progress(pct, text);
                        st.invalidate();
                    }
                    WizardWorkerEvent::Done(outcome) => {
                        KillTimer(hwnd, TIMER_SMOOTH_PROGRESS);
                        st.display_progress = 100.0;
                        st.wizard.finish(outcome);
                        st.shortcut_summary = shortcut_summary(&st.wizard.target_dir);
                        st.after_page_change();
                    }
                }
                0
            }
            WM_CLOSE => {
                st.close();
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// -----------------------------------------------------------------------------
// Launcher splash: update check, then a silent game start with visible progress and errors
// -----------------------------------------------------------------------------

/// Follows `game` until its first frame: sends its start step every time it changes, commits
/// `pending_recent` ONLY on confirmed `Open`/`Joined`, and reports `BootStatusUnknown` instead of
/// a misleading `Launched` if startup times out or cannot be confirmed.
fn watch_game_start(
    mut game: LaunchedGame,
    mut pending_recent: Option<launch_watch::PendingRecentConnection>,
    send: &dyn Fn(SplashWorkerEvent),
) {
    use launch_watch::{BootStep, LaunchLifecycleStage, NO_REPORT_GIVE_UP, WATCH_LIMIT};
    use std::time::{Duration, Instant};

    let begun = Instant::now();
    let mut step = BootStep::Starting;
    let mut step_since = begun;
    let mut shown: Option<(BootStep, Option<&'static str>)> = None;
    let read_step = |game: &LaunchedGame| {
        game.data_dir
            .as_deref()
            .and_then(|dir| launch_watch::read_boot_step(dir, game.started))
    };
    let read_stage = |game: &LaunchedGame| {
        game.data_dir
            .as_deref()
            .and_then(|dir| launch_watch::read_launch_stage(dir, game.started))
    };
    loop {
        if let Some(now) = read_step(&game)
            && now > step
        {
            step = now;
            step_since = Instant::now();
        }
        if let Some(stage) = read_stage(&game)
            && stage.confirms_launch_history()
        {
            if let Some(ref mut pending) = pending_recent {
                pending.observe_stage(stage);
            }
            send(SplashWorkerEvent::Watching(
                BootStep::Open.percent(),
                launch_watch::describe(BootStep::Open, Duration::ZERO).0,
                None,
            ));
            thread::sleep(Duration::from_millis(700));
            send(SplashWorkerEvent::Launched);
            return;
        }
        match game.child.try_wait() {
            Ok(Some(status)) => {
                // The last report can land just before the exit.
                if let Some(stage) = read_stage(&game)
                    && stage.confirms_launch_history()
                {
                    if let Some(ref mut pending) = pending_recent {
                        pending.observe_stage(stage);
                    }
                    send(SplashWorkerEvent::Launched);
                    return;
                }
                let tail = launch_watch::log_tail(&game.log_file, 12);
                send(SplashWorkerEvent::GameClosed(launch_watch::exit_report(
                    step,
                    status.code(),
                    &tail,
                )));
                return;
            }
            Ok(None) => {}
            Err(_) => {
                send(SplashWorkerEvent::BootStatusUnknown(
                    launch_watch::unknown_boot_status_report(step, begun.elapsed()),
                ));
                return;
            }
        }
        let elapsed = begun.elapsed();
        if (step == BootStep::Starting && elapsed >= NO_REPORT_GIVE_UP) || elapsed >= WATCH_LIMIT {
            let _ = LaunchLifecycleStage::UnknownBootStatus;
            send(SplashWorkerEvent::BootStatusUnknown(
                launch_watch::unknown_boot_status_report(step, elapsed),
            ));
            return;
        }
        let (text, note) = launch_watch::describe(step, step_since.elapsed());
        if shown != Some((step, note)) {
            send(SplashWorkerEvent::Watching(step.percent(), text, note));
            shown = Some((step, note));
        }
        thread::sleep(Duration::from_millis(250));
    }
}

const SPLASH_CLIENT_W: i32 = 500;
const SPLASH_CLIENT_H: i32 = 204;

enum SplashWorkerEvent {
    Progress(u8, String),
    /// The game runs: its start step in words, and a note on why it can take a while.
    Watching(u8, String, Option<&'static str>),
    Launched,
    Failed(String),
    /// The game exited before its first frame ([`launch_watch::exit_report`]).
    GameClosed(String),
    /// The game was already running and was brought to the front (actionable, not a new join).
    AlreadyRunning,
    /// Boot confirmation timed out or could not be observed (actionable, not misleading green).
    BootStatusUnknown(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SplashControl {
    Retry,
    OpenSetup,
    Close,
    CopyDetails,
}

struct PendingSplashWatch {
    game: Option<LaunchedGame>,
    pending_recent: Option<launch_watch::PendingRecentConnection>,
}

struct SplashState {
    hwnd: HWND,
    icon: HICON,
    dpi: u32,
    fonts: FontSet,
    target_dir: PathBuf,
    pubkey_override: Option<String>,
    connect_target: Option<ConnectTarget>,
    check_updates: bool,
    target_pct: u8,
    display_pct: f32,
    status: String,
    /// Shown under the bar while the game starts slowly.
    note: Option<&'static str>,
    /// The game runs and the window follows its start.
    watching: bool,
    /// Optional pre-spawned game and/or deferred recent-server commit passed from Quick Play.
    pending_watch: Option<PendingSplashWatch>,
    error_message: Option<String>,
    /// The error is a game that closed while starting.
    game_closed: bool,
    details_copied: bool,
    hits: Vec<(SplashControl, RECT)>,
    hovered: Option<SplashControl>,
    pressed: Option<SplashControl>,
    focus: Option<SplashControl>,
    focus_visible: bool,
    tracking_mouse: bool,
}

impl SplashState {
    fn s(&self, px: i32) -> i32 {
        scale(px, self.dpi)
    }

    fn invalidate(&self) {
        if !self.hwnd.is_null() {
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<SplashControl> {
        self.hits
            .iter()
            .rev()
            .find(|(_, r)| pt_in_rect(r, x, y))
            .map(|(id, _)| *id)
    }

    fn set_dpi(&mut self, dpi: u32) {
        if dpi != self.dpi {
            self.dpi = dpi;
            self.fonts = FontSet::create(dpi);
        }
    }

    /// Checks for updates (when enabled, or installs when nothing is installed yet), then starts
    /// the game. Also used by "Try again".
    fn start_worker(&mut self) {
        self.error_message = None;
        self.game_closed = false;
        self.note = None;
        self.watching = false;
        self.details_copied = false;
        self.hits.clear();
        self.hovered = None;
        self.pressed = None;
        self.focus = None;
        self.target_pct = 6;
        self.display_pct = 2.0;
        self.status = "Getting ready...".to_owned();
        self.invalidate();

        let hwnd_raw = self.hwnd as usize;
        let target_dir = self.target_dir.clone();
        let pubkey_override = self.pubkey_override.clone();
        let connect_target = self.connect_target.clone();
        let check_updates = self.check_updates;
        let (pending_game, pending_recent) = match self.pending_watch.take() {
            Some(mut pw) => {
                let game = pw.game.take();
                let recent = pw.pending_recent.clone();
                if pw.pending_recent.is_some() {
                    self.pending_watch = Some(PendingSplashWatch {
                        game: None,
                        pending_recent: pw.pending_recent,
                    });
                }
                (game, recent)
            }
            None => (None, None),
        };
        thread::spawn(move || {
            let send = |ev: SplashWorkerEvent| {
                let boxed = Box::into_raw(Box::new(ev));
                unsafe {
                    if PostMessageW(hwnd_raw as HWND, WM_APP_WORKER_EVENT, 0, boxed as LPARAM) == 0
                    {
                        drop(Box::from_raw(boxed));
                    }
                }
            };

            if let Some(game) = pending_game {
                watch_game_start(game, pending_recent, &send);
                return;
            }

            if let Err(err) = americasm_installer::ensure_update_recovered_for(&target_dir, "launch")
            {
                send(SplashWorkerEvent::Failed(err.to_string()));
                return;
            }
            let _ = cleanup_stale_old_files(&target_dir);
            let eff = resolve_effective_launch_settings(&target_dir, connect_target.is_some());
            let pubkey_res = resolve_release_pubkey(pubkey_override.as_deref());
            let signed_state = pubkey_res
                .as_ref()
                .ok()
                .and_then(|pk| inspect_signed_install_state(&target_dir, pk).ok());
            let installed_verified =
                matches!(signed_state, Some(SignedInstallState::Current { .. }));
            let installed_for_offline = installed_verified
                || (americasm_installer::unverified_launch_allowed()
                    && inspect_install(&target_dir, None)
                        .map(|s| s.installed)
                        .unwrap_or(false));
            let needs_repair = matches!(signed_state, Some(SignedInstallState::Repairable { .. }));
            let mut updated = false;
            if !installed_for_offline || (check_updates && eff.auto_update_on_launch) {
                send(SplashWorkerEvent::Progress(
                    12,
                    if installed_verified {
                        "Checking for updates..."
                    } else if needs_repair {
                        "Repairing installed files..."
                    } else {
                        "Downloading AmericasM..."
                    }
                    .to_owned(),
                ));
                let res = pubkey_res
                    .map_err(|e| (false, format!("Invalid Ed25519 release public key: {e}")))
                    .and_then(|pubkey| {
                        perform_signed_github_update_with_progress(
                            &target_dir,
                            &pubkey,
                            None,
                            !installed_for_offline,
                            |pct, msg| {
                                let mapped = 12 + ((u16::from(pct) * 70) / 100) as u8;
                                send(SplashWorkerEvent::Progress(mapped, msg.to_owned()));
                            },
                        )
                        .map(|report| report.is_some())
                        .map_err(|e| {
                            let applying =
                                matches!(e, americasm_installer::InstallerError::UpdateApply(_));
                            (applying, e.to_string())
                        })
                    });
                updated = matches!(res, Ok(true));
                if let Err((applying, err)) = res {
                    if target_dir
                        .join(americasm_installer::UPDATE_JOURNAL_FILENAME)
                        .exists()
                    {
                        send(SplashWorkerEvent::Failed(err));
                        return;
                    }
                    if installed_for_offline && !applying {
                        // Offline or the download server is down: nothing was changed, and the
                        // installed version is checked again before it starts.
                        send(SplashWorkerEvent::Progress(
                            84,
                            "Couldn't check for updates. Starting your installed version..."
                                .to_owned(),
                        ));
                    } else if installed_for_offline {
                        // The download was fine but installing it failed. The update undoes
                        // itself; the check before the start shows whether the installed
                        // version is whole again.
                        send(SplashWorkerEvent::Progress(
                            84,
                            "The update could not be installed. Checking your installed version..."
                                .to_owned(),
                        ));
                    } else {
                        send(SplashWorkerEvent::Failed(err));
                        return;
                    }
                }
            }

            // The first start of a new version (an older updater may have installed it) moves
            // the folder to AmericasM.exe and removes files of earlier versions; an update also
            // refreshes the record of installed files and the Installed apps entry.
            let tidy = program::tidy_install(&target_dir, updated);
            if (tidy.program_exe_created || updated)
                && let Some(exe) = &tidy.program_exe
            {
                program::register_program(&target_dir, exe);
            }
            if tidy.program_exe_created {
                let _ = refresh_own_shortcuts(&target_dir);
            }

            send(SplashWorkerEvent::Progress(
                90,
                "Starting the game...".to_owned(),
            ));
            match spawn_game_silent_with_server(
                hwnd_raw as HWND,
                &target_dir,
                connect_target.as_ref(),
            ) {
                Ok(game) => watch_game_start(game, pending_recent, &send),
                Err(err) if err.downcast_ref::<GameAlreadyRunning>().is_some() => {
                    send(SplashWorkerEvent::AlreadyRunning);
                }
                Err(err) => {
                    send(SplashWorkerEvent::Failed(format!("{err:#}")));
                }
            }
        });
    }

    fn click(&mut self, id: SplashControl) {
        match id {
            SplashControl::Retry => self.start_worker(),
            SplashControl::OpenSetup => {
                if open_setup_window() {
                    unsafe { DestroyWindow(self.hwnd) };
                }
            }
            SplashControl::Close => unsafe {
                DestroyWindow(self.hwnd);
            },
            SplashControl::CopyDetails => {
                if let Some(err) = &self.error_message {
                    let text = format!(
                        "AmericasM {}\nFolder: {}\n{}",
                        env!("CARGO_PKG_VERSION"),
                        self.target_dir.display(),
                        err
                    );
                    self.details_copied = copy_text_to_clipboard(self.hwnd, &text);
                    self.invalidate();
                }
            }
        }
    }

    fn move_focus(&mut self, backwards: bool) {
        let order: Vec<SplashControl> = self.hits.iter().map(|(id, _)| *id).collect();
        if order.is_empty() {
            return;
        }
        let n = order.len();
        let next = match self.focus.and_then(|f| order.iter().position(|x| *x == f)) {
            Some(i) if backwards => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if backwards => n - 1,
            None => 0,
        };
        self.focus = Some(order[next]);
        self.focus_visible = true;
        self.invalidate();
    }

    unsafe fn button(
        &mut self,
        hdc: *mut core::ffi::c_void,
        id: SplashControl,
        r: RECT,
        label: &str,
        kind: BtnKind,
    ) {
        let st = BtnState {
            hovered: self.hovered == Some(id),
            pressed: self.pressed == Some(id),
            focused: self.focus_visible && self.focus == Some(id),
            disabled: false,
            ..Default::default()
        };
        unsafe { paint_button(hdc, &self.fonts, self.dpi, &r, label, kind, st) };
        self.hits.push((id, r));
    }

    unsafe fn paint(&mut self, hdc: *mut core::ffi::c_void, w: i32, h: i32) {
        self.hits.clear();
        let pad = self.s(24);
        let failed = self.error_message.is_some();
        unsafe {
            draw_flat_box(hdc, &mk_rect(0, 0, w, h), COL_BG_TOPBAR, COL_BORDER);
            fill_solid(
                hdc,
                &mk_rect(1, 1, w - 2, self.s(3)),
                if failed {
                    COL_STATUS_DANGER
                } else {
                    COL_ACCENT_PLAY
                },
            );
            // Keep the full width for recovery actions and multi-line notices.
            let w = if !failed && self.note.is_none() && !self.watching {
                let edge = w - self.s(172);
                if cover::draw(hdc, mk_rect(edge, 1, w - edge - 1, h - 2)) {
                    edge
                } else {
                    w
                }
            } else {
                w
            };
            draw_brand_mark(hdc, self.icon, pad, self.s(24), self.s(32));
            let text_x = pad + self.s(44);
            draw_text(
                hdc,
                self.fonts.title,
                COL_TEXT_PRIMARY,
                "AmericasM",
                mk_rect(text_x, self.s(18), w - text_x - pad, self.s(28)),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            let subtitle = match &self.connect_target {
                Some(t) => format!("Joining {}", t.to_server_addr()),
                None => "Starting multiplayer".to_owned(),
            };
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_SECONDARY,
                &subtitle,
                mk_rect(text_x, self.s(44), w - text_x - pad, self.s(18)),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            if let Some(err) = self.error_message.clone() {
                let fe = if self.game_closed {
                    FriendlyError {
                        title: "The game closed while starting",
                        hint: "It closed before its window opened. Try again. If it keeps happening, press Copy details and share the text when you ask for help.",
                    }
                } else {
                    friendly_error(&err)
                };
                draw_text(
                    hdc,
                    self.fonts.body_bold,
                    COL_STATUS_DANGER,
                    fe.title,
                    mk_rect(pad, self.s(80), w - pad * 2, self.s(22)),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_SECONDARY,
                    fe.hint,
                    mk_rect(pad, self.s(104), w - pad * 2, self.s(34)),
                    DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS,
                );
                let btn_h = self.s(32);
                let by = h - self.s(20) - btn_h;
                let mut right = w - pad;
                for (id, label, kind) in [
                    (SplashControl::Retry, "Try again", BtnKind::Primary),
                    (SplashControl::OpenSetup, "Open Setup", BtnKind::Secondary),
                    (SplashControl::Close, "Close", BtnKind::Secondary),
                ] {
                    let bw = button_width(hdc, &self.fonts, label, kind, self.dpi);
                    self.button(hdc, id, mk_rect(right - bw, by, bw, btn_h), label, kind);
                    right -= bw + self.s(10);
                }
                let copy_label = if self.details_copied {
                    "Copied"
                } else {
                    "Copy details"
                };
                let bw = button_width(hdc, &self.fonts, copy_label, BtnKind::Ghost, self.dpi);
                self.button(
                    hdc,
                    SplashControl::CopyDetails,
                    mk_rect(pad - self.s(12), by, bw, btn_h),
                    copy_label,
                    BtnKind::Ghost,
                );
            } else {
                draw_text(
                    hdc,
                    self.fonts.body,
                    COL_TEXT_SECONDARY,
                    &self.status,
                    mk_rect(pad, self.s(94), w - pad * 2, self.s(22)),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                let bar = mk_rect(pad, self.s(126), w - pad * 2, self.s(6));
                draw_flat_box(hdc, &bar, COL_BG_INSET, COL_BORDER);
                let pct = self.display_pct.round().clamp(0.0, 100.0) as i32;
                let fill_w = ((bar.right - bar.left - 2) * pct) / 100;
                if fill_w > 0 {
                    fill_solid(
                        hdc,
                        &mk_rect(bar.left + 1, bar.top + 1, fill_w, bar.bottom - bar.top - 2),
                        COL_ACCENT_PLAY,
                    );
                }
                // While the game starts, Close leaves it running and closes this window.
                let mut note_right = w - pad;
                if self.watching {
                    let btn_h = self.s(32);
                    let bw = button_width(hdc, &self.fonts, "Close", BtnKind::Ghost, self.dpi);
                    let r = mk_rect(w - pad - bw + self.s(12), h - self.s(16) - btn_h, bw, btn_h);
                    self.button(hdc, SplashControl::Close, r, "Close", BtnKind::Ghost);
                    note_right = r.left - self.s(8);
                }
                if let Some(note) = self.note {
                    draw_text(
                        hdc,
                        self.fonts.small,
                        COL_TEXT_SECONDARY,
                        note,
                        mk_rect(pad, self.s(144), (note_right - pad).max(0), self.s(36)),
                        DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS,
                    );
                }
            }
        }
    }
}

/// Play shortcut: checks for signed updates (when enabled), then starts the game with
/// multiplayer settings kept apart from singleplayer, showing progress and any error.
pub fn run_silent_launcher_splash(
    target_override: Option<PathBuf>,
    pubkey_override: Option<String>,
) -> Result<()> {
    run_launch_splash(target_override, pubkey_override, None, true)
}

/// Same as [`run_silent_launcher_splash`], joining the validated `americasm://connect/` server.
pub fn run_silent_launcher_splash_with_server(
    target_override: Option<PathBuf>,
    pubkey_override: Option<String>,
    connect_target: Option<ConnectTarget>,
) -> Result<()> {
    run_launch_splash(target_override, pubkey_override, connect_target, true)
}

fn run_launch_splash(
    target_override: Option<PathBuf>,
    pubkey_override: Option<String>,
    connect_target: Option<ConnectTarget>,
    check_updates: bool,
) -> Result<()> {
    run_splash_window(
        target_override,
        pubkey_override,
        connect_target,
        check_updates,
        None,
    )
}

/// Runs the unified launch preflight + watch splash for Quick Play (F06/F07).
fn run_quick_play_launch_splash(
    target_dir: PathBuf,
    connect_target: Option<ConnectTarget>,
    pending_recent: Option<launch_watch::PendingRecentConnection>,
) -> Result<()> {
    let pending_watch = pending_recent.map(|pr| PendingSplashWatch {
        game: None,
        pending_recent: Some(pr),
    });
    run_splash_window(Some(target_dir), None, connect_target, true, pending_watch)
}

fn run_splash_window(
    target_override: Option<PathBuf>,
    pubkey_override: Option<String>,
    connect_target: Option<ConnectTarget>,
    check_updates: bool,
    pending_watch: Option<PendingSplashWatch>,
) -> Result<()> {
    set_launch_pubkey_override(pubkey_override.as_deref());
    // A second Play (a double-click on the shortcut) shows the launcher that is already open
    // instead of starting the game twice.
    let class = to_wide("AmericasMLaunchSplashWnd");
    let open =
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(class.as_ptr(), null()) };
    if !open.is_null() && !pending_watch.as_ref().is_some_and(|pw| pw.game.is_some()) {
        bring_to_front(open);
        return Ok(());
    }
    // No game folder to start: Setup finds the game or installs AmericasM, instead of a launcher
    // that closes without a word.
    let target_dir = match resolve_launch_target(target_override) {
        Ok(dir) => dir,
        Err(err) => {
            if open_setup_window() {
                return Ok(());
            }
            return Err(err);
        }
    };

    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide("AmericasMLaunchSplashWnd");
        let icon_big = load_app_icon(hinstance, 32);
        let icon_small = load_app_icon(hinstance, 16);
        let cursor = LoadCursorW(null_mut(), IDC_ARROW);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0x0003,
            lpfnWndProc: Some(splash_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon_big,
            hCursor: cursor,
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon_small,
        };
        RegisterClassExW(&wc);

        let sys_dpi = GetDpiForSystem().max(96);
        let (win_w, win_h) = outer_window_size(SPLASH_CLIENT_W, SPLASH_CLIENT_H, WS_POPUP, sys_dpi);
        let (x, y) = centered_origin(win_w, win_h);

        let state = Box::new(SplashState {
            hwnd: null_mut(),
            icon: load_app_icon(hinstance, scale(32, sys_dpi)),
            dpi: sys_dpi,
            fonts: FontSet::create(sys_dpi),
            target_dir,
            pubkey_override,
            connect_target,
            check_updates,
            target_pct: 6,
            display_pct: 2.0,
            status: "Getting ready...".to_owned(),
            note: None,
            watching: false,
            pending_watch,
            error_message: None,
            game_closed: false,
            details_copied: false,
            hits: Vec::new(),
            hovered: None,
            pressed: None,
            focus: None,
            focus_visible: false,
            tracking_mouse: false,
        });
        let state_ptr = Box::into_raw(state);

        let title = to_wide("AmericasM");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinstance,
            state_ptr.cast(),
        );
        if hwnd.is_null() {
            drop(Box::from_raw(state_ptr));
            anyhow::bail!("failed to create AmericasM launcher window");
        }
        if !icon_big.is_null() {
            SendMessageW(hwnd, WM_SETICON, 1, icon_big as LPARAM);
        }
        if !icon_small.is_null() {
            SendMessageW(hwnd, WM_SETICON, 0, icon_small as LPARAM);
        }
        ShowWindow(hwnd, SW_SHOW);
        SetTimer(hwnd, TIMER_SMOOTH_PROGRESS, 30, None);
        (*state_ptr).start_worker();

        run_window_loop(hwnd, null_mut());

        drop(Box::from_raw(state_ptr));
        Ok(())
    }
}

fn resolve_launch_target(target_override: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(dir) = target_override {
        return Ok(dir);
    }
    if let Some(layout) = AppDataLayout::resolve()
        && let Ok(cfg) = read_appdata_launcher_config(&layout)
        && let Some(dir) = cfg.target_runtime_dir
        && dir.is_dir()
    {
        return Ok(dir);
    }
    if let Some(saved) = default_saved_path_file()
        .as_deref()
        .and_then(load_saved_install_path)
    {
        return Ok(saved);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        return Ok(parent.to_path_buf());
    }
    anyhow::bail!("could not find the game folder: open AmericasM Setup to install or pick it")
}

unsafe extern "system" fn splash_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = lparam as *const windows_sys::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
            if !cs.is_null() {
                let ptr = (*cs).lpCreateParams as *mut SplashState;
                if !ptr.is_null() {
                    (*ptr).hwnd = hwnd;
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SplashState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let st = &mut *ptr;

        match msg {
            WM_CREATE => {
                st.hwnd = hwnd;
                let dpi = GetDpiForWindow(hwnd).max(96);
                if dpi != st.dpi {
                    st.set_dpi(dpi);
                    fit_window_to_dpi(hwnd, SPLASH_CLIENT_W, SPLASH_CLIENT_H, WS_POPUP, dpi);
                }
                0
            }
            WM_DPICHANGED => {
                st.set_dpi((((wparam >> 16) & 0xFFFF) as u32).max(96));
                apply_suggested_rect(hwnd, lparam);
                st.invalidate();
                0
            }
            WM_NCHITTEST => {
                // The window has no title bar: drag it from anywhere that isn't a button.
                let hit = DefWindowProcW(hwnd, msg, wparam, lparam);
                if hit == HTCLIENT as LRESULT {
                    let (sx, sy) = lparam_point(lparam);
                    let mut pt = POINT { x: sx, y: sy };
                    ScreenToClient(hwnd, &raw mut pt);
                    if st.hit_test(pt.x, pt.y).is_none() {
                        return HTCAPTION as LRESULT;
                    }
                }
                hit
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &raw mut ps);
                let mut client: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &raw mut client);
                let w = (client.right - client.left).max(1);
                let h = (client.bottom - client.top).max(1);
                let mem_dc = CreateCompatibleDC(hdc);
                let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
                let old_bmp = SelectObject(mem_dc, mem_bmp);
                st.paint(mem_dc, w, h);
                BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
                SelectObject(mem_dc, old_bmp);
                DeleteObject(mem_bmp);
                DeleteDC(mem_dc);
                EndPaint(hwnd, &ps);
                0
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_point(lparam);
                if !st.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&raw mut tme);
                    st.tracking_mouse = true;
                }
                let hit = st.hit_test(x, y);
                if hit != st.hovered {
                    st.hovered = hit;
                    st.invalidate();
                }
                0
            }
            WM_MOUSELEAVE => {
                st.tracking_mouse = false;
                if st.hovered.is_some() {
                    st.hovered = None;
                    st.invalidate();
                }
                0
            }
            WM_SETCURSOR => {
                if (lparam & 0xFFFF) as u32 == HTCLIENT && st.hovered.is_some() {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                    return 1;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_point(lparam);
                st.focus_visible = false;
                st.pressed = st.hit_test(x, y);
                if st.pressed.is_some() {
                    SetCapture(hwnd);
                    st.invalidate();
                }
                0
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lparam);
                let pressed = st.pressed.take();
                ReleaseCapture();
                if let Some(id) = pressed {
                    if st.hit_test(x, y) == Some(id) {
                        st.click(id);
                    } else {
                        st.invalidate();
                    }
                }
                0
            }
            WM_KEYDOWN => {
                if st.error_message.is_none() && st.watching && wparam as u16 == VK_ESCAPE {
                    DestroyWindow(hwnd);
                } else if st.error_message.is_some() {
                    match wparam as u16 {
                        VK_ESCAPE => {
                            DestroyWindow(hwnd);
                        }
                        VK_RETURN => match st.focus {
                            Some(id) if st.focus_visible => st.click(id),
                            _ => st.click(SplashControl::Retry),
                        },
                        VK_SPACE => {
                            if let Some(id) = st.focus
                                && st.focus_visible
                            {
                                st.click(id);
                            }
                        }
                        VK_TAB => st.move_focus(GetKeyState(i32::from(VK_SHIFT)) < 0),
                        _ => {}
                    }
                }
                0
            }
            WM_TIMER => {
                if wparam == TIMER_SMOOTH_PROGRESS && st.error_message.is_none() {
                    let target = f32::from(st.target_pct);
                    if (target - st.display_pct).abs() > 0.4 {
                        st.display_pct += (target - st.display_pct) * 0.2;
                        st.invalidate();
                    }
                }
                0
            }
            WM_APP_WORKER_EVENT => {
                let ev = Box::from_raw(lparam as *mut SplashWorkerEvent);
                match *ev {
                    SplashWorkerEvent::Progress(pct, text) => {
                        st.target_pct = pct;
                        st.status = text;
                        st.invalidate();
                    }
                    SplashWorkerEvent::Watching(pct, text, note) => {
                        st.watching = true;
                        st.target_pct = pct;
                        st.status = text;
                        st.note = note;
                        st.invalidate();
                    }
                    SplashWorkerEvent::Launched => {
                        DestroyWindow(hwnd);
                    }
                    SplashWorkerEvent::Failed(err) => {
                        st.watching = false;
                        st.error_message = Some(err);
                        st.invalidate();
                    }
                    SplashWorkerEvent::GameClosed(report) => {
                        st.watching = false;
                        st.game_closed = true;
                        st.error_message = Some(report);
                        st.invalidate();
                    }
                    SplashWorkerEvent::AlreadyRunning => {
                        st.watching = false;
                        st.game_closed = false;
                        st.error_message = Some(
                            "AmericasM is already running and was brought to the front. Close the running game first, then press Try again to launch with your chosen server."
                                .to_owned(),
                        );
                        st.invalidate();
                    }
                    SplashWorkerEvent::BootStatusUnknown(report) => {
                        st.watching = false;
                        st.game_closed = false;
                        st.error_message = Some(report);
                        st.invalidate();
                    }
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// -----------------------------------------------------------------------------
// AmericasM 2.0 Launcher Hub: Sidebar Nav, Home (Hero + Preflight + Patch Notes),
// Servers Browser, Direct Connect, and Settings & Repair
// -----------------------------------------------------------------------------

const WM_APP_HUB_PING: u32 = WM_APP + 2;
const HUB_ALERT_POLL_TIMER_ID: usize = 2010;
const WM_APP_HUB_NEWS: u32 = WM_APP + 3;
const WM_APP_HUB_PREFLIGHT: u32 = WM_APP + 4;
const WM_APP_HUB_MEDIA: u32 = WM_APP + 5;
const TIMER_HUB_ANIM: usize = 3;
const HUB_ANIM_INTERVAL_MS: u32 = 16;
const EDIT_HUB_SEARCH_ID: i32 = 2001;
const EDIT_HUB_DIRECT_ID: i32 = 2002;
const HUB_CLIENT_W: i32 = theme::LAUNCHER_CLIENT_W;
const HUB_CLIENT_H: i32 = theme::LAUNCHER_CLIENT_H;
const HUB_WINDOW_STYLE: u32 = WS_OVERLAPPED
    | WS_CAPTION
    | WS_SYSMENU
    | WS_MINIMIZEBOX
    | WS_MAXIMIZEBOX
    | WS_THICKFRAME
    | WS_CLIPCHILDREN;
const HUB_ROW_H: i32 = 58;
const HUB_VISIBLE_ROWS: usize = 5;
const HUB_DIRECT_VISIBLE_RECENTS: usize = 5;
const HUB_CHECKING_STATUS: &str = "Checking servers...";
const HUB_NO_INSTALL_STATUS: &str = "AmericasM isn't installed yet. Run AmericasM Setup first.";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum HubNav {
    #[default]
    Home,
    Servers,
    DirectConnect,
    Settings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HubControlId {
    NavHome,
    NavServers,
    NavDirectConnect,
    NavSettings,
    SidebarStatusPill,
    BtnHomePlay,
    BtnHomeResume,
    BtnRefreshNews,
    NewsCard(usize),
    PreflightPill(usize),
    TabAll,
    TabInternet,
    TabLan,
    TabFavorites,
    TabRecents,
    BtnRefreshPing,
    RowSelect(usize),
    RowFavToggle(usize),
    DetailBack,
    DetailCopyAddress,
    DetailJoin,
    DetailFavorite,
    DetailWatch,
    DetailApply,
    DetailWebsite,
    DetailDiscord,
    RecentRowSelect(usize),
    RecentRowFav(usize),
    CheckSeriesS,
    BtnConnectNow,
    BtnLaunchBrowser,
    BtnExportCrash,
    BtnBackupId,
    BtnRestoreId,
    BtnSettingsPickFolder,
    BtnSettingsRepair,
    BtnSettingsRecheck,
    BtnSettingsOpenLogs,
    EditSearch,
    EditDirect,
    BtnAlertJoin(u64),
    BtnAlertDismiss(u64),
    BtnAlertConfirmJoin(u64),
    BtnAlertCancelJoin(u64),
}

impl HubControlId {
    fn shows_hand(self) -> bool {
        !matches!(self, Self::EditSearch | Self::EditDirect)
    }

    fn is_edit(self) -> bool {
        matches!(self, Self::EditSearch | Self::EditDirect)
    }

    fn in_tab_order(self) -> bool {
        !matches!(
            self,
            Self::RowSelect(_)
                | Self::RowFavToggle(_)
                | Self::RecentRowSelect(_)
                | Self::RecentRowFav(_)
        )
    }
}

#[derive(Clone, Copy)]
struct HubHitRegion {
    id: HubControlId,
    rect: RECT,
}

struct HubLayout {
    tabs_y: i32,
    search: RECT,
    list: RECT,
    addr_label_y: i32,
    addr: RECT,
    series: RECT,
    status: RECT,
    footer_top: i32,
}

struct HubLaunchHandoff {
    connect_target: Option<ConnectTarget>,
    pending_recent: Option<launch_watch::PendingRecentConnection>,
}

struct HubWindowState {
    hwnd: HWND,
    search_edit: HWND,
    direct_edit: HWND,
    edit_bg_brush: HBRUSH,
    icon_small: HICON,
    dpi: u32,
    fonts: FontSet,
    target_dir: Option<PathBuf>,
    known_servers_path: Option<PathBuf>,
    all_entries: Vec<HubServerEntry>,
    filtered_entries: Vec<HubServerEntry>,
    selected_endpoint: Option<String>,
    tab: HubTab,
    search_query: String,
    direct_addr: String,
    series_s_mode: bool,
    status_line: String,
    status_is_error: bool,
    hits: Vec<HubHitRegion>,
    hovered: Option<HubControlId>,
    pressed: Option<HubControlId>,
    focus: Option<HubControlId>,
    focus_visible: bool,
    tracking_mouse: bool,
    suppress_edit_change: bool,
    scroll: usize,
    updates: Option<std::sync::mpsc::Receiver<Update>>,
    tab_counts: [usize; 5],
    /// Handoff from Quick Play into the unified launch preflight & watch splash (F06/F07).
    launched: Option<HubLaunchHandoff>,
    alerts_config_path: Option<PathBuf>,
    alert_tracker: AvailabilityAlertTracker,
    pending_alert_join: Option<PendingJoinConfirmation>,
    /// Active left-sidebar navigation destination.
    nav: HubNav,
    /// Optional path to `%LOCALAPPDATA%\AmericasM\news-cache.json`.
    news_cache_path: Option<PathBuf>,
    /// Current Patch Notes & News feed (cached/offline immediately, updated live off-thread).
    news_feed: NewsFeed,
    /// Index of the active patch note shown in the Home reader pane.
    selected_news: usize,
    /// Pixel vertical scroll offset inside the Home Patch Notes reader pane.
    news_scroll_px: i32,
    /// Computed maximum scroll offset from the last Home paint.
    news_max_scroll_px: i32,
    /// Background live news fetch receiver.
    news_updates: Option<std::sync::mpsc::Receiver<Result<NewsFeed, String>>>,
    /// Latest non-blocking preflight readiness snapshot.
    preflight: PreflightReport,
    /// Background preflight evaluation receiver.
    preflight_updates: Option<std::sync::mpsc::Receiver<PreflightReport>>,
    /// Scroll offset for the Recent Servers list in Direct Connect.
    direct_recents_scroll: usize,
    /// When `Some(endpoint)` on `HubNav::Servers`, displays the Mashup C v2 Server Detail Page.
    detail_endpoint: Option<String>,
    /// Local `%LOCALAPPDATA%\AmericasM\media-cache` directory for server icons & banners.
    media_cache_dir: Option<PathBuf>,
    /// Decoded GDI+ bitmaps keyed by validated `https://` URL (`None` = unavailable/failed).
    decoded_media: HashMap<String, Option<DecodedImage>>,
    /// URLs currently being fetched off-thread so we never duplicate downloads.
    media_in_flight: HashMap<String, ()>,
    /// Background media receiver (`(url, Option<raw_bytes>)`).
    media_updates: Option<std::sync::mpsc::Receiver<(String, Option<Vec<u8>>)>>,
    /// Sender cloned into off-thread media download workers.
    media_tx: Option<std::sync::mpsc::Sender<(String, Option<Vec<u8>>)>>,
    /// On-demand 60 FPS animation state (auto-stops at 0.0% idle CPU).
    anim: theme::HubAnimator,
    /// Whether `TIMER_HUB_ANIM` is currently armed on `self.hwnd`.
    anim_timer_running: bool,
    /// Timestamp of last animation frame for smooth dt clamping.
    last_anim_tick: Option<Instant>,
    /// Endpoints currently watched for open slots (F05 seam).
    watched_endpoints: Vec<String>,
    /// Pre-scaled GDI+ HighQualityBicubic Hero artwork cache keyed by `(dst_w, dst_h)`.
    cached_hero_bmp: Option<CachedHeroBitmap>,
}

impl HubWindowState {
    fn s(&self, px: i32) -> i32 {
        scale(px, self.dpi)
    }

    fn client_size(&self) -> (i32, i32) {
        let mut rc = mk_rect(0, 0, 0, 0);
        unsafe {
            GetClientRect(self.hwnd, &raw mut rc);
        }
        (rc.right - rc.left, rc.bottom - rc.top)
    }

    fn shell_layout(&self, w: i32, h: i32) -> theme::LauncherShellLayout {
        let footer_h = match self.nav {
            HubNav::Home | HubNav::Settings => theme::CONTENT_FOOTER_SLIM_H,
            HubNav::Servers if self.detail_endpoint.is_some() => theme::CONTENT_FOOTER_SLIM_H,
            HubNav::Servers | HubNav::DirectConnect => theme::CONTENT_FOOTER_H,
        };
        theme::compute_shell_layout_with_footer(w, h, self.dpi, footer_h)
    }

    fn visible_server_rows_for_list(&self, list: RECT) -> usize {
        let row_h = self.s(HUB_ROW_H).max(1);
        (((list.bottom - list.top - 2).max(row_h)) / row_h).max(1) as usize
    }

    fn layout(&self, w: i32, h: i32) -> HubLayout {
        let shell = self.shell_layout(w, h);
        let body = shell.content_body;
        let tabs_y = body.top;
        let search_w = self.s(220);
        let search = mk_rect(body.right - search_w, tabs_y, search_w, self.s(34));
        let list_top = tabs_y + self.s(34) + self.s(26);
        let direct_block_h = self.s(12) + self.s(20) + self.s(36);
        let avail_list_h = (body.bottom - list_top - direct_block_h).max(self.s(HUB_ROW_H) + 2);
        let row_h = self.s(HUB_ROW_H).max(1);
        let rows = ((avail_list_h - 2) / row_h).max(HUB_VISIBLE_ROWS as i32);
        let list_h = (rows * row_h + 2).min(avail_list_h);
        let list = mk_rect(body.left, list_top, body.width(), list_h);
        let addr_label_y = list.bottom + self.s(12);
        let series_w = self.s(176);
        let addr = mk_rect(
            body.left,
            addr_label_y + self.s(20),
            (body.width() - series_w - self.s(12)).max(self.s(140)),
            self.s(36),
        );
        let series = mk_rect(
            addr.right + self.s(12),
            addr.top,
            series_w,
            addr.bottom - addr.top,
        );
        let status = to_rect(shell.status_slot);
        HubLayout {
            tabs_y,
            search,
            list,
            addr_label_y,
            addr,
            series,
            status,
            footer_top: shell.content_footer.top,
        }
    }

    fn layout_edits(&self) {
        if self.hwnd.is_null() {
            return;
        }
        let (w, h) = self.client_size();
        let shell = self.shell_layout(w, h);
        let l = self.layout(w, h);
        let dc = theme::compute_direct_connect_layout(shell.content_body, self.dpi);
        let eh = self.s(20);
        unsafe {
            let show_search = self.nav == HubNav::Servers && self.detail_endpoint.is_none();
            if !self.search_edit.is_null() {
                if show_search {
                    let x = l.search.left + self.s(34);
                    MoveWindow(
                        self.search_edit,
                        x,
                        l.search.top + (l.search.bottom - l.search.top - eh) / 2,
                        (l.search.right - self.s(10) - x).max(20),
                        eh,
                        1,
                    );
                    ShowWindow(self.search_edit, SW_SHOW);
                } else {
                    if GetFocus() == self.search_edit {
                        SetFocus(self.hwnd);
                    }
                    ShowWindow(self.search_edit, SW_HIDE);
                }
            }
            if !self.direct_edit.is_null() {
                let target_box = match self.nav {
                    HubNav::Servers if self.detail_endpoint.is_none() => Some(l.addr),
                    HubNav::DirectConnect => Some(to_rect(dc.address_box)),
                    HubNav::Home | HubNav::Settings | HubNav::Servers => None,
                };
                if let Some(box_r) = target_box {
                    let x = box_r.left + self.s(12);
                    MoveWindow(
                        self.direct_edit,
                        x,
                        box_r.top + (box_r.bottom - box_r.top - eh) / 2,
                        (box_r.right - self.s(10) - x).max(20),
                        eh,
                        1,
                    );
                    ShowWindow(self.direct_edit, SW_SHOW);
                } else {
                    if GetFocus() == self.direct_edit {
                        SetFocus(self.hwnd);
                    }
                    ShowWindow(self.direct_edit, SW_HIDE);
                }
            }
        }
    }

    fn set_dpi(&mut self, dpi: u32) {
        if dpi == self.dpi {
            return;
        }
        self.dpi = dpi;
        let old = std::mem::replace(&mut self.fonts, FontSet::create(dpi));
        unsafe {
            if !self.search_edit.is_null() {
                SendMessageW(self.search_edit, WM_SETFONT, self.fonts.body as WPARAM, 1);
            }
            if !self.direct_edit.is_null() {
                SendMessageW(self.direct_edit, WM_SETFONT, self.fonts.mono as WPARAM, 1);
            }
        }
        drop(old);
    }

    fn nav_index(nav: HubNav) -> usize {
        match nav {
            HubNav::Home => 0,
            HubNav::Servers => 1,
            HubNav::DirectConnect => 2,
            HubNav::Settings => 3,
        }
    }

    fn sync_anim_timer(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        if self.anim.is_active() {
            if !self.anim_timer_running {
                unsafe {
                    SetTimer(self.hwnd, TIMER_HUB_ANIM, HUB_ANIM_INTERVAL_MS, None);
                }
                self.anim_timer_running = true;
                self.last_anim_tick = Some(Instant::now());
            }
        } else {
            self.stop_anim_timer();
        }
    }

    fn stop_anim_timer(&mut self) {
        if self.anim_timer_running && !self.hwnd.is_null() {
            unsafe {
                KillTimer(self.hwnd, TIMER_HUB_ANIM);
            }
        }
        self.anim_timer_running = false;
        self.last_anim_tick = None;
    }

    fn on_anim_tick(&mut self) {
        let now = Instant::now();
        let dt = self
            .last_anim_tick
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
            .unwrap_or(0.016);
        self.last_anim_tick = Some(now);
        let still_active = self.anim.step(dt);
        self.news_scroll_px = self.anim.scroll_px().clamp(0, self.news_max_scroll_px);
        if !still_active {
            self.stop_anim_timer();
        }
        self.invalidate();
    }

    fn ensure_media_loaded(&mut self, url: &str) {
        if self.hwnd.is_null() || self.decoded_media.contains_key(url) || self.media_in_flight.contains_key(url) {
            return;
        }
        let Some((clean_url, _)) = media::validate_media_url(url) else {
            self.decoded_media.insert(url.to_owned(), None);
            return;
        };
        if let Some(ref dir) = self.media_cache_dir
            && let Some(bytes) = media::load_cached_media_bytes(dir, &clean_url)
        {
            self.decoded_media.insert(url.to_owned(), decode_image_bgra(&bytes));
            return;
        }
        let tx = match &self.media_tx {
            Some(tx) => tx.clone(),
            None => {
                let (tx, rx) = std::sync::mpsc::channel();
                self.media_updates = Some(rx);
                self.media_tx = Some(tx.clone());
                tx
            }
        };
        self.media_in_flight.insert(url.to_owned(), ());
        let key = url.to_owned();
        let cache_dir = self.media_cache_dir.clone();
        let window = self.hwnd as usize;
        let _ = thread::Builder::new()
            .name("americasm-media".to_owned())
            .spawn(move || {
                let res = media::fetch_server_media_bytes(
                    &clean_url,
                    cache_dir.as_deref(),
                    media::MEDIA_FETCH_TIMEOUT,
                )
                .ok();
                let _ = tx.send((key, res));
                unsafe {
                    PostMessageW(window as HWND, WM_APP_HUB_MEDIA, 0, 0);
                }
            });
    }

    fn apply_media_updates(&mut self) {
        let mut arrived = Vec::new();
        if let Some(ref rx) = self.media_updates {
            while let Ok(item) = rx.try_recv() {
                arrived.push(item);
            }
        }
        if arrived.is_empty() {
            return;
        }
        for (url, bytes) in arrived {
            self.media_in_flight.remove(&url);
            let decoded = bytes.as_deref().and_then(decode_image_bgra);
            self.decoded_media.insert(url, decoded);
        }
        self.invalidate();
    }

    fn open_server_detail(&mut self, endpoint: String) {
        self.nav = HubNav::Servers;
        self.detail_endpoint = Some(endpoint.clone());
        self.selected_endpoint = Some(endpoint.clone());
        self.set_direct_text(&endpoint);
        self.hovered = None;
        self.pressed = None;
        self.focus = None;
        self.anim.trigger_tab_reveal(self.s(6) as f32);
        if let Some(entry) = self
            .all_entries
            .iter()
            .find(|e| e.endpoint.eq_ignore_ascii_case(&endpoint))
            .cloned()
        {
            if let Some(ref u) = entry.icon_url {
                self.ensure_media_loaded(u);
            }
            if let Some(ref u) = entry.banner_url {
                self.ensure_media_loaded(u);
            }
        }
        self.layout_edits();
        self.sync_anim_timer();
        self.invalidate();
    }

    fn close_server_detail(&mut self) {
        if self.detail_endpoint.take().is_some() {
            self.hovered = None;
            self.pressed = None;
            self.focus = None;
            self.anim.trigger_tab_reveal(self.s(5) as f32);
            self.layout_edits();
            self.sync_anim_timer();
            self.invalidate();
        }
    }

    fn active_detail_server(&self) -> Option<&HubServerEntry> {
        let ep = self.detail_endpoint.as_deref()?;
        self.all_entries
            .iter()
            .find(|e| e.endpoint.eq_ignore_ascii_case(ep))
            .or_else(|| self.filtered_entries.first())
    }

    fn set_nav(&mut self, next: HubNav) {
        if self.nav == next && self.detail_endpoint.is_none() {
            return;
        }
        self.nav = next;
        self.detail_endpoint = None;
        self.hovered = None;
        self.pressed = None;
        self.focus = None;
        let (w, h) = self.client_size();
        if w > 0 && h > 0 {
            let shell = self.shell_layout(w, h);
            let target_y = shell.nav_items[Self::nav_index(next)].top as f32;
            self.anim.set_nav_indicator_target(target_y);
        }
        self.anim.trigger_tab_reveal(self.s(6) as f32);
        self.layout_edits();
        self.sync_anim_timer();
        self.invalidate();
    }

    fn recent_servers(&self) -> Vec<HubServerEntry> {
        filter_hub_servers(&self.all_entries, "", HubTab::Recents)
    }

    fn refresh_filtered(&mut self) {
        let next = filter_hub_servers(&self.all_entries, &self.search_query, self.tab);
        // Keep a press through ordinary status changes, but never activate a different row.
        fn endpoint(entry: &HubServerEntry) -> &str {
            &entry.endpoint
        }
        if !self
            .filtered_entries
            .iter()
            .map(endpoint)
            .eq(next.iter().map(endpoint))
        {
            self.hits.retain(|hit| hit.id.in_tab_order());
            if matches!(
                self.pressed,
                Some(HubControlId::RowSelect(_) | HubControlId::RowFavToggle(_))
            ) {
                self.pressed = None;
            }
        }
        self.filtered_entries = next;
        self.tab_counts = [self.all_entries.len(), 0, 0, 0, 0];
        for row in &self.all_entries {
            self.tab_counts[1] += usize::from(row.listed);
            self.tab_counts[2] += usize::from(row.lan);
            self.tab_counts[3] += usize::from(row.favorite);
            self.tab_counts[4] += usize::from(row.last_connected_unix != 0);
        }
        let max_scroll = self.filtered_entries.len().saturating_sub(HUB_VISIBLE_ROWS);
        self.scroll = self.scroll.min(max_scroll);
        let max_recents = self
            .tab_counts[4]
            .saturating_sub(HUB_DIRECT_VISIBLE_RECENTS);
        self.direct_recents_scroll = self.direct_recents_scroll.min(max_recents);
    }

    fn invalidate(&self) {
        if !self.hwnd.is_null() {
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }

    fn set_status(&mut self, text: impl Into<String>, is_error: bool) {
        self.status_line = text.into();
        self.status_is_error = is_error;
        self.invalidate();
    }

    fn set_direct_text(&mut self, text: &str) {
        self.direct_addr = text.to_owned();
        if !self.direct_edit.is_null() {
            self.suppress_edit_change = true;
            let w = to_wide(text);
            unsafe {
                SetWindowTextW(self.direct_edit, w.as_ptr());
            }
            self.suppress_edit_change = false;
        }
    }

    fn refresh_servers(&mut self) {
        if self.updates.is_some() || self.hwnd.is_null() {
            return;
        }
        let window = self.hwnd as usize;
        let result = refresh::start(self.all_entries.clone(), move || unsafe {
            // The message carries no pointer. Only this window's channel owns results.
            PostMessageW(window as HWND, WM_APP_HUB_PING, 0, 0);
        });
        match result {
            Ok(receiver) => {
                self.updates = Some(receiver);
                if self.target_dir.is_some() {
                    self.set_status(HUB_CHECKING_STATUS, false);
                }
            }
            Err(_) => self.set_status(
                "Could not start discovery. Direct Connect is available.",
                true,
            ),
        }
    }

    fn now_unix_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn resolve_alerts_config_path(&self) -> Option<PathBuf> {
        if let Some(ref p) = self.alerts_config_path {
            return Some(p.clone());
        }
        if let Some(ref ks) = self.known_servers_path
            && let Some(parent) = ks.parent()
        {
            let candidate = parent.join("availability_alerts.json");
            if guard_installer_mp_write_path(&candidate).is_ok() {
                return Some(candidate);
            }
        }
        self.target_dir
            .as_deref()
            .and_then(|d| availability_alerts_path_for_target(d).ok())
    }

    fn persist_alerts(&self) {
        if let Some(path) = self.resolve_alerts_config_path() {
            let _ = save_alert_config(&path, &self.alert_tracker.to_snapshot());
        }
    }

    fn refresh_news(&mut self) {
        if self.news_updates.is_some() || self.hwnd.is_null() {
            return;
        }
        let window = self.hwnd as usize;
        if let Ok(rx) = news::start_news_refresh(self.news_cache_path.clone(), move || unsafe {
            PostMessageW(window as HWND, WM_APP_HUB_NEWS, 0, 0);
        }) {
            self.news_updates = Some(rx);
            self.invalidate();
        }
    }

    fn refresh_preflight(&mut self) {
        if self.hwnd.is_null() {
            let appdata = self
                .target_dir
                .as_deref()
                .and_then(|d| resolve_active_appdata_for_target(d, false));
            self.preflight =
                preflight::evaluate_preflight(self.target_dir.as_deref(), appdata.as_ref());
            return;
        }
        self.preflight = PreflightReport::checking();
        let window = self.hwnd as usize;
        if let Ok(rx) = preflight::start_preflight_check(self.target_dir.clone(), move || unsafe {
            PostMessageW(window as HWND, WM_APP_HUB_PREFLIGHT, 0, 0);
        }) {
            self.preflight_updates = Some(rx);
            self.invalidate();
        }
    }

    fn apply_news_updates(&mut self) {
        let Some(rx) = self.news_updates.take() else {
            return;
        };
        if let Ok(result) = rx.try_recv() {
            if let Ok(feed) = result
                && !feed.items.is_empty()
            {
                let selected_id = self
                    .news_feed
                    .items
                    .get(self.selected_news)
                    .map(|item| item.id.clone());
                self.news_feed = feed;
                self.selected_news = selected_id
                    .and_then(|id| self.news_feed.items.iter().position(|item| item.id == id))
                    .unwrap_or(0);
                self.news_scroll_px = 0;
            }
            self.invalidate();
        } else {
            self.news_updates = Some(rx);
        }
    }

    fn apply_preflight_updates(&mut self) {
        let Some(rx) = self.preflight_updates.take() else {
            return;
        };
        if let Ok(report) = rx.try_recv() {
            self.preflight = report;
            self.invalidate();
        } else {
            self.preflight_updates = Some(rx);
        }
    }

    fn apply_updates(&mut self) {
        self.apply_updates_at(Self::now_unix_secs());
    }

    fn apply_updates_at(&mut self, now_unix: u64) {
        let Some(rx) = &self.updates else { return };
        let mut changed = false;
        let mut finished = false;
        let mut issue = None;
        let mut any_fired = false;
        for update in rx.try_iter() {
            match &update {
                Update::Discovered {
                    directory_failed,
                    lan_failed,
                    ..
                } => {
                    issue = match (*directory_failed, *lan_failed) {
                        (true, true) => {
                            Some("Discovery unavailable. Use saved servers or Direct Connect.")
                        }
                        (true, false) => {
                            Some("Internet list unavailable. LAN and Direct Connect still work.")
                        }
                        (false, true) => Some(
                            "LAN discovery unavailable. Use the Internet list or Direct Connect.",
                        ),
                        _ => None,
                    };
                }
                Update::Finished => finished = true,
                Update::Status(_) => {}
            }
            let fired = self.alert_tracker.ingest_refresh_update(&update, now_unix);
            if !fired.is_empty() {
                any_fired = true;
                if !self.hwnd.is_null() {
                    let notifier = WindowsDesktopNotifier;
                    let _ = self
                        .alert_tracker
                        .dispatch_desktop_notifications(&fired, now_unix, &notifier);
                }
            }
            update.apply(&mut self.all_entries);
            changed = true;
        }
        if !changed {
            return;
        }
        if any_fired {
            self.persist_alerts();
        }
        if finished {
            self.updates = None;
        }
        if self.status_line == HUB_CHECKING_STATUS {
            if let Some(message) = issue {
                self.set_status(message, true);
            } else if finished {
                self.set_status("Server list refreshed. Pick a server to connect.", false);
            }
        }
        self.refresh_filtered();
        self.invalidate();
    }

    fn toggle_favorite_entry(&mut self, entry: &HubServerEntry) {
        let new_fav = !entry.favorite;
        let Some(ks_path) = &self.known_servers_path else {
            self.set_status(
                "No multiplayer profile is available to save favorites.",
                true,
            );
            return;
        };
        if let Err(err) =
            set_hub_server_favorite(ks_path, &entry.endpoint, new_fav, Some(&entry.name))
        {
            self.set_status(format!("Couldn't save your favorite: {err}"), true);
            return;
        }
        for e in &mut self.all_entries {
            if e.endpoint.eq_ignore_ascii_case(&entry.endpoint) {
                e.favorite = new_fav;
                e.saved = true;
            }
        }
        if self
            .alert_tracker
            .on_favorite_toggled(&entry.endpoint, entry.display_name(), new_fav)
            .is_ok()
        {
            self.persist_alerts();
        }
        self.refresh_filtered();
        let text = if new_fav {
            format!("Added {} to favorites.", entry.display_name())
        } else {
            format!("Removed {} from favorites.", entry.display_name())
        };
        self.set_status(text, false);
    }

    fn toggle_favorite(&mut self, idx: usize) {
        let Some(entry) = self.filtered_entries.get(idx).cloned() else {
            return;
        };
        self.toggle_favorite_entry(&entry);
    }

    fn toggle_recent_favorite(&mut self, idx: usize) {
        let recents = self.recent_servers();
        let Some(entry) = recents.get(idx).cloned() else {
            return;
        };
        self.toggle_favorite_entry(&entry);
    }

    fn selected_index(&self) -> Option<usize> {
        let sel = self.selected_endpoint.as_deref()?;
        self.filtered_entries
            .iter()
            .position(|e| e.endpoint.eq_ignore_ascii_case(sel))
    }

    fn current_visible_server_rows(&self) -> usize {
        if self.hwnd.is_null() {
            let (w, h) = (self.s(HUB_CLIENT_W), self.s(HUB_CLIENT_H));
            let l = self.layout(w, h);
            return self.visible_server_rows_for_list(l.list);
        }
        let (w, h) = self.client_size();
        if w <= 0 || h <= 0 {
            return HUB_VISIBLE_ROWS;
        }
        let l = self.layout(w, h);
        self.visible_server_rows_for_list(l.list)
    }

    fn ensure_visible(&mut self, idx: usize) {
        let vis = self.current_visible_server_rows();
        if idx < self.scroll {
            self.scroll = idx;
        } else if idx >= self.scroll + vis {
            self.scroll = idx + 1 - vis;
        }
    }

    fn select_row(&mut self, idx: usize) {
        let Some(entry) = self.filtered_entries.get(idx).cloned() else {
            return;
        };
        self.selected_endpoint = Some(entry.endpoint.clone());
        self.set_direct_text(&entry.endpoint);
        self.ensure_visible(idx);
        self.set_status(
            format!("Press Connect to join {}.", entry.display_name()),
            false,
        );
    }

    fn select_recent_row(&mut self, idx: usize) {
        let recents = self.recent_servers();
        let Some(entry) = recents.get(idx).cloned() else {
            return;
        };
        self.selected_endpoint = Some(entry.endpoint.clone());
        self.set_direct_text(&entry.endpoint);
        self.set_status(
            format!("Press Connect to join {}.", entry.display_name()),
            false,
        );
    }

    fn move_selection(&mut self, delta: i32) {
        if self.nav == HubNav::Home {
            if !self.news_feed.items.is_empty() {
                let last = self.news_feed.items.len() as i32 - 1;
                let next = (self.selected_news as i32 + delta).clamp(0, last) as usize;
                if next != self.selected_news {
                    self.selected_news = next;
                    self.news_scroll_px = 0;
                    self.invalidate();
                }
            }
            return;
        }
        if self.filtered_entries.is_empty() {
            return;
        }
        let last = self.filtered_entries.len() as i32 - 1;
        let next = match self.selected_index() {
            Some(i) => (i as i32 + delta).clamp(0, last),
            None => 0,
        };
        self.select_row(next as usize);
    }

    fn scroll_by(&mut self, rows: i32) {
        match self.nav {
            HubNav::Home => {
                let step = self.s(42);
                let base = if self.anim.enabled {
                    self.anim.scroll_target_px()
                } else {
                    self.news_scroll_px
                };
                let next = (base + rows * step).clamp(0, self.news_max_scroll_px);
                if next != base || next != self.news_scroll_px {
                    self.anim.set_scroll_target(next, false);
                    if !self.anim.enabled {
                        self.news_scroll_px = next;
                    }
                    self.sync_anim_timer();
                    self.invalidate();
                }
            }
            HubNav::Servers if self.detail_endpoint.is_none() => {
                let vis = self.current_visible_server_rows();
                let max = self.filtered_entries.len().saturating_sub(vis) as i32;
                let next = (self.scroll as i32 + rows).clamp(0, max) as usize;
                if next != self.scroll {
                    self.scroll = next;
                    self.invalidate();
                }
            }
            HubNav::DirectConnect => {
                let max = self
                    .tab_counts[4]
                    .saturating_sub(HUB_DIRECT_VISIBLE_RECENTS) as i32;
                let next = (self.direct_recents_scroll as i32 + rows).clamp(0, max) as usize;
                if next != self.direct_recents_scroll {
                    self.direct_recents_scroll = next;
                    self.invalidate();
                }
            }
            HubNav::Settings | HubNav::Servers => {}
        }
    }

    fn handle_connect_endpoint(&mut self, raw: &str) {
        let Some(target_dir) = self.target_dir.clone() else {
            self.set_status(HUB_NO_INSTALL_STATUS, true);
            return;
        };
        let raw = raw.trim().to_owned();
        if raw.is_empty() {
            self.set_status(
                "Enter a server address first, or pick a server from the list.",
                true,
            );
            return;
        }
        let target = match sanitize_direct_connect_addr(&raw) {
            Ok(t) => t,
            Err(_) => {
                self.set_status(
                    "That address doesn't look right. Use host:port or americasm://join/host:port.",
                    true,
                );
                return;
            }
        };
        let normalized_addr = target.to_server_addr();
        self.set_direct_text(&normalized_addr);

        let pending_recent = self.known_servers_path.as_ref().map(|ks_path| {
            let existing_name = self
                .all_entries
                .iter()
                .find(|e| e.endpoint.eq_ignore_ascii_case(&normalized_addr))
                .map(|e| e.name.clone());
            launch_watch::PendingRecentConnection::new(
                ks_path.clone(),
                normalized_addr.clone(),
                existing_name,
            )
        });

        let eff = resolve_effective_launch_settings(&target_dir, true);
        if let Ok(spec) = build_game_launch_spec_with_appdata(
            &target_dir,
            Some(&target),
            eff.series_s_mode,
            eff.appdata_layout.as_ref(),
        ) && let Some(window) = running_program_window(&spec.larp_exe)
        {
            bring_to_front(window);
            self.set_status(
                "AmericasM is already running and was brought to the front. Close it first to launch a different server.",
                true,
            );
            return;
        }

        unsafe {
            self.launched = Some(HubLaunchHandoff {
                connect_target: Some(target),
                pending_recent,
            });
            DestroyWindow(self.hwnd);
        }
    }

    fn handle_connect_now(&mut self) {
        let addr = self.direct_addr.clone();
        self.handle_connect_endpoint(&addr);
    }

    fn handle_resume_last_server(&mut self) {
        if let Some(last) = most_recent_hub_server(&self.all_entries).cloned() {
            self.handle_connect_endpoint(&last.endpoint);
        } else {
            self.handle_launch_browser();
        }
    }

    fn handle_launch_browser(&mut self) {
        let Some(target_dir) = self.target_dir.clone() else {
            self.set_status(HUB_NO_INSTALL_STATUS, true);
            return;
        };
        let eff = resolve_effective_launch_settings(&target_dir, true);
        if let Ok(spec) = build_game_launch_spec_with_appdata(
            &target_dir,
            None,
            eff.series_s_mode,
            eff.appdata_layout.as_ref(),
        ) && let Some(window) = running_program_window(&spec.larp_exe)
        {
            bring_to_front(window);
            self.set_status(
                "AmericasM is already running and was brought to the front. Close it first to start a new session.",
                true,
            );
            return;
        }

        unsafe {
            self.launched = Some(HubLaunchHandoff {
                connect_target: None,
                pending_recent: None,
            });
            DestroyWindow(self.hwnd);
        }
    }

    fn handle_pick_target_folder(&mut self) {
        let init = self.target_dir.as_deref().filter(|p| p.is_dir());
        let Some(chosen) = pick_folder_modern(self.hwnd, init) else {
            return;
        };
        if let Some(sf) = default_saved_path_file() {
            let _ = save_install_path(&sf, &chosen);
        }
        if let Some(layout) = resolve_active_appdata_for_target(&chosen, true) {
            let mut cfg = read_appdata_launcher_config(&layout).unwrap_or_default();
            cfg.target_runtime_dir = Some(chosen.clone());
            let _ = write_appdata_launcher_config(&layout, &cfg);
        }
        self.target_dir = Some(chosen.clone());
        let active_appdata = resolve_active_appdata_for_target(&chosen, true);
        self.known_servers_path = if let Some(ref layout) = active_appdata {
            let p = layout.known_servers_path();
            guard_installer_mp_write_path(&p).ok().map(|()| p)
        } else {
            known_servers_path_for_target(&chosen).ok()
        };
        self.all_entries = self
            .known_servers_path
            .as_deref()
            .and_then(|p| load_hub_servers(p).ok())
            .unwrap_or_default();
        self.refresh_filtered();
        self.refresh_preflight();
        self.set_status(
            format!("Game folder updated to {}.", chosen.display()),
            false,
        );
    }

    fn handle_open_logs_folder(&mut self) {
        let logs_dir = self
            .target_dir
            .as_deref()
            .and_then(|d| resolve_active_appdata_for_target(d, true))
            .map(|l| l.logs_dir)
            .or_else(|| AppDataLayout::resolve().map(|l| l.logs_dir))
            .or_else(|| self.target_dir.as_ref().map(|d| d.join("logs")));

        let Some(dir) = logs_dir else {
            self.set_status("No logs folder found yet. Launch the game once first.", true);
            return;
        };
        let target = if dir.is_dir() {
            dir
        } else if let Some(parent) = dir.parent().filter(|p| p.is_dir()) {
            parent.to_path_buf()
        } else {
            self.set_status(
                format!("Logs folder does not exist yet: {}", dir.display()),
                true,
            );
            return;
        };
        match Command::new("explorer.exe").arg(&target).spawn() {
            Ok(_) => self.set_status(format!("Opened logs folder: {}", target.display()), false),
            Err(err) => self.set_status(format!("Couldn't open logs folder: {err}"), true),
        }
    }

    fn handle_export_crash_bundle(&mut self) {
        let Some(target_dir) = self.target_dir.clone() else {
            self.set_status(HUB_NO_INSTALL_STATUS, true);
            return;
        };
        let out_dir = known_desktop_dir().unwrap_or_else(|| target_dir.join("logs"));
        match export_redacted_crash_bundle(&target_dir, &out_dir) {
            Ok(report) => self.set_status(
                format!(
                    "Crash report saved to {} (personal details removed).",
                    report.bundle_path.display()
                ),
                false,
            ),
            Err(err) => self.set_status(format!("Couldn't save the crash report: {err}"), true),
        }
    }

    fn player_id_key(&self) -> Option<PathBuf> {
        player_id_key_path(self.target_dir.as_deref())
    }

    fn handle_backup_player_id(&mut self) {
        let Some(key) = self.player_id_key() else {
            self.set_status("Couldn't find where this PC keeps its player ID.", true);
            return;
        };
        let Some(out_dir) = known_desktop_dir() else {
            self.set_status("Couldn't find your Desktop folder.", true);
            return;
        };
        match backup_player_id(&key, &out_dir) {
            Ok(file) => self.set_status(
                format!(
                    "Player ID saved to {}. Keep it private: whoever has it plays as you.",
                    file.display()
                ),
                false,
            ),
            Err(err) => self.set_status(format!("Couldn't back up the player ID: {err}"), true),
        }
    }

    fn handle_restore_player_id(&mut self) {
        let Some(key) = self.player_id_key() else {
            self.set_status("Couldn't find where this PC keeps its player ID.", true);
            return;
        };
        let Some(src) = pick_file_modern(self.hwnd, "Choose your AmericasM player ID backup")
        else {
            return;
        };
        let Some(id) = read_player_id(&src) else {
            self.set_status("That file is not an AmericasM player ID backup.", true);
            return;
        };
        if read_player_id(&key).as_deref() == Some(id.as_str()) {
            self.set_status("This PC already plays with that player ID.", false);
            return;
        }
        let ask = format!(
            "Play as the player in this backup?\n\n{}\n\nYour characters on each server follow this ID. The player ID this PC has now is kept next to it, not deleted.",
            src.display()
        );
        if !ask_yes_no(self.hwnd, "Restore player ID", &ask) {
            return;
        }
        match restore_player_id(&key, &src) {
            Ok(done) => self.set_status(
                format!(
                    "Player ID restored. Join a server to get your characters back ({}).",
                    &done.id[..done.id.len().min(12)]
                ),
                false,
            ),
            Err(err) => self.set_status(format!("Couldn't restore the player ID: {err}"), true),
        }
    }

    fn handle_click(&mut self, id: HubControlId) {
        match id {
            HubControlId::NavHome => self.set_nav(HubNav::Home),
            HubControlId::NavServers => self.set_nav(HubNav::Servers),
            HubControlId::NavDirectConnect => self.set_nav(HubNav::DirectConnect),
            HubControlId::NavSettings | HubControlId::SidebarStatusPill => {
                self.set_nav(HubNav::Settings)
            }
            HubControlId::BtnHomePlay => self.handle_launch_browser(),
            HubControlId::BtnHomeResume => self.handle_resume_last_server(),
            HubControlId::BtnRefreshNews => {
                self.refresh_news();
                self.set_status("Refreshing patch notes and news...", false);
            }
            HubControlId::NewsCard(idx) => {
                if idx < self.news_feed.items.len() {
                    self.selected_news = idx;
                    self.news_scroll_px = 0;
                    self.anim.set_scroll_target(0, true);
                    self.invalidate();
                }
            }
            HubControlId::PreflightPill(idx) => {
                let detail = self
                    .preflight
                    .checks
                    .get(idx)
                    .map(|c| format!("{}: {}", c.label, c.detail));
                let is_warn = self
                    .preflight
                    .checks
                    .get(idx)
                    .is_some_and(|c| c.tone == PreflightTone::Warn);
                if is_warn {
                    self.set_nav(HubNav::Settings);
                }
                if let Some(msg) = detail {
                    self.set_status(msg, is_warn);
                }
            }
            HubControlId::TabAll
            | HubControlId::TabInternet
            | HubControlId::TabLan
            | HubControlId::TabFavorites
            | HubControlId::TabRecents => {
                self.tab = match id {
                    HubControlId::TabInternet => HubTab::Internet,
                    HubControlId::TabLan => HubTab::Lan,
                    HubControlId::TabFavorites => HubTab::Favorites,
                    HubControlId::TabRecents => HubTab::Recents,
                    _ => HubTab::All,
                };
                self.scroll = 0;
                self.refresh_filtered();
                self.invalidate();
            }
            HubControlId::BtnRefreshPing => {
                self.refresh_servers();
                if self.nav == HubNav::Home {
                    self.refresh_news();
                    self.refresh_preflight();
                }
            }
            HubControlId::RowSelect(idx) => {
                self.select_row(idx);
                if let Some(ep) = self.filtered_entries.get(idx).map(|e| e.endpoint.clone()) {
                    self.open_server_detail(ep);
                }
            }
            HubControlId::RowFavToggle(idx) => self.toggle_favorite(idx),
            HubControlId::DetailBack => self.close_server_detail(),
            HubControlId::DetailCopyAddress => {
                if let Some(ep) = self.active_detail_server().map(|e| e.endpoint.clone()) {
                    if copy_text_to_clipboard(self.hwnd, &ep) {
                        self.set_status(format!("Copied {ep} to clipboard."), false);
                    } else {
                        self.set_status(format!("Server address: {ep}"), false);
                    }
                }
            }
            HubControlId::DetailJoin => {
                if let Some(ep) = self.active_detail_server().map(|e| e.endpoint.clone()) {
                    self.handle_connect_endpoint(&ep);
                } else {
                    self.handle_connect_now();
                }
            }
            HubControlId::DetailFavorite => {
                if let Some(ep) = self.active_detail_server().map(|e| e.endpoint.clone()) {
                    if let Some(pos) = self
                        .filtered_entries
                        .iter()
                        .position(|e| e.endpoint.eq_ignore_ascii_case(&ep))
                    {
                        self.toggle_favorite(pos);
                    } else if let Some(entry) = self
                        .all_entries
                        .iter_mut()
                        .find(|e| e.endpoint.eq_ignore_ascii_case(&ep))
                    {
                        entry.favorite = !entry.favorite;
                        let fav = entry.favorite;
                        let name = entry.display_name().to_owned();
                        if let Some(ref ks_path) = self.known_servers_path {
                            let _ = set_hub_server_favorite(ks_path, &ep, fav, Some(name.as_str()));
                        }
                        self.refresh_filtered();
                        self.invalidate();
                    }
                }
            }
            HubControlId::DetailWatch => {
                if let Some((ep, name)) = self
                    .active_detail_server()
                    .map(|e| (e.endpoint.clone(), e.display_name().to_owned()))
                {
                    if let Some(pos) = self
                        .watched_endpoints
                        .iter()
                        .position(|x| x.eq_ignore_ascii_case(&ep))
                    {
                        self.watched_endpoints.remove(pos);
                        self.set_status(format!("Stopped watching {name}."), false);
                    } else {
                        self.watched_endpoints.push(ep);
                        self.set_status(
                            format!("Watching {name} — we'll notify you when a slot opens."),
                            false,
                        );
                    }
                }
            }
            HubControlId::DetailApply => {
                if let Some((name, site, disc)) = self.active_detail_server().map(|e| {
                    (
                        e.display_name().to_owned(),
                        e.website.clone(),
                        e.discord.clone(),
                    )
                }) {
                    let opened = site
                        .as_deref()
                        .is_some_and(|u| open_validated_external_url(u, false))
                        || disc
                            .as_deref()
                            .is_some_and(|u| open_validated_external_url(u, true));
                    if opened {
                        self.set_status(
                            format!("Opened whitelist community link for {name}."),
                            false,
                        );
                    } else {
                        self.set_status(
                            format!(
                                "{name} uses whitelist access — connect to submit or verify your Player ID."
                            ),
                            false,
                        );
                    }
                }
            }
            HubControlId::DetailWebsite => {
                if let Some(url) = self
                    .active_detail_server()
                    .and_then(|e| e.website.clone())
                {
                    if open_validated_external_url(&url, false) {
                        self.set_status(format!("Opened {url}"), false);
                    } else {
                        self.set_status("Website link was blocked by HTTPS safety rules.", true);
                    }
                }
            }
            HubControlId::DetailDiscord => {
                if let Some(url) = self
                    .active_detail_server()
                    .and_then(|e| e.discord.clone())
                {
                    if open_validated_external_url(&url, true) {
                        self.set_status(format!("Opened Discord invite: {url}"), false);
                    } else {
                        self.set_status("Discord invite link was blocked by safety rules.", true);
                    }
                }
            }
            HubControlId::RecentRowSelect(idx) => self.select_recent_row(idx),
            HubControlId::RecentRowFav(idx) => self.toggle_recent_favorite(idx),
            HubControlId::CheckSeriesS => {
                self.series_s_mode = !self.series_s_mode;
                if let Some(ref target_dir) = self.target_dir {
                    if let Some(layout) = resolve_active_appdata_for_target(target_dir, true) {
                        let mut cfg = read_appdata_launcher_config(&layout).unwrap_or_default();
                        cfg.series_s_mode = self.series_s_mode;
                        if cfg.target_runtime_dir.is_none() {
                            cfg.target_runtime_dir = Some(target_dir.clone());
                        }
                        let _ = write_appdata_launcher_config(&layout, &cfg);
                    } else {
                        let mut cfg = read_launcher_config(target_dir).unwrap_or_default();
                        cfg.series_s_mode = self.series_s_mode;
                        let _ = write_launcher_config(target_dir, &cfg);
                    }
                }
                self.invalidate();
            }
            HubControlId::BtnConnectNow => self.handle_connect_now(),
            HubControlId::BtnLaunchBrowser => self.handle_launch_browser(),
            HubControlId::BtnExportCrash => self.handle_export_crash_bundle(),
            HubControlId::BtnBackupId => self.handle_backup_player_id(),
            HubControlId::BtnRestoreId => self.handle_restore_player_id(),
            HubControlId::BtnSettingsPickFolder => self.handle_pick_target_folder(),
            HubControlId::BtnSettingsRepair => {
                if open_setup_window() {
                    self.set_status("Opened AmericasM Setup for install, repair, or verify.", false);
                } else {
                    self.set_status("Couldn't open AmericasM Setup.", true);
                }
            }
            HubControlId::BtnSettingsRecheck => {
                self.refresh_preflight();
                self.set_status("Re-checking host runtime and install readiness...", false);
            }
            HubControlId::BtnSettingsOpenLogs => self.handle_open_logs_folder(),
            HubControlId::EditSearch => unsafe {
                SetFocus(self.search_edit);
            },
            HubControlId::EditDirect => unsafe {
                SetFocus(self.direct_edit);
                SendMessageW(self.direct_edit, EM_SETSEL, 0, -1);
            },
            HubControlId::BtnAlertDismiss(alert_id) => {
                if self.alert_tracker.dismiss_alert(alert_id).is_ok() {
                    if self
                        .pending_alert_join
                        .as_ref()
                        .is_some_and(|p| p.alert_id == alert_id)
                    {
                        self.pending_alert_join = None;
                    }
                    self.persist_alerts();
                    self.set_status(
                        "Alert dismissed. Watch disarmed for this server.",
                        false,
                    );
                }
            }
            HubControlId::BtnAlertJoin(alert_id) => {
                match self
                    .alert_tracker
                    .request_join_from_alert(alert_id, Self::now_unix_secs())
                {
                    Ok(pending) => {
                        let name = pending.server_name.clone();
                        self.pending_alert_join = Some(pending);
                        self.set_status(
                            format!("Confirm joining {name} before launching."),
                            false,
                        );
                    }
                    Err(err) => {
                        self.set_status(format!("Couldn't prepare server join: {err}"), true);
                    }
                }
            }
            HubControlId::BtnAlertConfirmJoin(alert_id) => {
                let Some(pending) = self.pending_alert_join.take() else {
                    return;
                };
                if pending.alert_id != alert_id {
                    self.pending_alert_join = Some(pending);
                    return;
                }
                match self.alert_tracker.confirm_join_from_alert(
                    alert_id,
                    &pending.confirmation_token,
                    Self::now_unix_secs(),
                ) {
                    Ok(confirmed) => {
                        self.persist_alerts();
                        let addr = confirmed.connect_target.to_server_addr();
                        self.set_direct_text(&addr);
                        self.handle_connect_now();
                    }
                    Err(err) => {
                        self.set_status(format!("Join confirmation failed: {err}"), true);
                    }
                }
            }
            HubControlId::BtnAlertCancelJoin(alert_id) => {
                self.alert_tracker.cancel_join_confirmation(alert_id);
                if self
                    .pending_alert_join
                    .as_ref()
                    .is_some_and(|p| p.alert_id == alert_id)
                {
                    self.pending_alert_join = None;
                }
                self.set_status("Server join cancelled.", false);
            }
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<HubControlId> {
        self.hits
            .iter()
            .rev()
            .find(|h| pt_in_rect(&h.rect, x, y))
            .map(|h| h.id)
    }

    fn move_focus(&mut self, backwards: bool) {
        let mut order: Vec<HubControlId> = Vec::new();
        for h in &self.hits {
            if h.id.in_tab_order() && !order.contains(&h.id) {
                order.push(h.id);
            }
        }
        if order.is_empty() {
            return;
        }
        let n = order.len();
        let next = match self.focus.and_then(|f| order.iter().position(|x| *x == f)) {
            Some(i) if backwards => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if backwards => n - 1,
            None => 0,
        };
        let id = order[next];
        self.focus = Some(id);
        self.focus_visible = true;
        unsafe {
            match id {
                HubControlId::EditSearch => {
                    SetFocus(self.search_edit);
                    SendMessageW(self.search_edit, EM_SETSEL, 0, -1);
                }
                HubControlId::EditDirect => {
                    SetFocus(self.direct_edit);
                    SendMessageW(self.direct_edit, EM_SETSEL, 0, -1);
                }
                _ => {
                    SetFocus(self.hwnd);
                }
            }
        }
        self.invalidate();
    }

    fn is_focused(&self, id: HubControlId) -> bool {
        self.focus_visible && self.focus == Some(id)
    }

    unsafe fn button(
        &mut self,
        hdc: *mut core::ffi::c_void,
        id: HubControlId,
        r: RECT,
        label: &str,
        kind: BtnKind,
    ) {
        let hovered = self.hovered == Some(id);
        let st = BtnState {
            hovered,
            hover_t: if hovered { self.anim.hover_eased() } else { 0.0 },
            pressed: self.pressed == Some(id),
            focused: self.is_focused(id),
            disabled: false,
        };
        unsafe { paint_button(hdc, &self.fonts, self.dpi, &r, label, kind, st) };
        self.hits.push(HubHitRegion { id, rect: r });
    }

    unsafe fn edit_frame(
        &self,
        hdc: *mut core::ffi::c_void,
        r: &RECT,
        id: HubControlId,
        edit: HWND,
    ) {
        let focused = !edit.is_null() && unsafe { GetFocus() } == edit;
        let border = if focused {
            COL_BORDER_ACTIVE
        } else if self.hovered == Some(id) {
            COL_TEXT_MUTED
        } else {
            COL_BORDER
        };
        unsafe { draw_flat_box(hdc, r, COL_BG_INSET, border) };
    }

    unsafe fn paint_sidebar(
        &mut self,
        hdc: *mut core::ffi::c_void,
        shell: &theme::LauncherShellLayout,
    ) {
        let sb = to_rect(shell.sidebar);
        let single = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
        unsafe {
            fill_solid(hdc, &sb, COL_BG_SIDEBAR);
            // Crisp 1px vertical divider between sidebar and canvas.
            fill_solid(
                hdc,
                &mk_rect(sb.right - 1, sb.top, 1, sb.bottom - sb.top),
                COL_BORDER,
            );

            // Top Brand Lockup
            let brand = to_rect(shell.sidebar_brand);
            let icon_sz = self.s(28);
            draw_brand_mark(
                hdc,
                self.icon_small,
                brand.left,
                brand.top + (brand.bottom - brand.top - icon_sz) / 2,
                icon_sz,
            );
            let tx = brand.left + icon_sz + self.s(10);
            draw_text(
                hdc,
                self.fonts.section,
                COL_TEXT_PRIMARY,
                "AmericasM",
                mk_rect(tx, brand.top + self.s(2), brand.right - tx, self.s(22)),
                single,
            );
            paint_pill(
                hdc,
                self.fonts.micro,
                self.dpi,
                (tx, brand.top + self.s(26), self.s(18)),
                "2.0",
                PillStyle {
                    fill: COL_BG_PILL_PLAY,
                    border: COL_ACCENT_PLAY,
                    text: COL_STATUS_OK,
                },
            );

            // Nav Items — Mashup C slim sidebar with smooth animated green active bar & hover lerp
            let active_idx = Self::nav_index(self.nav);
            let target_ind_y = shell.nav_items[active_idx].top as f32;
            self.anim.set_nav_indicator_target(target_ind_y);
            let ind_y = self.anim.nav_indicator_y(shell.nav_items[active_idx].top);

            let live_summary = summarize_hub_live(&self.all_entries);
            let nav_specs = [
                (HubControlId::NavHome, HubNav::Home, ICON_HOME, "Home", None),
                (
                    HubControlId::NavServers,
                    HubNav::Servers,
                    ICON_SERVERS,
                    "Servers",
                    (live_summary.online_servers > 0)
                        .then(|| live_summary.online_servers.to_string()),
                ),
                (
                    HubControlId::NavDirectConnect,
                    HubNav::DirectConnect,
                    ICON_DIRECT,
                    "Direct Connect",
                    None,
                ),
                (
                    HubControlId::NavSettings,
                    HubNav::Settings,
                    ICON_SETTINGS,
                    "Settings",
                    (self.preflight.warning_count() > 0)
                        .then(|| self.preflight.warning_count().to_string()),
                ),
            ];
            for (i, (id, nav, glyph, label, badge)) in nav_specs.iter().enumerate() {
                let r = to_rect(shell.nav_items[i]);
                let active = self.nav == *nav;
                let hovered = self.hovered == Some(*id);
                if active {
                    draw_flat_box(hdc, &r, COL_BG_SURFACE, COL_BORDER);
                } else if hovered {
                    let ht = self.anim.hover_eased();
                    let hfill = theme::lerp_colorref(COL_BG_SIDEBAR, COL_BG_SURFACE_HOVER, ht);
                    let hborder = theme::lerp_colorref(COL_BG_SIDEBAR, COL_BORDER_SUBTLE, ht);
                    draw_flat_box(hdc, &r, hfill, hborder);
                }
                let icon_col = if active {
                    COL_ACCENT_LIME
                } else if hovered {
                    COL_TEXT_PRIMARY
                } else {
                    COL_TEXT_MUTED
                };
                let text_col = if active || hovered {
                    COL_TEXT_PRIMARY
                } else {
                    COL_TEXT_SECONDARY
                };
                draw_text(
                    hdc,
                    self.fonts.icon,
                    icon_col,
                    glyph,
                    mk_rect(r.left + self.s(12), r.top, self.s(20), r.bottom - r.top),
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                let mut text_right = r.right - self.s(10);
                if let Some(count) = badge {
                    let pill_col = if *nav == HubNav::Settings {
                        (COL_BG_PILL_WARN, COL_STATUS_WARN, COL_STATUS_WARN)
                    } else {
                        (COL_BG_PILL_ACCENT, COL_BORDER, COL_ACCENT_BLUE)
                    };
                    let bw = measure_text(hdc, self.fonts.micro, count) + self.s(14);
                    let ph = self.s(18);
                    let px = r.right - self.s(8) - bw;
                    let py = r.top + (r.bottom - r.top - ph) / 2;
                    let pr = mk_rect(px, py, bw, ph);
                    draw_flat_box(hdc, &pr, pill_col.0, pill_col.1);
                    draw_text(
                        hdc,
                        self.fonts.micro,
                        pill_col.2,
                        count,
                        pr,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                    text_right = px - self.s(6);
                }
                draw_text(
                    hdc,
                    if active {
                        self.fonts.body_bold
                    } else {
                        self.fonts.body
                    },
                    text_col,
                    label,
                    mk_rect(
                        r.left + self.s(38),
                        r.top,
                        (text_right - (r.left + self.s(38))).max(0),
                        r.bottom - r.top,
                    ),
                    single | DT_END_ELLIPSIS,
                );
                if self.is_focused(*id) {
                    draw_frame(hdc, &r, COL_ACCENT_BLUE, 1);
                }
                self.hits.push(HubHitRegion { id: *id, rect: r });
            }
            // Smooth sliding green active-tab indicator bar
            let ind_ref = to_rect(shell.nav_items[active_idx]);
            fill_solid(
                hdc,
                &mk_rect(
                    ind_ref.left,
                    ind_y + self.s(6),
                    self.s(3),
                    (ind_ref.bottom - ind_ref.top - self.s(12)).max(self.s(8)),
                ),
                COL_ACCENT_PLAY,
            );

            // Bottom Sidebar Host / Status Pill — clickable to jump straight to Settings
            let foot = to_rect(shell.sidebar_footer);
            let foot_hovered = self.hovered == Some(HubControlId::SidebarStatusPill);
            let foot_bg = if foot_hovered {
                theme::lerp_colorref(COL_BG_INSET, COL_BG_SURFACE_HOVER, self.anim.hover_eased())
            } else {
                COL_BG_INSET
            };
            draw_flat_box(
                hdc,
                &foot,
                foot_bg,
                if foot_hovered { COL_TEXT_MUTED } else { COL_BORDER },
            );
            let (host_label, _ver_text, tone) =
                self.preflight.sidebar_summary(env!("CARGO_PKG_VERSION"));
            let short_label = if tone == PreflightTone::Ready {
                match self.preflight.host_name.as_deref() {
                    Some(h) => format!("{} · Ready", h.to_ascii_uppercase()),
                    None => "Ready".to_owned(),
                }
            } else {
                host_label
            };
            let dot_sz = self.s(8);
            let dot_col = match tone {
                PreflightTone::Ready => COL_STATUS_OK,
                PreflightTone::Info => COL_ACCENT_BLUE,
                PreflightTone::Warn => COL_STATUS_WARN,
            };
            let foot_h = (foot.bottom - foot.top).max(1);
            fill_solid(
                hdc,
                &mk_rect(
                    foot.left + self.s(12),
                    foot.top + (foot_h - dot_sz) / 2,
                    dot_sz,
                    dot_sz,
                ),
                dot_col,
            );
            draw_text(
                hdc,
                self.fonts.body_bold,
                if tone == PreflightTone::Warn {
                    COL_STATUS_WARN
                } else {
                    COL_TEXT_PRIMARY
                },
                &short_label,
                mk_rect(
                    foot.left + self.s(26),
                    foot.top,
                    (foot.right - foot.left - self.s(34)).max(1),
                    foot_h,
                ),
                single | DT_END_ELLIPSIS,
            );
            if self.is_focused(HubControlId::SidebarStatusPill) {
                draw_frame(hdc, &foot, COL_ACCENT_BLUE, 1);
            }
            self.hits.push(HubHitRegion {
                id: HubControlId::SidebarStatusPill,
                rect: foot,
            });
        }
    }

    unsafe fn paint_content_header(
        &mut self,
        hdc: *mut core::ffi::c_void,
        shell: &theme::LauncherShellLayout,
    ) {
        if shell.content_header.height() <= 0 {
            return;
        }
        let hdr = to_rect(shell.content_header);
        let pad = self.s(theme::CONTENT_PAD);
        let single = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
        unsafe {
            fill_solid(hdc, &hdr, COL_BG_TOPBAR);
            draw_hline(hdc, hdr.left, hdr.right, hdr.bottom - 1, COL_BORDER);

            let (title, sub, action_id, action_label) = match self.nav {
                HubNav::Home => (
                    "Home",
                    "AmericasM 2.0 · Multiplayer Launcher".to_owned(),
                    HubControlId::BtnRefreshPing,
                    if self.updates.is_some() {
                        "Refreshing..."
                    } else {
                        "Refresh"
                    },
                ),
                HubNav::Servers => (
                    "Servers",
                    match &self.target_dir {
                        Some(p) => format!("Game folder: {}", p.display()),
                        None => HUB_NO_INSTALL_STATUS.to_owned(),
                    },
                    HubControlId::BtnRefreshPing,
                    if self.updates.is_some() {
                        "Refreshing..."
                    } else {
                        "Refresh"
                    },
                ),
                HubNav::DirectConnect => (
                    "Direct Connect",
                    "Join by host:port or paste an americasm://join/ invite link".to_owned(),
                    HubControlId::BtnRefreshPing,
                    if self.updates.is_some() {
                        "Refreshing..."
                    } else {
                        "Refresh"
                    },
                ),
                HubNav::Settings => (
                    "Settings & Repair",
                    "Host runtime, verified installation, launch options, and logs".to_owned(),
                    HubControlId::BtnSettingsRecheck,
                    "Re-check",
                ),
            };

            let rbw = button_width(hdc, &self.fonts, action_label, BtnKind::Secondary, self.dpi);
            let btn_h = self.s(32);
            let btn_r = mk_rect(
                hdr.right - pad - rbw,
                hdr.top + (hdr.bottom - hdr.top - btn_h) / 2,
                rbw,
                btn_h,
            );
            let text_x = hdr.left + pad;
            let text_w = (btn_r.left - text_x - self.s(12)).max(1);
            draw_text(
                hdc,
                self.fonts.title,
                COL_TEXT_PRIMARY,
                title,
                mk_rect(text_x, hdr.top + self.s(6), text_w, self.s(26)),
                single,
            );
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_MUTED,
                &sub,
                mk_rect(text_x, hdr.top + self.s(32), text_w, self.s(18)),
                single | DT_PATH_ELLIPSIS,
            );
            self.button(hdc, action_id, btn_r, action_label, BtnKind::Secondary);
        }
    }

    /// Clean, modular status / alert banner slot right above the footer (`l.status`).
    /// Preserves the exact `layout.status` seam for F05 availability alert banners & F02 actions.
    unsafe fn paint_status_slot(&mut self, hdc: *mut core::ffi::c_void, status_rect: RECT) {
        let single = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
        unsafe {
            if let Some(pending) = self.pending_alert_join.clone() {
                let vm = JoinConfirmationViewModel::from_pending(&pending);
                draw_flat_box(hdc, &status_rect, COL_BG_SURFACE, COL_ACCENT_BLUE);
                let avail_h = (status_rect.bottom - status_rect.top).max(0);
                let btn_h = self.s(26).min((avail_h - self.s(2)).max(0)).max(avail_h.min(self.s(18))).min(avail_h);
                let btn_y = status_rect.top + (avail_h - btn_h) / 2;
                let gap = self.s(6);
                let cancel_w =
                    button_width(hdc, &self.fonts, vm.cancel_label, BtnKind::Secondary, self.dpi);
                let confirm_w =
                    button_width(hdc, &self.fonts, vm.confirm_label, BtnKind::Primary, self.dpi);
                let cancel_r = mk_rect(
                    status_rect.right - self.s(6) - cancel_w,
                    btn_y,
                    cancel_w,
                    btn_h,
                );
                let confirm_r = mk_rect(cancel_r.left - gap - confirm_w, btn_y, confirm_w, btn_h);
                self.button(
                    hdc,
                    HubControlId::BtnAlertConfirmJoin(pending.alert_id),
                    confirm_r,
                    vm.confirm_label,
                    BtnKind::Primary,
                );
                self.button(
                    hdc,
                    HubControlId::BtnAlertCancelJoin(pending.alert_id),
                    cancel_r,
                    vm.cancel_label,
                    BtnKind::Secondary,
                );
                let msg_text = format!("{}: {}", vm.heading, vm.prompt);
                let msg_r = mk_rect(
                    status_rect.left + self.s(10),
                    status_rect.top,
                    (confirm_r.left - status_rect.left - self.s(18)).max(0),
                    status_rect.bottom - status_rect.top,
                );
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_PRIMARY,
                    &msg_text,
                    msg_r,
                    single | DT_END_ELLIPSIS,
                );
            } else if let Some(alert) = self.alert_tracker.active_alerts().into_iter().next() {
                let vm = AlertBannerViewModel::from_alert(&alert);
                let border = match alert.kind {
                    AvailabilityAlertKind::ServerCameOnline => COL_STATUS_OK,
                    AvailabilityAlertKind::SlotAvailable { .. } => COL_ACCENT_BLUE,
                };
                draw_flat_box(hdc, &status_rect, COL_BG_SURFACE, border);
                let avail_h = (status_rect.bottom - status_rect.top).max(0);
                let btn_h = self.s(26).min((avail_h - self.s(2)).max(0)).max(avail_h.min(self.s(18))).min(avail_h);
                let btn_y = status_rect.top + (avail_h - btn_h) / 2;
                let gap = self.s(6);
                let dismiss_w = button_width(
                    hdc,
                    &self.fonts,
                    vm.secondary_action_label,
                    BtnKind::Secondary,
                    self.dpi,
                );
                let join_w = button_width(
                    hdc,
                    &self.fonts,
                    vm.primary_action_label,
                    BtnKind::Primary,
                    self.dpi,
                );
                let dismiss_r = mk_rect(
                    status_rect.right - self.s(6) - dismiss_w,
                    btn_y,
                    dismiss_w,
                    btn_h,
                );
                let join_r = mk_rect(dismiss_r.left - gap - join_w, btn_y, join_w, btn_h);
                self.button(
                    hdc,
                    HubControlId::BtnAlertJoin(alert.alert_id),
                    join_r,
                    vm.primary_action_label,
                    BtnKind::Primary,
                );
                self.button(
                    hdc,
                    HubControlId::BtnAlertDismiss(alert.alert_id),
                    dismiss_r,
                    vm.secondary_action_label,
                    BtnKind::Secondary,
                );
                let banner_text = format!("[{}] {}", vm.badge_label, vm.title);
                let text_r = mk_rect(
                    status_rect.left + self.s(10),
                    status_rect.top,
                    (join_r.left - status_rect.left - self.s(18)).max(0),
                    status_rect.bottom - status_rect.top,
                );
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_PRIMARY,
                    &banner_text,
                    text_r,
                    single | DT_END_ELLIPSIS,
                );
            } else if !self.status_line.is_empty() {
                draw_text(
                    hdc,
                    self.fonts.small,
                    if self.status_is_error {
                        COL_STATUS_DANGER
                    } else {
                        COL_TEXT_SECONDARY
                    },
                    &self.status_line,
                    status_rect,
                    single | DT_END_ELLIPSIS,
                );
            }
        }
    }

    unsafe fn paint_home(
        &mut self,
        hdc: *mut core::ffi::c_void,
        shell: &theme::LauncherShellLayout,
    ) {
        let reveal_y = self.anim.tab_reveal_offset_px();
        let mut body = shell.content_body;
        body.top = (body.top + reveal_y).min(body.bottom);
        let home = theme::compute_home_layout(body, self.dpi);
        let single = DT_LEFT | DT_VCENTER | DT_SINGLELINE;

        unsafe {
            // 1. Mashup C Breathing Hero Banner (`docs/media/banner.jpg` 2000x624 unobstructed right
            // coastal scene, cached GDI+ HighQualityBicubic HBITMAP, solid-to-transparent left scrim, 8px radius)
            let hero = to_rect(home.hero_card);
            let rad = self.s(8);
            draw_rounded_box(hdc, &hero, COL_BG_INSET, COL_BORDER, rad);
            let art_r = to_rect(home.hero_artwork);
            let art_w = (art_r.right - art_r.left).max(1);
            let art_h = (art_r.bottom - art_r.top).max(1);
            // Position the unobstructed right coastal art (`x = 900..2000` of 2000x624) on the right
            // ~68% of the banner so it is ALWAYS downsampled and never collides with left Hero copy.
            let scene_left = art_r.left + (art_w * 32) / 100;
            let scene_w = (art_r.right - scene_left).max(1);
            let saved_hero = SaveDC(hdc);
            let rgn = CreateRoundRectRgn(
                hero.left + 1,
                hero.top + 1,
                hero.right,
                hero.bottom,
                rad * 2,
                rad * 2,
            );
            if !rgn.is_null() {
                SelectClipRgn(hdc, rgn);
            }
            fill_solid(hdc, &art_r, theme::COL_HERO_SCRIM);
            let cache_hit = self
                .cached_hero_bmp
                .as_ref()
                .is_some_and(|c| c.dst_w == scene_w && c.dst_h == art_h && !c.hbitmap.is_null());
            if !cache_hit
                && let Some(src) = hero_cover_image()
            {
                // Unobstructed coastal artwork starts right after the baked-in left logo panel (`x >= 900`).
                let region_x = ((src.width * 45) / 100).min(src.width.saturating_sub(1));
                let region_w = (src.width - region_x).max(1);
                let (sx, sy, sw, sh) = compute_cover_crop_in_region(
                    LayoutRect::new(region_x, 0, region_w, src.height),
                    (scene_w, art_h),
                    (0.50, 0.52),
                );
                if let Some(scaled) = scale_image_bicubic_bgra(src, sx, sy, sw, sh, scene_w, art_h) {
                    let hbmp = create_hbitmap_from_bgra(hdc, &scaled);
                    if !hbmp.is_null() {
                        self.cached_hero_bmp = Some(CachedHeroBitmap {
                            dst_w: scene_w,
                            dst_h: art_h,
                            hbitmap: hbmp,
                        });
                    }
                }
            }
            let drew_hero = if let Some(ref cached) = self.cached_hero_bmp
                && cached.dst_w == scene_w
                && cached.dst_h == art_h
                && !cached.hbitmap.is_null()
            {
                let mem = CreateCompatibleDC(hdc);
                if !mem.is_null() {
                    let old = SelectObject(mem, cached.hbitmap);
                    let ok = BitBlt(hdc, scene_left, art_r.top, scene_w, art_h, mem, 0, 0, SRCCOPY) != 0;
                    SelectObject(mem, old);
                    DeleteDC(mem);
                    ok
                } else {
                    false
                }
            } else {
                cover::draw(hdc, art_r)
            };
            if drew_hero {
                paint_alpha_scrim(hdc, art_r, theme::COL_HERO_SCRIM, true);
                paint_alpha_scrim(hdc, art_r, theme::COL_HERO_SCRIM, false);
            }
            RestoreDC(hdc, saved_hero);
            if !rgn.is_null() {
                DeleteObject(rgn);
            }
            draw_rounded_outline(hdc, &hero, COL_BORDER, rad);

            // Clean Mashup C Hero stack: lime eyebrow + bold Play title + live stats + CTAs
            draw_text(
                hdc,
                self.fonts.micro,
                COL_ACCENT_LIME,
                "AMERICASM 2.0",
                to_rect(home.hero_pills),
                single | DT_END_ELLIPSIS,
            );

            let live = summarize_hub_live(&self.all_entries);
            let summary_line = if live.online_servers > 0 {
                let s_word = if live.online_servers == 1 {
                    "server"
                } else {
                    "servers"
                };
                let p_word = if live.total_players == 1 {
                    "player"
                } else {
                    "players"
                };
                format!(
                    "{} {s_word} online · {} {p_word} active right now",
                    live.online_servers, live.total_players
                )
            } else if self.updates.is_some() {
                "Scanning Internet and LAN servers in the background...".to_owned()
            } else {
                "Isolated multiplayer ready · Singleplayer saves stay untouched".to_owned()
            };

            draw_text(
                hdc,
                self.fonts.hero,
                COL_TEXT_PRIMARY,
                "Play AmericasM",
                to_rect(home.hero_title),
                single | DT_END_ELLIPSIS,
            );
            draw_text(
                hdc,
                self.fonts.body,
                COL_TEXT_SECONDARY,
                &summary_line,
                to_rect(home.hero_subtitle),
                single | DT_END_ELLIPSIS,
            );

            let actions_r = to_rect(home.hero_actions);
            let btn_h = actions_r.bottom - actions_r.top;
            let play_label = "▶  Play";
            let play_w = button_width(hdc, &self.fonts, play_label, BtnKind::Primary, self.dpi)
                .max(self.s(144));
            let play_r = mk_rect(actions_r.left, actions_r.top, play_w, btn_h);
            self.button(hdc, HubControlId::BtnHomePlay, play_r, play_label, BtnKind::Primary);

            let recent = most_recent_hub_server(&self.all_entries).cloned();
            let (sec_id, sec_label) = match recent {
                Some(ref r) => (
                    HubControlId::BtnHomeResume,
                    format!("Resume {}", r.display_name()),
                ),
                None => (HubControlId::NavServers, "Browse Servers".to_owned()),
            };
            let avail_sec_w = (actions_r.right - (play_r.right + self.s(12))).max(0);
            let sec_w = button_width(hdc, &self.fonts, &sec_label, BtnKind::Secondary, self.dpi)
                .min(avail_sec_w);
            if sec_w >= self.s(96) {
                let sec_r = mk_rect(play_r.right + self.s(12), actions_r.top, sec_w, btn_h);
                self.button(hdc, sec_id, sec_r, &sec_label, BtnKind::Secondary);
            }

            // 2. Mashup C Unified Calm Patch Notes Card (header tabs + full-width scrollable notes)
            let card = to_rect(home.news_card);
            let hdr = to_rect(home.news_header);
            draw_flat_box(hdc, &card, COL_BG_SURFACE, COL_BORDER);
            draw_hline(hdc, card.left + 1, card.right - 1, hdr.bottom - 1, COL_BORDER_SUBTLE);

            let pad_x = self.s(20);
            let hdr_h = (hdr.bottom - hdr.top).max(1);
            let heading_w = measure_text(hdc, self.fonts.section, "Patch Notes");
            draw_text(
                hdc,
                self.fonts.section,
                COL_TEXT_PRIMARY,
                "Patch Notes",
                mk_rect(hdr.left + pad_x, hdr.top, heading_w + self.s(6), hdr_h),
                single,
            );
            let mut left_x = hdr.left + pad_x + heading_w + self.s(10);
            let ver_w = paint_pill(
                hdc,
                self.fonts.micro,
                self.dpi,
                (left_x, hdr.top + (hdr_h - self.s(20)) / 2, self.s(20)),
                "2.0",
                PillStyle {
                    fill: COL_BG_PILL_PLAY,
                    border: COL_ACCENT_PLAY,
                    text: COL_ACCENT_LIME,
                },
            );
            left_x += ver_w + self.s(8);

            let src = self.news_feed.source;
            if src != NewsSource::BuiltIn {
                let (sf, sb, st) = match src {
                    NewsSource::Live => (COL_BG_PILL_OK, COL_STATUS_OK, COL_STATUS_OK),
                    NewsSource::Cached => (COL_BG_PILL_ACCENT, COL_ACCENT_BLUE, COL_ACCENT_BLUE),
                    NewsSource::BuiltIn => (COL_BG_SURFACE, COL_BORDER, COL_TEXT_MUTED),
                };
                let sw = paint_pill(
                    hdc,
                    self.fonts.micro,
                    self.dpi,
                    (left_x, hdr.top + (hdr_h - self.s(20)) / 2, self.s(20)),
                    src.badge_label(),
                    PillStyle {
                        fill: sf,
                        border: sb,
                        text: st,
                    },
                );
                left_x += sw + self.s(8);
            }

            // Right-aligned release switcher tabs + quiet Refresh action inside the header bar
            let items = self.news_feed.items.clone();
            let news_btn_label = if self.news_updates.is_some() {
                "Checking..."
            } else {
                "Refresh"
            };
            let nbw = button_width(hdc, &self.fonts, news_btn_label, BtnKind::Ghost, self.dpi);
            let mut right_x = hdr.right - pad_x;
            let tab_h = self.s(28).min(hdr_h);
            let tab_y = hdr.top + (hdr_h - tab_h) / 2;
            if right_x - nbw >= left_x + self.s(8) {
                self.button(
                    hdc,
                    HubControlId::BtnRefreshNews,
                    mk_rect(right_x - nbw, tab_y, nbw, tab_h),
                    news_btn_label,
                    BtnKind::Ghost,
                );
                right_x -= nbw + self.s(6);
            }
            for idx in (0..items.len().min(3)).rev() {
                let item = &items[idx];
                let lbl = if !item.version.is_empty() {
                    item.version.as_str()
                } else {
                    item.tag.as_str()
                };
                let selected = idx == self.selected_news;
                let tab_font = if selected {
                    self.fonts.body_bold
                } else {
                    self.fonts.small
                };
                let tw = (measure_text(hdc, tab_font, lbl) + self.s(22)).max(self.s(52));
                if right_x - tw < left_x + self.s(6) {
                    continue;
                }
                let tr = mk_rect(right_x - tw, tab_y, tw, tab_h);
                let id = HubControlId::NewsCard(idx);
                let hovered = self.hovered == Some(id);
                if selected {
                    draw_flat_box(hdc, &tr, COL_BG_INSET, COL_BORDER);
                } else if hovered {
                    draw_flat_box(
                        hdc,
                        &tr,
                        theme::lerp_colorref(COL_BG_SURFACE, COL_BG_SURFACE_HOVER, self.anim.hover_eased()),
                        COL_BORDER_SUBTLE,
                    );
                }
                draw_text(
                    hdc,
                    if selected {
                        self.fonts.body_bold
                    } else {
                        self.fonts.small
                    },
                    if selected || hovered {
                        COL_TEXT_PRIMARY
                    } else {
                        COL_TEXT_SECONDARY
                    },
                    lbl,
                    tr,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                if self.is_focused(id) {
                    draw_frame(hdc, &tr, COL_ACCENT_BLUE, 1);
                }
                self.hits.push(HubHitRegion { id, rect: tr });
                right_x -= tw + self.s(6);
            }

            // Full-width scrollable Patch Notes reader body
            let reader = to_rect(home.news_reader);
            if let Some(active) = items.get(self.selected_news).or_else(|| items.first()) {
                let rx = reader.left + pad_x;
                let rw = (reader.right - reader.left - pad_x * 2 - self.s(14)).max(1);
                let viewport = mk_rect(
                    reader.left + 1,
                    reader.top,
                    (reader.right - reader.left - 2).max(1),
                    (reader.bottom - reader.top - 1).max(1),
                );
                let view_h = (viewport.bottom - viewport.top).max(1);
                let lines = news::build_reader_lines(active);

                let header_block_h = self.s(40);
                let bullet_indent = self.s(18);
                let mut total_h = self.s(18) + header_block_h;
                let mut heights = Vec::with_capacity(lines.len());
                for line in &lines {
                    let h = match line.kind {
                        ReaderLineKind::Summary => {
                            measure_wrapped_height(hdc, self.fonts.body, &line.text, rw)
                                + self.s(14)
                        }
                        ReaderLineKind::SectionHeading => self.s(28),
                        ReaderLineKind::Bullet => {
                            measure_wrapped_height(
                                hdc,
                                self.fonts.small,
                                &line.text,
                                (rw - bullet_indent).max(1),
                            ) + self.s(11)
                        }
                        ReaderLineKind::Spacer => self.s(12),
                    };
                    heights.push(h);
                    total_h += h;
                }
                total_h += self.s(16);
                self.news_max_scroll_px = (total_h - view_h).max(0);
                self.anim.clamp_scroll(self.news_max_scroll_px);
                self.news_scroll_px = if self.anim.enabled {
                    self.anim.scroll_px().clamp(0, self.news_max_scroll_px)
                } else {
                    self.news_scroll_px.clamp(0, self.news_max_scroll_px)
                };

                let saved = SaveDC(hdc);
                IntersectClipRect(
                    hdc,
                    viewport.left,
                    viewport.top,
                    viewport.right,
                    viewport.bottom,
                );
                let mut y = viewport.top + self.s(16) - self.news_scroll_px;
                // Release title + date on first row
                let date_w = if active.date.is_empty() {
                    0
                } else {
                    measure_text(hdc, self.fonts.small, &active.date) + self.s(16)
                };
                draw_text(
                    hdc,
                    self.fonts.title,
                    COL_TEXT_PRIMARY,
                    &active.title,
                    mk_rect(rx, y, (rw - date_w).max(1), self.s(28)),
                    single | DT_END_ELLIPSIS,
                );
                if date_w > 0 {
                    draw_text(
                        hdc,
                        self.fonts.small,
                        COL_TEXT_MUTED,
                        &active.date,
                        mk_rect(rx + rw - date_w, y, date_w, self.s(28)),
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                    );
                }
                y += header_block_h;

                for (line, line_h) in lines.iter().zip(&heights) {
                    let row_bottom = y + *line_h;
                    if row_bottom >= viewport.top && y <= viewport.bottom {
                        match line.kind {
                            ReaderLineKind::Summary => {
                                draw_text(
                                    hdc,
                                    self.fonts.body,
                                    COL_TEXT_SECONDARY,
                                    &line.text,
                                    mk_rect(rx, y, rw, *line_h),
                                    DT_LEFT | DT_WORDBREAK,
                                );
                            }
                            ReaderLineKind::SectionHeading => {
                                draw_text(
                                    hdc,
                                    self.fonts.micro,
                                    COL_TEXT_MUTED,
                                    &line.text.to_ascii_uppercase(),
                                    mk_rect(rx, y, rw, *line_h),
                                    single | DT_END_ELLIPSIS,
                                );
                            }
                            ReaderLineKind::Bullet => {
                                let dot = self.s(5);
                                fill_solid(
                                    hdc,
                                    &mk_rect(rx + self.s(2), y + self.s(7), dot, dot),
                                    COL_STATUS_OK,
                                );
                                draw_text(
                                    hdc,
                                    self.fonts.small,
                                    COL_TEXT_PRIMARY,
                                    &line.text,
                                    mk_rect(
                                        rx + bullet_indent,
                                        y,
                                        (rw - bullet_indent).max(1),
                                        *line_h,
                                    ),
                                    DT_LEFT | DT_WORDBREAK,
                                );
                            }
                            ReaderLineKind::Spacer => {}
                        }
                    }
                    y = row_bottom;
                }
                RestoreDC(hdc, saved);

                if self.news_max_scroll_px > 0 {
                    let track = mk_rect(
                        reader.right - self.s(10),
                        viewport.top + self.s(8),
                        self.s(4),
                        (view_h - self.s(16)).max(1),
                    );
                    fill_solid(hdc, &track, COL_BORDER_SUBTLE);
                    let track_h = (track.bottom - track.top).max(1);
                    let thumb_h = ((track_h * view_h) / total_h.max(1))
                        .clamp(self.s(22).min(track_h), track_h);
                    let thumb_y = track.top
                        + ((track_h - thumb_h) * self.news_scroll_px)
                            / self.news_max_scroll_px.max(1);
                    fill_solid(
                        hdc,
                        &mk_rect(track.left, thumb_y, self.s(4), thumb_h),
                        COL_TEXT_MUTED,
                    );
                }
            }
        }
    }

    unsafe fn paint_server_icon(
        &self,
        hdc: *mut core::ffi::c_void,
        rect: RECT,
        entry: &HubServerEntry,
        border_col: COLORREF,
    ) {
        let drawn_remote = entry
            .icon_url
            .as_deref()
            .and_then(|u| self.decoded_media.get(u))
            .and_then(|opt| opt.as_ref())
            .is_some_and(|img| unsafe { draw_decoded_image(hdc, rect, img) });
        unsafe {
            if !drawn_remote {
                let badge = media::monogram_for_server(entry.display_name(), &entry.endpoint);
                draw_flat_box(hdc, &rect, badge.bg_color, border_col);
                let font = if rect.right - rect.left >= self.s(48) {
                    self.fonts.title
                } else {
                    self.fonts.body_bold
                };
                draw_text(
                    hdc,
                    font,
                    badge.fg_color,
                    &badge.initials,
                    rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            } else {
                draw_frame(hdc, &rect, border_col, 1);
            }
        }
    }

    unsafe fn paint_server_detail(
        &mut self,
        hdc: *mut core::ffi::c_void,
        shell: &theme::LauncherShellLayout,
    ) {
        let Some(entry) = self.active_detail_server().cloned() else {
            self.detail_endpoint = None;
            return;
        };
        let mut body = shell.content_body;
        body.top = (body.top + self.anim.tab_reveal_offset_px()).min(body.bottom);
        let d = theme::compute_server_detail_layout(body, self.dpi);
        let single = DT_LEFT | DT_VCENTER | DT_SINGLELINE;

        unsafe {
            // 1. Top back bar (`← Back to Servers` + `Copy address`)
            let back_r = to_rect(d.back_bar);
            let back_lbl = "← Back to Servers";
            let back_w = button_width(hdc, &self.fonts, back_lbl, BtnKind::Ghost, self.dpi);
            self.button(
                hdc,
                HubControlId::DetailBack,
                mk_rect(back_r.left, back_r.top, back_w, back_r.bottom - back_r.top),
                back_lbl,
                BtnKind::Ghost,
            );
            let copy_lbl = "Copy address";
            let copy_w = button_width(hdc, &self.fonts, copy_lbl, BtnKind::Secondary, self.dpi);
            if back_r.right - copy_w > back_r.left + back_w + self.s(8) {
                self.button(
                    hdc,
                    HubControlId::DetailCopyAddress,
                    mk_rect(
                        back_r.right - copy_w,
                        back_r.top,
                        copy_w,
                        back_r.bottom - back_r.top,
                    ),
                    copy_lbl,
                    BtnKind::Secondary,
                );
            }

            // 2. Full-width Server Banner (remote banner_url w/ HALFTONE or built-in cover fallback)
            let banner = to_rect(d.banner);
            draw_flat_box(hdc, &banner, COL_BG_INSET, COL_BORDER);
            let banner_inner = mk_rect(
                banner.left + 1,
                banner.top + 1,
                (banner.right - banner.left - 2).max(1),
                (banner.bottom - banner.top - 2).max(1),
            );
            let drew_banner = entry
                .banner_url
                .as_deref()
                .and_then(|u| self.decoded_media.get(u))
                .and_then(|opt| opt.as_ref())
                .is_some_and(|img| draw_decoded_image(hdc, banner_inner, img));
            if !drew_banner {
                let _ = cover::draw(hdc, banner_inner);
            }
            paint_alpha_scrim(hdc, banner_inner, theme::COL_HERO_SCRIM, false);
            draw_frame(hdc, &banner, COL_BORDER, 1);

            // 3. Identity & Actions Row + Overlapping 60x60 Server Icon
            let hero_r = to_rect(d.hero_row);
            draw_hline(hdc, hero_r.left, hero_r.right, hero_r.bottom - 1, COL_BORDER_SUBTLE);
            let icon_r = to_rect(d.icon);
            let cutout = inflate(&icon_r, self.s(3));
            fill_solid(hdc, &cutout, COL_BG_CANVAS);
            self.paint_server_icon(hdc, icon_r, &entry, COL_BORDER);

            // Right-aligned actions: ONE primary `#5B8E1C` Join Server + quiet Favorite / Watch / Apply
            let btn_h = self.s(36).min((hero_r.bottom - hero_r.top - self.s(8)).max(self.s(24)));
            let btn_y = hero_r.top + ((hero_r.bottom - hero_r.top) - btn_h) / 2;
            let mut rx = hero_r.right - self.s(8);

            let join_lbl = "Join Server";
            let join_w = button_width(hdc, &self.fonts, join_lbl, BtnKind::Primary, self.dpi)
                .max(self.s(122));
            let join_r = mk_rect(rx - join_w, btn_y, join_w, btn_h);
            self.button(hdc, HubControlId::DetailJoin, join_r, join_lbl, BtnKind::Primary);
            rx = join_r.left - self.s(8);

            let is_watched = self
                .watched_endpoints
                .iter()
                .any(|e| e.eq_ignore_ascii_case(&entry.endpoint));
            let watch_lbl = if is_watched { "Watching" } else { "Watch" };
            let watch_w = button_width(hdc, &self.fonts, watch_lbl, BtnKind::Secondary, self.dpi);
            if rx - watch_w > icon_r.right + self.s(220) {
                self.button(
                    hdc,
                    HubControlId::DetailWatch,
                    mk_rect(rx - watch_w, btn_y, watch_w, btn_h),
                    watch_lbl,
                    BtnKind::Secondary,
                );
                rx -= watch_w + self.s(8);
            }

            let is_whitelist = entry
                .tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case("whitelist"));
            if is_whitelist {
                let apply_lbl = "Apply";
                let apply_w =
                    button_width(hdc, &self.fonts, apply_lbl, BtnKind::Secondary, self.dpi);
                if rx - apply_w > icon_r.right + self.s(220) {
                    self.button(
                        hdc,
                        HubControlId::DetailApply,
                        mk_rect(rx - apply_w, btn_y, apply_w, btn_h),
                        apply_lbl,
                        BtnKind::Secondary,
                    );
                    rx -= apply_w + self.s(8);
                }
            }

            let fav_lbl = if entry.favorite { "★ Favorited" } else { "☆ Favorite" };
            let fav_w = button_width(hdc, &self.fonts, fav_lbl, BtnKind::Secondary, self.dpi);
            if rx - fav_w > icon_r.right + self.s(200) {
                self.button(
                    hdc,
                    HubControlId::DetailFavorite,
                    mk_rect(rx - fav_w, btn_y, fav_w, btn_h),
                    fav_lbl,
                    BtnKind::Secondary,
                );
                rx -= fav_w + self.s(12);
            }

            // Server Name + Live Telemetry left of action buttons
            let title_x = icon_r.right + self.s(16);
            let title_w = (rx - title_x).max(self.s(80));
            draw_text(
                hdc,
                self.fonts.title,
                COL_TEXT_PRIMARY,
                entry.display_name(),
                mk_rect(title_x, hero_r.top + self.s(12), title_w, self.s(28)),
                single | DT_END_ELLIPSIS,
            );
            let players_str = match entry.players {
                Some((cur, max)) => format!("{cur} / {max} players"),
                None => "Live status pending".to_owned(),
            };
            let ping_str = match (entry.online, entry.ping_ms) {
                (Some(true), Some(ms)) => format!("{ms} ms"),
                (Some(false), _) => "Offline".to_owned(),
                _ => "Listed".to_owned(),
            };
            let mode_str = if entry.gamemode.is_empty() {
                "Multiplayer"
            } else {
                entry.gamemode.as_str()
            };
            let stats_line = format!("{players_str}  ·  {ping_str}  ·  {mode_str}");
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_SECONDARY,
                &stats_line,
                mk_rect(title_x, hero_r.top + self.s(42), title_w, self.s(20)),
                single | DT_END_ELLIPSIS,
            );

            // 4. Calm 2-Column Body: About (left) + Server Info & Links (right)
            let about = to_rect(d.about_col);
            draw_text(
                hdc,
                self.fonts.section,
                COL_TEXT_PRIMARY,
                "About",
                mk_rect(about.left, about.top, about.right - about.left, self.s(24)),
                single,
            );
            let desc_text = entry
                .description
                .as_deref()
                .and_then(media::sanitize_server_description)
                .unwrap_or_else(|| {
                    format!(
                        "{} is an AmericasM 2.0 {} server. Join with one click — your singleplayer saves stay completely untouched.",
                        entry.display_name(),
                        mode_str
                    )
                });
            let desc_w = (about.right - about.left).max(1);
            let desc_h = measure_wrapped_height(hdc, self.fonts.body, &desc_text, desc_w)
                .min((about.bottom - about.top - self.s(64)).max(self.s(24)));
            draw_text(
                hdc,
                self.fonts.body,
                COL_TEXT_SECONDARY,
                &desc_text,
                mk_rect(about.left, about.top + self.s(32), desc_w, desc_h),
                DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS,
            );

            // Quiet Tag Chips
            let tag_y = about.top + self.s(44) + desc_h;
            if tag_y + self.s(24) <= about.bottom {
                let mut tx = about.left;
                let display_tags: Vec<&str> = if entry.tags.is_empty() {
                    vec![mode_str, if entry.lan { "LAN" } else { "AmericasM 2.0" }]
                } else {
                    entry.tags.iter().map(String::as_str).take(6).collect()
                };
                for tag in display_tags {
                    let tw = measure_text(hdc, self.fonts.small, tag) + self.s(18);
                    if tx + tw > about.right {
                        break;
                    }
                    let tr = mk_rect(tx, tag_y, tw, self.s(24));
                    draw_flat_box(hdc, &tr, COL_BG_SURFACE, COL_BORDER);
                    draw_text(
                        hdc,
                        self.fonts.small,
                        COL_TEXT_SECONDARY,
                        tag,
                        tr,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                    tx += tw + self.s(8);
                }
            }

            // Right Info Column separated by crisp vertical hairline
            let info = to_rect(d.info_col);
            draw_vline(hdc, info.left - self.s(14), info.top, info.bottom, COL_BORDER_SUBTLE);
            draw_text(
                hdc,
                self.fonts.section,
                COL_TEXT_PRIMARY,
                "Server Info",
                mk_rect(info.left, info.top, info.right - info.left, self.s(24)),
                single,
            );
            let info_w = (info.right - info.left).max(1);
            let mut iy = info.top + self.s(34);
            let access_str = if is_whitelist { "Whitelist" } else { "Open" };
            let net_str = if entry.lan { "Local LAN" } else { "Public Directory" };
            for (k, v, is_mono) in [
                ("Address", entry.endpoint.as_str(), true),
                ("Mode", mode_str, false),
                ("Network", net_str, false),
                ("Access", access_str, false),
            ] {
                if iy + self.s(22) > info.bottom {
                    break;
                }
                let kw = self.s(74);
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_MUTED,
                    k,
                    mk_rect(info.left, iy, kw, self.s(20)),
                    single,
                );
                draw_text(
                    hdc,
                    if is_mono {
                        self.fonts.mono
                    } else {
                        self.fonts.small
                    },
                    COL_TEXT_PRIMARY,
                    v,
                    mk_rect(info.left + kw, iy, (info_w - kw).max(1), self.s(20)),
                    DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                iy += self.s(24);
            }

            // Validated Website & Discord External Link Buttons
            let valid_site = entry.website.as_deref().and_then(media::validate_website_url);
            let valid_discord = entry
                .discord
                .as_deref()
                .and_then(media::validate_discord_invite_url);
            if (valid_site.is_some() || valid_discord.is_some()) && iy + self.s(46) <= info.bottom {
                iy += self.s(8);
                draw_hline(hdc, info.left, info.right, iy, COL_BORDER_SUBTLE);
                iy += self.s(12);
                if valid_site.is_some() && iy + self.s(32) <= info.bottom {
                    self.button(
                        hdc,
                        HubControlId::DetailWebsite,
                        mk_rect(info.left, iy, info_w, self.s(32)),
                        "Open Website ↗",
                        BtnKind::Secondary,
                    );
                    iy += self.s(40);
                }
                if valid_discord.is_some() && iy + self.s(32) <= info.bottom {
                    self.button(
                        hdc,
                        HubControlId::DetailDiscord,
                        mk_rect(info.left, iy, info_w, self.s(32)),
                        "Join Discord ↗",
                        BtnKind::Secondary,
                    );
                }
            }
        }
    }

    unsafe fn paint_servers(
        &mut self,
        hdc: *mut core::ffi::c_void,
        w: i32,
        h: i32,
        shell: &theme::LauncherShellLayout,
    ) {
        if self.detail_endpoint.is_some() {
            unsafe { self.paint_server_detail(hdc, shell) };
            return;
        }
        let l = self.layout(w, h);
        let pad_left = shell.content_body.left;
        let single = DT_LEFT | DT_VCENTER | DT_SINGLELINE;

        unsafe {
            // Filter Tabs
            let tab_h = self.s(34);
            draw_hline(
                hdc,
                pad_left,
                l.search.left - self.s(14),
                l.tabs_y + tab_h - 1,
                COL_BORDER_SUBTLE,
            );
            let mut x = pad_left - self.s(7);
            for (id, label, tab, ci) in [
                (HubControlId::TabAll, "All", HubTab::All, 0usize),
                (HubControlId::TabInternet, "Internet", HubTab::Internet, 1),
                (HubControlId::TabLan, "LAN", HubTab::Lan, 2),
                (
                    HubControlId::TabFavorites,
                    "Favorites",
                    HubTab::Favorites,
                    3,
                ),
                (HubControlId::TabRecents, "Recent", HubTab::Recents, 4),
            ] {
                let count = self.tab_counts[ci].to_string();
                let lw = measure_text(hdc, self.fonts.body_bold, label);
                let cwid = measure_text(hdc, self.fonts.small, &count);
                let tw = self.s(7) + lw + self.s(6) + cwid + self.s(7);
                let r = mk_rect(x, l.tabs_y, tw, tab_h);
                let active = self.tab == tab;
                let hovered = self.hovered == Some(id);
                if hovered && !active {
                    fill_solid(hdc, &mk_rect(r.left, r.top, tw, tab_h - 1), COL_BG_SURFACE);
                }
                draw_text(
                    hdc,
                    self.fonts.body_bold,
                    if active || hovered {
                        COL_TEXT_PRIMARY
                    } else {
                        COL_TEXT_SECONDARY
                    },
                    label,
                    mk_rect(x + self.s(7), r.top, lw + 2, tab_h),
                    single,
                );
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_MUTED,
                    &count,
                    mk_rect(x + self.s(7) + lw + self.s(6), r.top, cwid + 2, tab_h),
                    single,
                );
                if active {
                    fill_solid(
                        hdc,
                        &mk_rect(
                            x + self.s(7),
                            r.bottom - self.s(2),
                            tw - self.s(14),
                            self.s(2),
                        ),
                        COL_ACCENT_PLAY,
                    );
                }
                if self.is_focused(id) {
                    draw_frame(hdc, &r, COL_ACCENT_BLUE, 1);
                }
                self.hits.push(HubHitRegion { id, rect: r });
                x += tw + self.s(4);
            }

            // Search box
            self.edit_frame(hdc, &l.search, HubControlId::EditSearch, self.search_edit);
            draw_text(
                hdc,
                self.fonts.icon_small,
                COL_TEXT_MUTED,
                ICON_SEARCH,
                mk_rect(
                    l.search.left + self.s(10),
                    l.search.top,
                    self.s(18),
                    l.search.bottom - l.search.top,
                ),
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HubHitRegion {
                id: HubControlId::EditSearch,
                rect: l.search,
            });

            // Server table
            draw_flat_box(hdc, &l.list, COL_BG_INSET, COL_BORDER);
            let row_h = self.s(HUB_ROW_H);
            let total = self.filtered_entries.len();
            if total == 0 {
                let query = self.search_query.trim();
                let msg = if self.updates.is_some() && self.all_entries.is_empty() {
                    "Looking for Internet and LAN servers...".to_owned()
                } else if !query.is_empty() {
                    format!("No servers match \"{query}\".")
                } else {
                    match self.tab {
                        HubTab::Favorites => {
                            "No favorites yet. Click the star next to a server to add it."
                        }
                        HubTab::Recents => "Servers you join will show up here.",
                        HubTab::Internet => {
                            "No Internet listings. Refresh or enter a server address."
                        }
                        HubTab::Lan => {
                            "No LAN servers found. Check the game port or use Direct Connect."
                        }
                        HubTab::All => "Enter a server address below to connect.",
                    }
                    .to_owned()
                };
                draw_text(
                    hdc,
                    self.fonts.body,
                    COL_TEXT_MUTED,
                    &msg,
                    inflate(&l.list, -self.s(16)),
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            } else {
                let vis_rows = self.visible_server_rows_for_list(l.list);
                let scrollable = total > vis_rows;
                let sb_w = if scrollable { self.s(12) } else { 0 };
                let chev_w = self.s(18);
                let star_w = self.s(30);
                let stat_w = self.s(76);
                let chev_x = l.list.right - 1 - sb_w - self.s(10) - chev_w;
                let star_x = chev_x - self.s(4) - star_w;
                let ping_x = star_x - self.s(8) - stat_w;
                let players_x = ping_x - self.s(8) - stat_w;
                let mode_x = players_x - self.s(118);
                let icon_sz = self.s(36).min((row_h - self.s(10)).max(self.s(20)));
                let icon_x = l.list.left + 1 + self.s(12);
                let server_x = icon_x + icon_sz + self.s(12);
                let name_w = (mode_x - server_x - self.s(12)).max(self.s(40));
                let numeric = DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
                for (title, left, width, flags) in [
                    ("Server", server_x, name_w, single),
                    ("Mode", mode_x, players_x - mode_x, single),
                    ("Players", players_x, stat_w, numeric),
                    ("Ping", ping_x, stat_w, numeric),
                ] {
                    draw_text(
                        hdc,
                        self.fonts.small,
                        COL_TEXT_MUTED,
                        title,
                        mk_rect(left, l.list.top - self.s(24), width, self.s(20)),
                        flags,
                    );
                }
                let entries = self.filtered_entries.clone();
                let clamped_scroll = self.scroll.min(total.saturating_sub(vis_rows));
                let end = (clamped_scroll + vis_rows).min(total);
                for (vis, idx) in (clamped_scroll..end).enumerate() {
                    let e = &entries[idx];
                    if let Some(ref icon_url) = e.icon_url {
                        self.ensure_media_loaded(icon_url);
                    }
                    let row = mk_rect(
                        l.list.left + 1,
                        l.list.top + 1 + (vis as i32) * row_h,
                        (l.list.right - l.list.left) - 2 - sb_w,
                        row_h,
                    );
                    let selected = self
                        .selected_endpoint
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&e.endpoint));
                    let row_hovered = matches!(
                        self.hovered,
                        Some(HubControlId::RowSelect(i) | HubControlId::RowFavToggle(i)) if i == idx
                    );
                    let bg = if selected {
                        COL_BG_SURFACE_HOVER
                    } else if row_hovered {
                        theme::lerp_colorref(COL_BG_INSET, COL_BG_SURFACE, self.anim.hover_eased())
                    } else {
                        COL_BG_INSET
                    };
                    fill_solid(hdc, &row, bg);
                    if vis > 0 {
                        draw_hline(hdc, row.left, row.right, row.top, COL_BORDER_SUBTLE);
                    }

                    // Crisp 36x36 Server Icon (decoded icon_url or deterministic monogram badge)
                    let icon_r = mk_rect(icon_x, row.top + (row_h - icon_sz) / 2, icon_sz, icon_sz);
                    self.paint_server_icon(hdc, icon_r, e, COL_BORDER);

                    let star = mk_rect(star_x, row.top, star_w, row_h);
                    let star_hovered = self.hovered == Some(HubControlId::RowFavToggle(idx));
                    draw_text(
                        hdc,
                        self.fonts.icon,
                        if e.favorite {
                            COL_STATUS_WARN
                        } else if star_hovered {
                            COL_TEXT_SECONDARY
                        } else {
                            COL_TEXT_MUTED
                        },
                        if e.favorite {
                            ICON_STAR_FILL
                        } else {
                            ICON_STAR
                        },
                        star,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                    draw_text(
                        hdc,
                        self.fonts.body,
                        if row_hovered || selected {
                            COL_TEXT_SECONDARY
                        } else {
                            COL_TEXT_MUTED
                        },
                        "›",
                        mk_rect(chev_x, row.top, chev_w, row_h),
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    let ping_r = mk_rect(ping_x, row.top, stat_w, row_h);
                    let players_r = mk_rect(players_x, row.top, stat_w, row_h);
                    let mode_r = mk_rect(mode_x, row.top, (players_x - mode_x - self.s(8)).max(1), row_h);
                    draw_text(
                        hdc,
                        self.fonts.body,
                        COL_TEXT_SECONDARY,
                        if e.gamemode.is_empty() {
                            "—"
                        } else {
                            &e.gamemode
                        },
                        mode_r,
                        single | DT_END_ELLIPSIS,
                    );
                    if e.name.trim().is_empty() {
                        draw_text(
                            hdc,
                            self.fonts.mono,
                            COL_TEXT_PRIMARY,
                            &e.endpoint,
                            mk_rect(server_x, row.top, name_w, row_h),
                            single | DT_END_ELLIPSIS,
                        );
                    } else {
                        let snippet = e
                            .description
                            .as_deref()
                            .and_then(media::sanitize_server_description)
                            .unwrap_or_else(|| e.endpoint.clone());
                        draw_text(
                            hdc,
                            self.fonts.body_bold,
                            COL_TEXT_PRIMARY,
                            e.display_name(),
                            mk_rect(server_x, row.top + self.s(8), name_w, self.s(19)),
                            single | DT_END_ELLIPSIS,
                        );
                        draw_text(
                            hdc,
                            self.fonts.small,
                            COL_TEXT_MUTED,
                            &snippet,
                            mk_rect(server_x, row.top + self.s(28), name_w, self.s(18)),
                            single | DT_END_ELLIPSIS,
                        );
                    }

                    let (players, players_col) = match e.players {
                        Some((cur, max)) => (format!("{cur} / {max}"), COL_TEXT_PRIMARY),
                        None => ("—".to_owned(), COL_TEXT_MUTED),
                    };
                    draw_text(
                        hdc,
                        self.fonts.body_bold,
                        players_col,
                        &players,
                        players_r,
                        numeric,
                    );
                    let (ping, ping_col) = match (e.online, e.ping_ms) {
                        (Some(true), Some(ms)) => (
                            format!("{ms} ms"),
                            if ms <= 60 {
                                COL_STATUS_OK
                            } else if ms <= 140 {
                                COL_STATUS_WARN
                            } else {
                                COL_STATUS_DANGER
                            },
                        ),
                        (Some(false), _) => ("No reply".to_owned(), COL_TEXT_MUTED),
                        _ if e.listed => ("Listed".to_owned(), COL_TEXT_MUTED),
                        _ => ("—".to_owned(), COL_TEXT_MUTED),
                    };
                    draw_text(hdc, self.fonts.body_bold, ping_col, &ping, ping_r, numeric);

                    self.hits.push(HubHitRegion {
                        id: HubControlId::RowSelect(idx),
                        rect: row,
                    });
                    self.hits.push(HubHitRegion {
                        id: HubControlId::RowFavToggle(idx),
                        rect: star,
                    });
                }
                if scrollable {
                    let track = mk_rect(
                        l.list.right - self.s(9),
                        l.list.top + self.s(4),
                        self.s(4),
                        (l.list.bottom - l.list.top - self.s(8)).max(1),
                    );
                    fill_solid(hdc, &track, COL_BORDER_SUBTLE);
                    let track_h = (track.bottom - track.top).max(1);
                    let thumb_h =
                        ((track_h * vis_rows as i32) / total as i32).clamp(self.s(20).min(track_h), track_h);
                    let max_scroll = (total - vis_rows) as i32;
                    let thumb_y =
                        track.top + ((track_h - thumb_h) * clamped_scroll as i32) / max_scroll.max(1);
                    fill_solid(
                        hdc,
                        &mk_rect(track.left, thumb_y, self.s(4), thumb_h),
                        COL_TEXT_MUTED,
                    );
                }
            }

            // Quick Direct Connect strip below table
            draw_text(
                hdc,
                self.fonts.micro,
                COL_TEXT_MUTED,
                "DIRECT CONNECT",
                mk_rect(pad_left, l.addr_label_y, self.s(260), self.s(14)),
                DT_LEFT | DT_SINGLELINE,
            );
            self.edit_frame(hdc, &l.addr, HubControlId::EditDirect, self.direct_edit);
            self.hits.push(HubHitRegion {
                id: HubControlId::EditDirect,
                rect: l.addr,
            });

            let series_hovered = self.hovered == Some(HubControlId::CheckSeriesS);
            let cy = l.series.top + (l.series.bottom - l.series.top) / 2;
            paint_checkbox(
                hdc,
                &self.fonts,
                self.dpi,
                l.series.left + self.s(6),
                cy,
                self.series_s_mode,
                series_hovered,
            );
            draw_text(
                hdc,
                self.fonts.body,
                COL_TEXT_PRIMARY,
                "Series S mode",
                mk_rect(
                    l.series.left + self.s(34),
                    l.series.top,
                    l.series.right - l.series.left - self.s(34),
                    l.series.bottom - l.series.top,
                ),
                single,
            );
            if self.is_focused(HubControlId::CheckSeriesS) {
                draw_frame(hdc, &l.series, COL_ACCENT_BLUE, 1);
            }
            self.hits.push(HubHitRegion {
                id: HubControlId::CheckSeriesS,
                rect: l.series,
            });
        }
    }

    unsafe fn paint_direct_connect(
        &mut self,
        hdc: *mut core::ffi::c_void,
        shell: &theme::LauncherShellLayout,
    ) {
        let dc = theme::compute_direct_connect_layout(shell.content_body, self.dpi);
        let single = DT_LEFT | DT_VCENTER | DT_SINGLELINE;

        unsafe {
            // Connect Card
            let card = to_rect(dc.connect_card);
            draw_flat_box(hdc, &card, COL_BG_SURFACE, COL_BORDER);
            fill_solid(
                hdc,
                &mk_rect(card.left + 1, card.top + 1, card.right - card.left - 2, self.s(2)),
                COL_ACCENT_PLAY,
            );
            let inner_x = card.left + self.s(18);
            let inner_w = card.right - card.left - self.s(36);
            draw_text(
                hdc,
                self.fonts.section,
                COL_TEXT_PRIMARY,
                "Server Address or Invite Link",
                mk_rect(inner_x, card.top + self.s(14), inner_w, self.s(20)),
                single,
            );
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_MUTED,
                "Supports host:port, IPv4/IPv6, americasm://join/..., and automatic double-paste cleanup.",
                mk_rect(inner_x, card.top + self.s(34), inner_w, self.s(16)),
                single | DT_END_ELLIPSIS,
            );

            let addr_r = to_rect(dc.address_box);
            self.edit_frame(hdc, &addr_r, HubControlId::EditDirect, self.direct_edit);
            self.hits.push(HubHitRegion {
                id: HubControlId::EditDirect,
                rect: addr_r,
            });
            self.button(
                hdc,
                HubControlId::BtnConnectNow,
                to_rect(dc.connect_cta),
                "Connect",
                BtnKind::Primary,
            );

            // Live sanitized preview pill
            let hint_r = to_rect(dc.validation_hint);
            let trimmed = self.direct_addr.trim();
            if trimmed.is_empty() {
                draw_text(
                    hdc,
                    self.fonts.small,
                    COL_TEXT_MUTED,
                    "Example: play.americasm.tech:30120 or americasm://join/127.0.0.1:30120",
                    hint_r,
                    single | DT_END_ELLIPSIS,
                );
            } else {
                match sanitize_direct_connect_addr(trimmed) {
                    Ok(target) => {
                        let msg = format!("Ready to join {}", target.to_server_addr());
                        draw_text(
                            hdc,
                            self.fonts.small,
                            COL_STATUS_OK,
                            &msg,
                            hint_r,
                            single | DT_END_ELLIPSIS,
                        );
                    }
                    Err(_) => {
                        draw_text(
                            hdc,
                            self.fonts.small,
                            COL_STATUS_WARN,
                            "Enter a valid host:port or americasm://join/ link.",
                            hint_r,
                            single | DT_END_ELLIPSIS,
                        );
                    }
                }
            }

            // Series S toggle
            let series_r = to_rect(dc.series_s_toggle);
            let series_hovered = self.hovered == Some(HubControlId::CheckSeriesS);
            let cy = series_r.top + (series_r.bottom - series_r.top) / 2;
            paint_checkbox(
                hdc,
                &self.fonts,
                self.dpi,
                series_r.left + self.s(6),
                cy,
                self.series_s_mode,
                series_hovered,
            );
            draw_text(
                hdc,
                self.fonts.body,
                COL_TEXT_PRIMARY,
                "Series S mode",
                mk_rect(
                    series_r.left + self.s(34),
                    series_r.top,
                    series_r.right - series_r.left - self.s(34),
                    series_r.bottom - series_r.top,
                ),
                single,
            );
            if self.is_focused(HubControlId::CheckSeriesS) {
                draw_frame(hdc, &series_r, COL_ACCENT_BLUE, 1);
            }
            self.hits.push(HubHitRegion {
                id: HubControlId::CheckSeriesS,
                rect: series_r,
            });

            // Recent Servers History
            let rh = to_rect(dc.recents_header);
            draw_text(
                hdc,
                self.fonts.micro,
                COL_TEXT_MUTED,
                "RECENT SERVERS",
                rh,
                single,
            );
            let list_r = to_rect(dc.recents_list);
            draw_flat_box(hdc, &list_r, COL_BG_INSET, COL_BORDER);

            let recents = self.recent_servers();
            if recents.is_empty() {
                draw_text(
                    hdc,
                    self.fonts.body,
                    COL_TEXT_MUTED,
                    "No recent servers yet. Servers you connect to will appear here for one-click rejoin.",
                    inflate(&list_r, -self.s(16)),
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            } else {
                let row_h = self.s(42);
                let visible = ((list_r.bottom - list_r.top - 2) / row_h).max(1) as usize;
                let max_scroll = recents.len().saturating_sub(visible);
                let scroll = self.direct_recents_scroll.min(max_scroll);
                let end = (scroll + visible).min(recents.len());
                for (vis, idx) in (scroll..end).enumerate() {
                    let e = &recents[idx];
                    let row = mk_rect(
                        list_r.left + 1,
                        list_r.top + 1 + (vis as i32) * row_h,
                        (list_r.right - list_r.left) - 2,
                        row_h,
                    );
                    let selected = self
                        .selected_endpoint
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&e.endpoint));
                    let hovered = matches!(
                        self.hovered,
                        Some(HubControlId::RecentRowSelect(i) | HubControlId::RecentRowFav(i)) if i == idx
                    );
                    let bg = if selected {
                        COL_BG_SURFACE_HOVER
                    } else if hovered {
                        COL_BG_SURFACE
                    } else {
                        COL_BG_INSET
                    };
                    fill_solid(hdc, &row, bg);
                    if vis > 0 {
                        draw_hline(hdc, row.left, row.right, row.top, COL_BORDER_SUBTLE);
                    }
                    if selected {
                        fill_solid(
                            hdc,
                            &mk_rect(row.left, row.top, self.s(3), row_h),
                            COL_ACCENT_PLAY,
                        );
                    }
                    let star = mk_rect(row.left + self.s(8), row.top, self.s(30), row_h);
                    draw_text(
                        hdc,
                        self.fonts.icon,
                        if e.favorite {
                            COL_STATUS_WARN
                        } else {
                            COL_TEXT_MUTED
                        },
                        if e.favorite {
                            ICON_STAR_FILL
                        } else {
                            ICON_STAR
                        },
                        star,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                    let name_x = row.left + self.s(44);
                    let right_stat_w = self.s(120);
                    let name_w = (row.right - right_stat_w - name_x - self.s(12)).max(1);
                    draw_text(
                        hdc,
                        self.fonts.body_bold,
                        COL_TEXT_PRIMARY,
                        e.display_name(),
                        mk_rect(name_x, row.top + self.s(4), name_w, self.s(18)),
                        single | DT_END_ELLIPSIS,
                    );
                    draw_text(
                        hdc,
                        self.fonts.mono,
                        COL_TEXT_MUTED,
                        &e.endpoint,
                        mk_rect(name_x, row.top + self.s(22), name_w, self.s(16)),
                        single | DT_END_ELLIPSIS,
                    );
                    let stat = match (e.players, e.ping_ms) {
                        (Some((c, m)), Some(ms)) => format!("{c}/{m} · {ms} ms"),
                        (Some((c, m)), None) => format!("{c}/{m} players"),
                        (None, Some(ms)) => format!("{ms} ms"),
                        (None, None) => "Saved".to_owned(),
                    };
                    draw_text(
                        hdc,
                        self.fonts.small,
                        COL_TEXT_SECONDARY,
                        &stat,
                        mk_rect(row.right - right_stat_w - self.s(12), row.top, right_stat_w, row_h),
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    self.hits.push(HubHitRegion {
                        id: HubControlId::RecentRowSelect(idx),
                        rect: row,
                    });
                    self.hits.push(HubHitRegion {
                        id: HubControlId::RecentRowFav(idx),
                        rect: star,
                    });
                }
            }
        }
    }

    unsafe fn paint_settings(
        &mut self,
        hdc: *mut core::ffi::c_void,
        shell: &theme::LauncherShellLayout,
    ) {
        let cfg = theme::compute_settings_layout(shell.content_body, self.dpi);
        let single = DT_LEFT | DT_VCENTER | DT_SINGLELINE;

        unsafe {
            // 0. Live 4-Pill Preflight Readiness Strip (cleanly grouped at top of Settings)
            let checks: Vec<PreflightCheck> = self.preflight.checks.clone();
            for (i, pill_layout) in cfg.preflight_pills.iter().enumerate() {
                let Some(check) = checks.get(i) else {
                    break;
                };
                let r = to_rect(*pill_layout);
                let id = HubControlId::PreflightPill(i);
                let hovered = self.hovered == Some(id);
                let (dot_col, val_col, border_col) = match check.tone {
                    PreflightTone::Ready => (
                        COL_STATUS_OK,
                        COL_TEXT_PRIMARY,
                        if hovered { COL_STATUS_OK } else { COL_BORDER },
                    ),
                    PreflightTone::Info => (
                        COL_ACCENT_BLUE,
                        COL_TEXT_PRIMARY,
                        if hovered { COL_ACCENT_BLUE } else { COL_BORDER },
                    ),
                    PreflightTone::Warn => (
                        COL_STATUS_WARN,
                        COL_STATUS_WARN,
                        if hovered { COL_STATUS_WARN } else { COL_BORDER },
                    ),
                };
                let fill = if hovered {
                    theme::lerp_colorref(COL_BG_SURFACE, COL_BG_SURFACE_HOVER, self.anim.hover_eased())
                } else {
                    COL_BG_SURFACE
                };
                draw_flat_box(hdc, &r, fill, border_col);
                let dot = self.s(7);
                fill_solid(
                    hdc,
                    &mk_rect(r.left + self.s(10), r.top + self.s(12), dot, dot),
                    dot_col,
                );
                draw_text(
                    hdc,
                    self.fonts.micro,
                    COL_TEXT_MUTED,
                    &check.label,
                    mk_rect(
                        r.left + self.s(22),
                        r.top + self.s(8),
                        (r.right - r.left - self.s(30)).max(1),
                        self.s(15),
                    ),
                    single | DT_END_ELLIPSIS,
                );
                draw_text(
                    hdc,
                    self.fonts.body_bold,
                    val_col,
                    &check.value,
                    mk_rect(
                        r.left + self.s(10),
                        r.top + self.s(26),
                        (r.right - r.left - self.s(20)).max(1),
                        self.s(20),
                    ),
                    single | DT_END_ELLIPSIS,
                );
                if self.is_focused(id) {
                    draw_frame(hdc, &r, COL_ACCENT_BLUE, 1);
                }
                self.hits.push(HubHitRegion { id, rect: r });
            }

            // 1. Host Runtime & Installation Card
            let ic = to_rect(cfg.install_card);
            draw_flat_box(hdc, &ic, COL_BG_SURFACE, COL_BORDER);
            let ix = ic.left + self.s(16);
            let iw = ic.right - ic.left - self.s(32);
            draw_text(
                hdc,
                self.fonts.micro,
                COL_TEXT_MUTED,
                "HOST RUNTIME & INSTALLATION",
                mk_rect(ix, ic.top + self.s(12), iw, self.s(14)),
                single,
            );
            let host_str = self
                .preflight
                .host_name
                .as_deref()
                .unwrap_or("No host detected");
            let pill_w = paint_pill(
                hdc,
                self.fonts.micro,
                self.dpi,
                (ix, ic.top + self.s(32), self.s(20)),
                host_str,
                PillStyle {
                    fill: if self.preflight.host_name.is_some() {
                        COL_BG_PILL_OK
                    } else {
                        COL_BG_PILL_WARN
                    },
                    border: if self.preflight.host_name.is_some() {
                        COL_STATUS_OK
                    } else {
                        COL_STATUS_WARN
                    },
                    text: if self.preflight.host_name.is_some() {
                        COL_STATUS_OK
                    } else {
                        COL_STATUS_WARN
                    },
                },
            );
            let folder_display = self
                .target_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "No game folder selected yet".to_owned());
            draw_text(
                hdc,
                self.fonts.mono,
                COL_TEXT_PRIMARY,
                &folder_display,
                mk_rect(
                    ix + pill_w + self.s(10),
                    ic.top + self.s(31),
                    (iw - pill_w - self.s(10)).max(1),
                    self.s(22),
                ),
                single | DT_PATH_ELLIPSIS,
            );
            let summary_line = self
                .preflight
                .checks
                .iter()
                .find(|c| c.tone == PreflightTone::Warn)
                .map(|c| format!("{}: {}", c.label, c.detail))
                .unwrap_or_else(|| {
                    "Signed multiplayer files verified · Singleplayer data stays isolated."
                        .to_owned()
                });
            draw_text(
                hdc,
                self.fonts.small,
                if self.preflight.warning_count() > 0 {
                    COL_STATUS_WARN
                } else {
                    COL_TEXT_SECONDARY
                },
                &summary_line,
                mk_rect(ix, ic.top + self.s(60), iw, self.s(18)),
                single | DT_END_ELLIPSIS,
            );
            let btn_y = ic.bottom - self.s(14) - self.s(34);
            let mut bx = ix;
            for (id, label, kind) in [
                (
                    HubControlId::BtnSettingsPickFolder,
                    "Change Folder...",
                    BtnKind::Secondary,
                ),
                (
                    HubControlId::BtnSettingsRepair,
                    "Install / Repair / Verify",
                    BtnKind::Primary,
                ),
                (
                    HubControlId::BtnSettingsRecheck,
                    "Re-run Checks",
                    BtnKind::Secondary,
                ),
            ] {
                let bw = button_width(hdc, &self.fonts, label, kind, self.dpi);
                if bx + bw <= ic.right - self.s(12) {
                    self.button(hdc, id, mk_rect(bx, btn_y, bw, self.s(34)), label, kind);
                    bx += bw + self.s(10);
                }
            }

            // 2. Launch Options Card
            let oc = to_rect(cfg.options_card);
            draw_flat_box(hdc, &oc, COL_BG_SURFACE, COL_BORDER);
            let ox = oc.left + self.s(16);
            let ow = oc.right - oc.left - self.s(32);
            draw_text(
                hdc,
                self.fonts.micro,
                COL_TEXT_MUTED,
                "LAUNCH OPTIONS",
                mk_rect(ox, oc.top + self.s(12), ow, self.s(14)),
                single,
            );
            let series_row = mk_rect(ox, oc.top + self.s(32), ow, self.s(28));
            paint_checkbox(
                hdc,
                &self.fonts,
                self.dpi,
                series_row.left,
                series_row.top + self.s(14),
                self.series_s_mode,
                self.hovered == Some(HubControlId::CheckSeriesS),
            );
            draw_text(
                hdc,
                self.fonts.body_bold,
                COL_TEXT_PRIMARY,
                "Series S Performance Mode",
                mk_rect(series_row.left + self.s(28), series_row.top, self.s(220), self.s(28)),
                single,
            );
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_MUTED,
                "Lower-memory preset for smoother framerates on modest GPUs",
                mk_rect(
                    series_row.left + self.s(236),
                    series_row.top,
                    (ow - self.s(236)).max(1),
                    self.s(28),
                ),
                single | DT_END_ELLIPSIS,
            );
            if self.is_focused(HubControlId::CheckSeriesS) {
                draw_frame(hdc, &series_row, COL_ACCENT_BLUE, 1);
            }
            self.hits.push(HubHitRegion {
                id: HubControlId::CheckSeriesS,
                rect: series_row,
            });

            draw_hline(
                hdc,
                ox,
                oc.right - self.s(16),
                oc.top + self.s(68),
                COL_BORDER_SUBTLE,
            );
            let upd_summary = if self.preflight.auto_update_enabled {
                "Auto-updates: On (checked safely before launch)   ·   Singleplayer saves: Protected"
            } else {
                "Auto-updates: Manual (update via Setup)   ·   Singleplayer saves: Protected"
            };
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_SECONDARY,
                upd_summary,
                mk_rect(ox, oc.top + self.s(76), ow, self.s(20)),
                single | DT_END_ELLIPSIS,
            );

            // 3. Diagnostics & Player Identity Card
            let dc = to_rect(cfg.diagnostics_card);
            draw_flat_box(hdc, &dc, COL_BG_SURFACE, COL_BORDER);
            let dx = dc.left + self.s(16);
            let dw = dc.right - dc.left - self.s(32);
            draw_text(
                hdc,
                self.fonts.micro,
                COL_TEXT_MUTED,
                "DIAGNOSTICS & PLAYER IDENTITY",
                mk_rect(dx, dc.top + self.s(12), dw, self.s(14)),
                single,
            );
            draw_text(
                hdc,
                self.fonts.small,
                COL_TEXT_SECONDARY,
                "Open logs for troubleshooting, export a redacted crash bundle, or back up your persistent Player ID.",
                mk_rect(dx, dc.top + self.s(30), dw, self.s(18)),
                single | DT_END_ELLIPSIS,
            );
            let dbtn_y = (dc.top + self.s(54)).min(dc.bottom - self.s(10) - self.s(32));
            let mut dbx = dx;
            for (id, label) in [
                (HubControlId::BtnSettingsOpenLogs, "Open Logs Folder"),
                (HubControlId::BtnExportCrash, "Export Crash Report"),
                (HubControlId::BtnBackupId, "Back up Player ID"),
                (HubControlId::BtnRestoreId, "Restore Player ID"),
            ] {
                let bw = button_width(hdc, &self.fonts, label, BtnKind::Secondary, self.dpi);
                if dbx + bw <= dc.right - self.s(12) {
                    self.button(
                        hdc,
                        id,
                        mk_rect(dbx, dbtn_y, bw, self.s(32)),
                        label,
                        BtnKind::Secondary,
                    );
                    dbx += bw + self.s(8);
                }
            }
        }
    }

    unsafe fn paint_footer(
        &mut self,
        hdc: *mut core::ffi::c_void,
        shell: &theme::LauncherShellLayout,
        footer_top: i32,
    ) {
        if shell.content_footer.height() <= 0 || self.detail_endpoint.is_some() {
            return;
        }
        let foot = mk_rect(
            shell.content_footer.left,
            footer_top,
            shell.content_footer.width(),
            (shell.content_footer.bottom - footer_top).max(1),
        );
        let pad = self.s(theme::CONTENT_PAD);
        let foot_h = foot.bottom - foot.top;
        let btn_h = self.s(36);
        unsafe {
            fill_solid(hdc, &foot, COL_BG_TOPBAR);
            draw_hline(hdc, foot.left, foot.right, foot.top, COL_BORDER);

            let mut right = foot.right - pad;
            let primary_buttons: Vec<(HubControlId, &str, BtnKind)> = match self.nav {
                HubNav::Home | HubNav::Settings => Vec::new(),
                HubNav::Servers | HubNav::DirectConnect => vec![
                    (HubControlId::BtnConnectNow, "Connect", BtnKind::Primary),
                    (
                        HubControlId::BtnLaunchBrowser,
                        "Open in-game browser",
                        BtnKind::Secondary,
                    ),
                ],
            };
            let btn_h_adj = if primary_buttons.is_empty() {
                self.s(30)
            } else {
                btn_h
            };
            let by_adj = foot.top + (foot_h - btn_h_adj) / 2;
            for (id, label, kind) in primary_buttons {
                let bw = button_width(hdc, &self.fonts, label, kind, self.dpi);
                self.button(hdc, id, mk_rect(right - bw, by_adj, bw, btn_h_adj), label, kind);
                right -= bw + self.s(10);
            }
            let mut left = foot.left + pad - self.s(12);
            for (id, label) in [
                (HubControlId::BtnExportCrash, "Crash report"),
                (HubControlId::BtnBackupId, "Back up player ID"),
                (HubControlId::BtnRestoreId, "Restore player ID"),
            ] {
                let bw = button_width(hdc, &self.fonts, label, BtnKind::Ghost, self.dpi);
                if left + bw > right {
                    break;
                }
                self.button(
                    hdc,
                    id,
                    mk_rect(left, by_adj, bw, btn_h_adj),
                    label,
                    BtnKind::Ghost,
                );
                left += bw;
            }
        }
    }

    unsafe fn paint(&mut self, hdc: *mut core::ffi::c_void, w: i32, h: i32) {
        self.hits.clear();
        let shell = self.shell_layout(w, h);
        let l = self.layout(w, h);
        unsafe {
            fill_solid(hdc, &mk_rect(0, 0, w, h), COL_BG_CANVAS);
            self.paint_sidebar(hdc, &shell);
            self.paint_content_header(hdc, &shell);

            match self.nav {
                HubNav::Home => self.paint_home(hdc, &shell),
                HubNav::Servers => self.paint_servers(hdc, w, h, &shell),
                HubNav::DirectConnect => self.paint_direct_connect(hdc, &shell),
                HubNav::Settings => self.paint_settings(hdc, &shell),
            }

            self.paint_status_slot(hdc, l.status);
            self.paint_footer(hdc, &shell, l.footer_top);
        }
    }
}

/// Opens the AmericasM 2.0 Native Launcher: Home (Hero Play, Preflight readiness, Patch Notes),
/// Servers browser, Direct Connect, and Settings & Repair.
pub fn run_quick_play_hub(target_override: Option<PathBuf>) -> Result<()> {
    enable_per_monitor_dpi_v2();
    let appdata_from_env = AppDataLayout::resolve();
    let target_dir = target_override
        .or_else(|| {
            appdata_from_env
                .as_ref()
                .and_then(|layout| read_appdata_launcher_config(layout).ok())
                .and_then(|c| c.target_runtime_dir)
                .filter(|d| d.is_dir())
        })
        .or_else(|| {
            default_saved_path_file()
                .as_deref()
                .and_then(load_saved_install_path)
        })
        .or_else(|| auto_detect_install_dirs().into_iter().next());

    let active_appdata = match target_dir.as_deref() {
        Some(d) => resolve_active_appdata_for_target(d, true),
        None if !is_portable_mode_enabled() => appdata_from_env,
        None => None,
    };

    let known_servers_path = if let Some(ref layout) = active_appdata {
        let p = layout.known_servers_path();
        guard_installer_mp_write_path(&p).ok().map(|()| p)
    } else {
        target_dir
            .as_deref()
            .and_then(|d| known_servers_path_for_target(d).ok())
    };
    let all_entries = known_servers_path
        .as_deref()
        .and_then(|p| load_hub_servers(p).ok())
        .unwrap_or_default();
    let alerts_config_path = known_servers_path
        .as_deref()
        .and_then(|p| p.parent().map(|dir| dir.join("availability_alerts.json")))
        .filter(|p| guard_installer_mp_write_path(p).is_ok())
        .or_else(|| {
            target_dir
                .as_deref()
                .and_then(|d| availability_alerts_path_for_target(d).ok())
        });
    let mut alert_tracker = alerts_config_path
        .as_deref()
        .and_then(|p| load_alert_config(p).ok())
        .map(AvailabilityAlertTracker::from_snapshot)
        .unwrap_or_default();
    alert_tracker.sync_favorites_from_hub_entries(&all_entries);
    let series_s_mode = target_dir
        .as_deref()
        .map(|d| resolve_effective_launch_settings_with(d, active_appdata.clone()).series_s_mode)
        .unwrap_or_else(|| {
            active_appdata
                .as_ref()
                .and_then(|layout| read_appdata_launcher_config(layout).ok())
                .map(|c| c.series_s_mode)
                .unwrap_or(false)
        });

    let news_cache_path = news::default_news_cache_path();
    let initial_news = news::load_initial_news(news_cache_path.as_deref());

    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide("AmericasMQuickPlayHubWnd");
        let icon_big = load_app_icon(hinstance, 32);
        let icon_small = load_app_icon(hinstance, 16);
        let cursor = LoadCursorW(null_mut(), IDC_ARROW);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0x0003 | CS_DBLCLKS_STYLE,
            lpfnWndProc: Some(hub_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon_big,
            hCursor: cursor,
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon_small,
        };
        RegisterClassExW(&raw const wc);

        let dpi = GetDpiForSystem().max(96);
        let style = HUB_WINDOW_STYLE;
        let (raw_w, raw_h) = outer_window_size(HUB_CLIENT_W, HUB_CLIENT_H, style, dpi);
        let work = monitor_work_area_for(null_mut());
        let clamped = theme::clamp_outer_to_work_area(raw_w, raw_h, work);
        let (x, y, win_w, win_h) = (clamped.left, clamped.top, clamped.width(), clamped.height());
        let icon_header = load_app_icon(hinstance, scale(28, dpi));

        let initial_direct = all_entries
            .first()
            .map(|e| e.endpoint.clone())
            .unwrap_or_default();
        let initial_sel = all_entries.first().map(|e| e.endpoint.clone());
        let initial_status = if target_dir.is_none() {
            HUB_NO_INSTALL_STATUS
        } else {
            "Welcome to AmericasM 2.0. Click Play or explore Servers."
        };
        let status_is_error = target_dir.is_none();

        let mut state = Box::new(HubWindowState {
            hwnd: null_mut(),
            search_edit: null_mut(),
            direct_edit: null_mut(),
            edit_bg_brush: CreateSolidBrush(COL_BG_INSET),
            icon_small: if !icon_header.is_null() {
                icon_header
            } else {
                icon_big
            },
            dpi,
            fonts: FontSet::create(dpi),
            target_dir,
            known_servers_path,
            all_entries,
            filtered_entries: Vec::new(),
            selected_endpoint: initial_sel,
            tab: HubTab::All,
            search_query: String::new(),
            direct_addr: initial_direct,
            series_s_mode,
            status_line: initial_status.to_owned(),
            status_is_error,
            hits: Vec::new(),
            hovered: None,
            pressed: None,
            focus: None,
            focus_visible: false,
            tracking_mouse: false,
            suppress_edit_change: false,
            scroll: 0,
            updates: None,
            tab_counts: [0; 5],
            launched: None,
            alerts_config_path,
            alert_tracker,
            pending_alert_join: None,
            nav: HubNav::Home,
            news_cache_path,
            news_feed: initial_news,
            selected_news: 0,
            news_scroll_px: 0,
            news_max_scroll_px: 0,
            news_updates: None,
            preflight: PreflightReport::checking(),
            preflight_updates: None,
            direct_recents_scroll: 0,
            detail_endpoint: None,
            media_cache_dir: media::default_media_cache_dir(),
            decoded_media: HashMap::new(),
            media_in_flight: HashMap::new(),
            media_updates: None,
            media_tx: None,
            anim: theme::HubAnimator::new(system_animations_enabled()),
            anim_timer_running: false,
            last_anim_tick: None,
            watched_endpoints: Vec::new(),
            cached_hero_bmp: None,
        });
        state.refresh_filtered();
        let state_ptr = Box::into_raw(state);

        let title = to_wide("AmericasM 2.0");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinstance,
            state_ptr.cast(),
        );
        if hwnd.is_null() {
            let final_state = Box::from_raw(state_ptr);
            DeleteObject(final_state.edit_bg_brush);
            anyhow::bail!("failed to create the AmericasM launcher window");
        }

        apply_dark_titlebar(hwnd);
        if !icon_big.is_null() {
            SendMessageW(hwnd, WM_SETICON, 1, icon_big as LPARAM);
        }
        if !icon_small.is_null() {
            SendMessageW(hwnd, WM_SETICON, 0, icon_small as LPARAM);
        }
        ShowWindow(hwnd, SW_SHOW);

        let search_edit = (*state_ptr).search_edit;
        run_window_loop(hwnd, search_edit);

        let mut final_state = Box::from_raw(state_ptr);
        DeleteObject(final_state.edit_bg_brush);
        // Quick Play hands off to the unified launch preflight & watch splash (F06/F07).
        if let (Some(handoff), Some(target_dir)) =
            (final_state.launched.take(), final_state.target_dir.clone())
        {
            return run_quick_play_launch_splash(
                target_dir,
                handoff.connect_target,
                handoff.pending_recent,
            );
        }
        Ok(())
    }
}

unsafe extern "system" fn hub_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match catch_unwind(AssertUnwindSafe(|| unsafe {
        hub_wndproc_inner(hwnd, msg, wparam, lparam)
    })) {
        Ok(res) => res,
        Err(_) => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn hub_wndproc_inner(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs =
                &*(lparam as *const windows_sys::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            let ptr = cs.lpCreateParams as *mut HubWindowState;
            if !ptr.is_null() {
                (*ptr).hwnd = hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HubWindowState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let st = &mut *ptr;

        match msg {
            WM_CREATE => {
                let dpi = GetDpiForWindow(hwnd).max(96);
                if dpi != st.dpi {
                    st.set_dpi(dpi);
                    let (rw, rh) = outer_window_size(HUB_CLIENT_W, HUB_CLIENT_H, HUB_WINDOW_STYLE, dpi);
                    let work = monitor_work_area_for(hwnd);
                    let clamped = theme::clamp_outer_to_work_area(rw, rh, work);
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        clamped.left,
                        clamped.top,
                        clamped.width(),
                        clamped.height(),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                let edit_cls = to_wide("EDIT");
                let hinstance = GetModuleHandleW(null());
                st.suppress_edit_change = true;
                st.search_edit = CreateWindowExW(
                    0,
                    edit_cls.as_ptr(),
                    to_wide("").as_ptr(),
                    WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL,
                    0,
                    0,
                    100,
                    20,
                    hwnd,
                    EDIT_HUB_SEARCH_ID as isize as HMENU,
                    hinstance,
                    null(),
                );
                st.direct_edit = CreateWindowExW(
                    0,
                    edit_cls.as_ptr(),
                    to_wide(&st.direct_addr).as_ptr(),
                    WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL,
                    0,
                    0,
                    100,
                    20,
                    hwnd,
                    EDIT_HUB_DIRECT_ID as isize as HMENU,
                    hinstance,
                    null(),
                );
                st.suppress_edit_change = false;
                if !st.search_edit.is_null() {
                    SendMessageW(st.search_edit, WM_SETFONT, st.fonts.body as WPARAM, 1);
                    let cue = to_wide("Search servers");
                    SendMessageW(st.search_edit, EM_SETCUEBANNER, 1, cue.as_ptr() as LPARAM);
                }
                if !st.direct_edit.is_null() {
                    SendMessageW(st.direct_edit, WM_SETFONT, st.fonts.mono as WPARAM, 1);
                    let cue = to_wide("host:port or americasm://join/host:port");
                    SendMessageW(st.direct_edit, EM_SETCUEBANNER, 1, cue.as_ptr() as LPARAM);
                }
                st.layout_edits();
                st.refresh_servers();
                let poll_ms = st
                    .alert_tracker
                    .preferences()
                    .poll_interval_secs
                    .max(10)
                    .saturating_mul(1000)
                    .min(u64::from(u32::MAX)) as u32;
                SetTimer(hwnd, HUB_ALERT_POLL_TIMER_ID, poll_ms, None);
                st.refresh_news();
                st.refresh_preflight();
                0
            }
            WM_GETMINMAXINFO => {
                if lparam != 0 {
                    let mmi = &mut *(lparam as *mut MINMAXINFO);
                    let (raw_min_w, raw_min_h) = outer_window_size(
                        theme::LAUNCHER_MIN_CLIENT_W,
                        theme::LAUNCHER_MIN_CLIENT_H,
                        HUB_WINDOW_STYLE,
                        st.dpi,
                    );
                    let work = monitor_work_area_for(hwnd);
                    let (min_w, min_h) =
                        theme::clamp_min_track_to_work_area(raw_min_w, raw_min_h, work);
                    mmi.ptMinTrackSize.x = min_w;
                    mmi.ptMinTrackSize.y = min_h;
                }
                0
            }
            WM_SIZE => {
                st.layout_edits();
                st.invalidate();
                0
            }
            WM_DPICHANGED => {
                st.set_dpi((((wparam >> 16) & 0xFFFF) as u32).max(96));
                apply_suggested_rect(hwnd, lparam);
                st.layout_edits();
                st.invalidate();
                0
            }
            WM_ERASEBKGND => 1,
            WM_CTLCOLOREDIT => {
                let hdc = wparam as *mut core::ffi::c_void;
                SetTextColor(hdc, COL_TEXT_PRIMARY);
                SetBkColor(hdc, COL_BG_INSET);
                st.edit_bg_brush as LRESULT
            }
            WM_COMMAND => {
                let ctrl_id = (wparam & 0xFFFF) as i32;
                let notify = ((wparam >> 16) & 0xFFFF) as u32;
                let from = lparam as HWND;
                let which = if ctrl_id == EDIT_HUB_SEARCH_ID
                    && from == st.search_edit
                    && !from.is_null()
                {
                    Some(HubControlId::EditSearch)
                } else if ctrl_id == EDIT_HUB_DIRECT_ID && from == st.direct_edit && !from.is_null()
                {
                    Some(HubControlId::EditDirect)
                } else {
                    None
                };
                if let Some(which) = which {
                    match notify {
                        EN_CHANGE if !st.suppress_edit_change => {
                            let len = GetWindowTextLengthW(from);
                            let mut buf = vec![0u16; (len.max(0) as usize) + 1];
                            let copied = GetWindowTextW(from, buf.as_mut_ptr(), buf.len() as i32);
                            let text = String::from_utf16_lossy(&buf[..copied.max(0) as usize]);
                            if which == HubControlId::EditSearch {
                                st.search_query = text;
                                st.scroll = 0;
                                st.refresh_filtered();
                                st.invalidate();
                            } else {
                                if st
                                    .selected_endpoint
                                    .as_deref()
                                    .is_some_and(|s| !s.eq_ignore_ascii_case(text.trim()))
                                {
                                    st.selected_endpoint = None;
                                }
                                st.direct_addr = text;
                                st.invalidate();
                            }
                        }
                        EN_SETFOCUS => {
                            st.focus = Some(which);
                            st.invalidate();
                        }
                        EN_KILLFOCUS => st.invalidate(),
                        _ => {}
                    }
                }
                0
            }
            WM_MOUSEMOVE => {
                if !st.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&raw mut tme);
                    st.tracking_mouse = true;
                }
                let (x, y) = lparam_point(lparam);
                let hit = st.hit_test(x, y);
                if hit != st.hovered {
                    st.hovered = hit;
                    st.anim.on_hover_changed(hit.is_some());
                    st.sync_anim_timer();
                    st.invalidate();
                }
                0
            }
            WM_MOUSELEAVE => {
                st.tracking_mouse = false;
                if st.hovered.is_some() {
                    st.hovered = None;
                    st.anim.on_hover_changed(false);
                    st.sync_anim_timer();
                    st.invalidate();
                }
                0
            }
            WM_TIMER => {
                if wparam == TIMER_HUB_ANIM {
                    st.on_anim_tick();
                } else if wparam == HUB_ALERT_POLL_TIMER_ID {
                    st.refresh_servers();
                }
                0
            }
            WM_MOUSEWHEEL => {
                let delta = i32::from(((wparam >> 16) & 0xFFFF) as u16 as i16);
                let notches = (delta.abs() / 120).max(1);
                st.scroll_by(if delta > 0 { -notches } else { notches });
                0
            }
            WM_SETCURSOR => {
                if (lparam & 0xFFFF) as u32 == HTCLIENT
                    && st.hovered.is_some_and(HubControlId::shows_hand)
                {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                    return 1;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_point(lparam);
                st.focus_visible = false;
                let hit = st.hit_test(x, y);
                if !hit.is_some_and(HubControlId::is_edit) {
                    SetFocus(hwnd);
                }
                st.pressed = hit;
                if hit.is_some() {
                    SetCapture(hwnd);
                }
                st.invalidate();
                0
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = lparam_point(lparam);
                match st.hit_test(x, y) {
                    Some(HubControlId::RowSelect(idx)) => {
                        if confirms_selection(
                            &st.filtered_entries,
                            idx,
                            st.selected_endpoint.as_deref(),
                        ) {
                            st.select_row(idx);
                            st.handle_connect_now();
                        } else {
                            st.select_row(idx);
                        }
                    }
                    Some(HubControlId::RecentRowSelect(idx)) => {
                        let recents = st.recent_servers();
                        if confirms_selection(&recents, idx, st.selected_endpoint.as_deref()) {
                            st.select_recent_row(idx);
                            st.handle_connect_now();
                        } else {
                            st.select_recent_row(idx);
                        }
                    }
                    Some(id) => {
                        st.pressed = Some(id);
                        SetCapture(hwnd);
                        st.invalidate();
                    }
                    None => {}
                }
                0
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lparam);
                let prev = st.pressed.take();
                ReleaseCapture();
                if let Some(id) = prev
                    && st.hit_test(x, y) == Some(id)
                {
                    st.focus = Some(id);
                    st.handle_click(id);
                } else {
                    st.invalidate();
                }
                0
            }
            WM_KEYDOWN => {
                match wparam as u16 {
                    VK_ESCAPE => {
                        DestroyWindow(hwnd);
                    }
                    VK_RETURN => match st.focus {
                        Some(id) if st.focus_visible && !id.is_edit() => st.handle_click(id),
                        _ => match st.nav {
                            HubNav::Home => st.handle_launch_browser(),
                            HubNav::Servers | HubNav::DirectConnect => st.handle_connect_now(),
                            HubNav::Settings => {}
                        },
                    },
                    VK_SPACE => {
                        if let Some(id) = st.focus
                            && st.focus_visible
                            && !id.is_edit()
                        {
                            st.handle_click(id);
                        }
                    }
                    VK_TAB => st.move_focus(GetKeyState(i32::from(VK_SHIFT)) < 0),
                    VK_UP => st.move_selection(-1),
                    VK_DOWN => st.move_selection(1),
                    _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
                }
                0
            }
            WM_CHAR => 0,
            WM_APP_HUB_PING => {
                st.apply_updates();
                0
            }
            WM_APP_HUB_NEWS => {
                st.apply_news_updates();
                0
            }
            WM_APP_HUB_PREFLIGHT => {
                st.apply_preflight_updates();
                0
            }
            WM_APP_HUB_MEDIA => {
                st.apply_media_updates();
                0
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &raw mut ps);
                let mut rc = mk_rect(0, 0, 0, 0);
                GetClientRect(hwnd, &raw mut rc);
                if rc.right <= rc.left || rc.bottom <= rc.top {
                    EndPaint(hwnd, &raw const ps);
                    return 0;
                }
                let cw = rc.right - rc.left;
                let ch = rc.bottom - rc.top;
                let mem_dc = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, cw, ch);
                let old_bmp = SelectObject(mem_dc, bmp);

                st.paint(mem_dc, cw, ch);

                BitBlt(hdc, 0, 0, cw, ch, mem_dc, 0, 0, SRCCOPY);
                SelectObject(mem_dc, old_bmp);
                DeleteObject(bmp);
                DeleteDC(mem_dc);
                EndPaint(hwnd, &raw const ps);
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, HUB_ALERT_POLL_TIMER_ID);
                st.stop_anim_timer();
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
#[path = "hub/paint_tests.rs"]
mod hub_paint_tests;

/// Builds the wizard completion outcome when the updater reports no newer version was needed.
/// Uses the full signed installed-state check so a missing/damaged file is never shown as
/// "verified".
fn resolve_wizard_up_to_date_outcome(
    target_dir: &Path,
    expected_pubkey_hex: &str,
    shortcuts_created: usize,
) -> WizardOutcome {
    match inspect_signed_install_state(target_dir, expected_pubkey_hex) {
        Ok(SignedInstallState::Current {
            version,
            asi_blake3_hex,
        }) => WizardOutcome::Installed {
            version,
            blake3_short: asi_blake3_hex.chars().take(16).collect(),
            already_up_to_date: true,
            shortcuts_created,
        },
        Ok(SignedInstallState::Repairable { reason, .. })
        | Ok(SignedInstallState::Unknown { reason }) => WizardOutcome::Failed {
            message: format!(
                "Installed AmericasM files failed verification: {reason}. Choose Repair to download a fresh copy."
            ),
        },
        Err(err) => WizardOutcome::Failed {
            message: format!("{err}"),
        },
    }
}

#[cfg(test)]
mod gui_setup_tests {
    use super::*;
    use americasm_installer::{
        ASI_FILENAME, MODS_SUBDIR, SIGNATURES_TOML_FILENAME, StagedUpdatePayload,
        apply_verified_staged_update,
    };
    use americasm_proto::{PlayerIdentity, encode_ed25519_pubkey_hex, sign_asi_bytes};

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "americasm_gui_setup_{label}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn f02_wizard_up_to_date_never_shows_verified_for_missing_or_damaged_asi() {
        let target = temp_dir("f02_gui");
        let signer = PlayerIdentity::generate().unwrap();
        let pubkey_hex = encode_ed25519_pubkey_hex(&signer.verifying_key_bytes());
        let asi = b"MZ-VALID-GUI-TEST-ASI";
        let toml = b"[signatures]\nversion = \"1.5.2\"\n";
        let payload = StagedUpdatePayload {
            version: "1.5.2".to_owned(),
            asi_asset_name: ASI_FILENAME.to_owned(),
            asi_bytes: asi.to_vec(),
            asi_sig_json: sign_asi_bytes(asi, ASI_FILENAME, "1.5.2", &signer)
                .unwrap()
                .to_json(),
            signatures_toml: Some((
                toml.to_vec(),
                sign_asi_bytes(toml, SIGNATURES_TOML_FILENAME, "1.5.2", &signer)
                    .unwrap()
                    .to_json(),
            )),
            setup_exe: None,
            load_proxy: None,
        };
        apply_verified_staged_update(&target, &payload, &pubkey_hex).unwrap();

        // Remove ASI while keeping valid sidecar: must fail, never return "verified".
        std::fs::remove_file(target.join(MODS_SUBDIR).join(ASI_FILENAME)).unwrap();
        let missing = resolve_wizard_up_to_date_outcome(&target, &pubkey_hex, 0);
        assert!(
            matches!(missing, WizardOutcome::Failed { ref message } if message.contains(ASI_FILENAME)),
            "missing ASI must fail with artifact name, never show 'verified'; got {missing:?}"
        );

        // Corrupt ASI while keeping valid sidecar: must fail, never report Installed.
        std::fs::write(target.join(MODS_SUBDIR).join(ASI_FILENAME), b"TAMPERED").unwrap();
        let damaged = resolve_wizard_up_to_date_outcome(&target, &pubkey_hex, 0);
        assert!(
            matches!(damaged, WizardOutcome::Failed { ref message } if message.contains(ASI_FILENAME)),
            "damaged ASI must fail with artifact name; got {damaged:?}"
        );

        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn f03_launch_check_surfaces_recovery_error_and_preserves_journal() {
        let target = temp_dir("f03_launch_corrupt_journal");
        let signer = PlayerIdentity::generate().unwrap();
        let pubkey_hex = encode_ed25519_pubkey_hex(&signer.verifying_key_bytes());
        let asi = b"MZ-VALID-LAUNCH-ASI";
        let toml = b"[signatures]\nversion = \"1.5.2\"\n";
        let payload = StagedUpdatePayload {
            version: "1.5.2".to_owned(),
            asi_asset_name: ASI_FILENAME.to_owned(),
            asi_bytes: asi.to_vec(),
            asi_sig_json: sign_asi_bytes(asi, ASI_FILENAME, "1.5.2", &signer)
                .unwrap()
                .to_json(),
            signatures_toml: Some((
                toml.to_vec(),
                sign_asi_bytes(toml, SIGNATURES_TOML_FILENAME, "1.5.2", &signer)
                    .unwrap()
                    .to_json(),
            )),
            setup_exe: None,
            load_proxy: None,
        };
        apply_verified_staged_update(&target, &payload, &pubkey_hex).unwrap();

        let journal_path = target.join(americasm_installer::UPDATE_JOURNAL_FILENAME);
        std::fs::write(&journal_path, b"NOT-A-VALID-JOURNAL\n").unwrap();

        let err = check_installed_files_before_launch(&target)
            .expect_err("launch check must fail when journal is damaged");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("damaged") && msg.contains("preserved"),
            "launch check must surface the specific recovery failure and preservation notice, not swallow recovery error; got: {msg}"
        );
        assert!(
            journal_path.is_file(),
            "launch check must preserve journal on recovery failure"
        );

        let _ = std::fs::remove_dir_all(&target);
    }
}

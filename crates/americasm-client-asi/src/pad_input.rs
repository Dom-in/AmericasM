//! The mouse on the game's pause map and pause menu, through the pad the title reads.
//!
//! The title reads pads only, through GameInput: once a frame its pad update asks each device's
//! latest reading for a 28-byte gamepad state (`mov rax, [r12]; call [rax+0xb0]`, pattern
//! `pad_get_gamepad_state_site`) and merges the devices (buttons OR-ed, each axis the larger
//! magnitude). An entry detour on that call points it at [`pad_get_state`], which makes the real
//! call and then adds what the mouse means:
//!
//! - on the pause map ([`crate::map_mouse`]): drag to pan (left stick), wheel to zoom
//!   (triggers), left or right click for a waypoint (the click point goes under the reticle,
//!   then X), middle button to centre on the player (left stick click);
//! - on the pause menu's first screen ([`crate::pause_mouse`]): the pointer over an entry
//!   selects it, a left click picks it, a right click goes back (d-pad, A and B taps).
//!
//! While either is up the Windows cursor is shown. The wheel comes from the overlay's window
//! procedure ([`on_wheel`]); position and buttons are read at each pad reading.
//!
//! `AMERICASM_MAP_MOUSE=0` turns the map part off, `AMERICASM_PAUSE_MOUSE=0` the menu part,
//! `AMERICASM_PAD_HOOK=0` the whole hook. `AMERICASM_PAUSE_MOUSE_ROWS` sets how many entries the
//! pause menu shows (default [`crate::pause_mouse::DEFAULT_ROWS`]). `AMERICASM_MAP_MOUSE_TEST`
//! names a file of scripted mouse steps for the map (see [`crate::map_mouse::Script`]), and
//! `AMERICASM_PAD_TRACE=1` logs the hook's readings every two seconds.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use americasm_hook::{EntryDetour, HookRegs};

use crate::map_mouse::{Event, MapMouse, Sample, Script};
use crate::pause_mouse::{Act, PauseMouse, Pointer};

/// GameInput's gamepad state.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PadState {
    pub buttons: u32,
    /// LT, RT, LX, LY (up positive), RX, RY.
    pub axes: [f32; 6],
}

pub const BTN_X: u32 = 0x0010;
pub const BTN_LS: u32 = 0x1000;
const AXIS_LT: usize = 0;
const AXIS_RT: usize = 1;
const AXIS_LX: usize = 2;
const AXIS_LY: usize = 3;

/// The hooked instruction: `call qword ptr [rax+0xb0]` (the reading's `GetGamepadState`, `rcx`
/// the reading, `rdx` the state). Checked before the detour goes in.
const SITE_BYTES: [u8; 6] = [0xFF, 0x90, 0xB0, 0x00, 0x00, 0x00];
/// The vtable slot that call goes through.
const GET_STATE_SLOT: usize = 0xB0;

/// How long an injected button is held, and the pause after it (ms): long enough for the title
/// to see a press and a release between two taps.
const TAP_HOLD_MS: u64 = 70;
const TAP_GAP_MS: u64 = 90;

/// Buttons tapped for us, one at a time: pressed for [`TAP_HOLD_MS`], then released for
/// [`TAP_GAP_MS`].
#[derive(Debug, Default)]
pub struct TapQueue {
    queue: VecDeque<u32>,
    /// The tap in progress: buttons and when it started.
    current: Option<(u32, u64)>,
}

impl TapQueue {
    pub fn push(&mut self, buttons: u32) {
        if self.queue.len() < 64 {
            self.queue.push_back(buttons);
        }
    }

    pub fn is_idle(&self) -> bool {
        self.queue.is_empty() && self.current.is_none()
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        self.current = None;
    }

    /// The buttons to add to the reading taken at `now_ms`.
    pub fn step(&mut self, now_ms: u64) -> u32 {
        if let Some((b, t)) = self.current {
            let age = now_ms.saturating_sub(t);
            if age < TAP_HOLD_MS {
                return b;
            }
            if age < TAP_HOLD_MS + TAP_GAP_MS {
                return 0;
            }
            self.current = None;
        }
        match self.queue.pop_front() {
            Some(b) => {
                self.current = Some((b, now_ms));
                b
            }
            None => 0,
        }
    }
}

/// Puts the mouse's map output onto a reading: an axis only where it is further out.
pub fn merge_map_out(state: &mut PadState, out: &crate::map_mouse::Out) {
    let further = |s: &mut f32, v: f32| {
        if v.abs() > s.abs() {
            *s = v;
        }
    };
    further(&mut state.axes[AXIS_LX], out.lx);
    further(&mut state.axes[AXIS_LY], out.ly);
    further(&mut state.axes[AXIS_LT], out.lt);
    further(&mut state.axes[AXIS_RT], out.rt);
    if out.x {
        state.buttons |= BTN_X;
    }
    if out.ls {
        state.buttons |= BTN_LS;
    }
}

// --- Live state ---------------------------------------------------------------------------

static INSTALLED: AtomicBool = AtomicBool::new(false);
/// Cleared on detach: the detour then lets the call through untouched.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static MAP_ENABLED: AtomicBool = AtomicBool::new(true);
static PAUSE_ENABLED: AtomicBool = AtomicBool::new(true);
static TRACE: AtomicBool = AtomicBool::new(false);
static ROWS: AtomicUsize = AtomicUsize::new(crate::pause_mouse::DEFAULT_ROWS);
/// Set by the runtime tick from the game's UI apps.
static MAP_OPEN: AtomicBool = AtomicBool::new(false);
static PAUSE_UP: AtomicBool = AtomicBool::new(false);
static PAUSE_FIRST: AtomicBool = AtomicBool::new(false);
/// The mouse is ours at the last reading (game window in front, no UI of ours has the input).
static MOUSE_OURS: AtomicBool = AtomicBool::new(false);
/// Wheel movement (`WHEEL_DELTA` units, away from the player positive) not yet read.
static WHEEL: AtomicI32 = AtomicI32::new(0);
/// Pad readings seen, and the buttons of the last one (ours included), for the log.
static READINGS: AtomicU64 = AtomicU64::new(0);
static LAST_BUTTONS: AtomicU32 = AtomicU32::new(0);
static TRACE_AT: AtomicU64 = AtomicU64::new(0);

static DETOUR: Mutex<Option<EntryDetour>> = Mutex::new(None);
static TAPS: Mutex<TapQueue> = Mutex::new(TapQueue {
    queue: VecDeque::new(),
    current: None,
});
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct MouseState {
    map: MapMouse,
    pause: PauseMouse,
    last: Option<Instant>,
    /// The scripted mouse (`AMERICASM_MAP_MOUSE_TEST`) and when the map opened.
    test: Option<(Script, Option<Instant>)>,
    events: Vec<Event>,
    map_was_open: bool,
}

static MOUSE: Mutex<Option<MouseState>> = Mutex::new(None);

thread_local! {
    /// The reading's real `GetGamepadState`, set by the detour just before the call.
    static REAL_GET_STATE: Cell<usize> = const { Cell::new(0) };
}

type GetStateFn = unsafe extern "system" fn(usize, *mut PadState) -> bool;

/// What the detoured call goes through: every slot is [`pad_get_state`], so
/// `[FAKE_VTABLE + 0xb0]` is too.
static FAKE_VTABLE: [GetStateFn; GET_STATE_SLOT / 8 + 1] = [pad_get_state; GET_STATE_SLOT / 8 + 1];

fn now_ms() -> u64 {
    use std::sync::OnceLock;
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn note(s: String) {
    if let Ok(mut n) = NOTES.lock()
        && n.len() < 256
    {
        n.push(s);
    }
}

fn env_off(name: &str) -> bool {
    std::env::var(name).as_deref() == Ok("0")
}

/// Whether the pad hook is in.
pub fn installed() -> bool {
    INSTALLED.load(Ordering::Acquire)
}

/// Pad readings the hook has seen.
pub fn readings() -> u64 {
    READINGS.load(Ordering::Relaxed)
}

/// Puts the detour on the pad update's `GetGamepadState` call at `base + site_rva`.
pub fn install(base: usize, site_rva: usize) -> Result<(), String> {
    if env_off("AMERICASM_PAD_HOOK") {
        return Err("off (AMERICASM_PAD_HOOK=0)".into());
    }
    if INSTALLED.load(Ordering::Acquire) {
        return Ok(());
    }
    let site = base + site_rva;
    if !crate::discovery::is_readable_range(site, SITE_BYTES.len()) {
        return Err(format!("site {site_rva:#x} not readable"));
    }
    // SAFETY: the range was checked readable.
    let bytes = unsafe { std::slice::from_raw_parts(site as *const u8, SITE_BYTES.len()) };
    if bytes != SITE_BYTES {
        return Err(format!(
            "site {site_rva:#x} holds {bytes:02x?}, not the expected call"
        ));
    }
    MAP_ENABLED.store(!env_off("AMERICASM_MAP_MOUSE"), Ordering::Relaxed);
    PAUSE_ENABLED.store(!env_off("AMERICASM_PAUSE_MOUSE"), Ordering::Relaxed);
    TRACE.store(
        std::env::var("AMERICASM_PAD_TRACE").as_deref() == Ok("1"),
        Ordering::Relaxed,
    );
    if let Some(n) = std::env::var("AMERICASM_PAUSE_MOUSE_ROWS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| (1..=16).contains(n))
    {
        ROWS.store(n, Ordering::Relaxed);
    }
    // SAFETY: `site` is the 6-byte position-independent `call [rax+0xb0]` checked above; the
    // detour runs before it and only rewrites `rax`.
    let detour =
        unsafe { EntryDetour::install_safe(site, "asi::pad_get_gamepad_state", on_site, 0) }
            .map_err(|e| format!("{e:?}"))?;
    if let Ok(mut d) = DETOUR.lock() {
        *d = Some(detour);
    }
    ACTIVE.store(true, Ordering::Release);
    INSTALLED.store(true, Ordering::Release);
    Ok(())
}

/// Detach: the hook lets every reading through untouched from now on.
pub fn deactivate() {
    ACTIVE.store(false, Ordering::Release);
    MAP_OPEN.store(false, Ordering::Relaxed);
    PAUSE_UP.store(false, Ordering::Relaxed);
    PAUSE_FIRST.store(false, Ordering::Relaxed);
}

/// Before `call [rax+0xb0]`: keeps the real slot and points the call at [`FAKE_VTABLE`].
fn on_site(regs: &mut HookRegs, _user: usize) {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let slot = (regs.rax as usize).wrapping_add(GET_STATE_SLOT);
    if !crate::discovery::is_readable_range(slot, 8) {
        return;
    }
    // SAFETY: the reading's vtable slot, checked readable.
    let real = unsafe { std::ptr::read_unaligned(slot as *const usize) };
    if real == 0 {
        return;
    }
    REAL_GET_STATE.with(|r| r.set(real));
    regs.rax = FAKE_VTABLE.as_ptr() as u64;
}

/// The reading's `GetGamepadState`, then the mouse on top.
unsafe extern "system" fn pad_get_state(reading: usize, state: *mut PadState) -> bool {
    let real = REAL_GET_STATE.with(|r| r.replace(0));
    if real == 0 {
        return false;
    }
    // SAFETY: the call the title was about to make, with its arguments.
    let ok = unsafe { std::mem::transmute::<usize, GetStateFn>(real)(reading, state) };
    if !ok || state.is_null() || !ACTIVE.load(Ordering::Acquire) {
        return ok;
    }
    READINGS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the title's 28-byte state, just filled in by the real call.
    let state = unsafe { &mut *state };
    americasm_hook::ffi_guard("asi::pad_get_state", (), || on_reading(state));
    ok
}

fn on_reading(state: &mut PadState) {
    let now = now_ms();
    let player_buttons = state.buttons;
    let map_open = MAP_OPEN.load(Ordering::Relaxed) && MAP_ENABLED.load(Ordering::Relaxed);
    let pause_up = PAUSE_UP.load(Ordering::Relaxed);
    let first = PAUSE_FIRST.load(Ordering::Relaxed) && PAUSE_ENABLED.load(Ordering::Relaxed);
    let Ok(mut taps) = TAPS.lock() else { return };
    if !pause_up && !map_open {
        taps.clear();
    }
    state.buttons |= taps.step(now);
    let Ok(mut g) = MOUSE.lock() else { return };
    let m = g.get_or_insert_with(mouse_init);
    let wall = Instant::now();
    let dt = m.last.map_or(0.0, |l| wall.duration_since(l).as_secs_f32());
    m.last = Some(wall);
    let mouse = if map_open || first {
        read_mouse()
    } else {
        None
    };
    MOUSE_OURS.store(mouse.is_some(), Ordering::Relaxed);

    map_step(m, state, map_open, mouse, dt, wall);

    let pointer = mouse.map(|s| s.pointer);
    let rows = ROWS.load(Ordering::Relaxed);
    if let Some(act) = m.pause.step(
        pause_up,
        first,
        rows,
        player_buttons,
        now,
        pointer,
        taps.is_idle(),
    ) {
        let (what, taps_for) = match act {
            Act::Hover { row, taps } => (format!("pointer on row {row}"), taps),
            Act::Pick { row, taps } => (format!("click on row {row}: picking it"), taps),
            Act::Back => (
                "right click: back".to_owned(),
                vec![crate::pause_mouse::BTN_B],
            ),
        };
        note(format!(
            "{what} (taps {taps_for:x?}, now on row {} of {rows})",
            m.pause.selected()
        ));
        for b in taps_for {
            taps.push(b);
        }
    }
    LAST_BUTTONS.store(state.buttons, Ordering::Relaxed);
}

fn map_step(
    m: &mut MouseState,
    state: &mut PadState,
    map_open: bool,
    mouse: Option<RealMouse>,
    dt: f32,
    wall: Instant,
) {
    let (sample, aspect) = if let Some((script, since)) = m.test.as_mut() {
        if map_open {
            let t0 = *since.get_or_insert(wall);
            let ms = wall.duration_since(t0).as_millis() as u64;
            (script.sample(ms), 16.0 / 9.0)
        } else {
            if since.take().is_some() {
                script.rewind();
            }
            (Sample::default(), 16.0 / 9.0)
        }
    } else if map_open && let Some(r) = mouse {
        (r.sample, r.aspect)
    } else {
        // Wheel turns while the map is shut, or the mouse not ours, are not for it.
        WHEEL.store(0, Ordering::Relaxed);
        (Sample::default(), 16.0 / 9.0)
    };
    let open = map_open && (mouse.is_some() || m.test.is_some());
    if open != m.map_was_open {
        m.map_was_open = open;
        note(format!("map {}", if open { "open" } else { "shut" }));
    }
    let mut events = std::mem::take(&mut m.events);
    let out = m
        .map
        .step(open, sample, dt, (aspect / 2.0, 0.5), &mut events);
    for e in events.drain(..) {
        note(match e {
            Event::DragStart => format!("drag from {:.3} {:.3}", sample.x, sample.y),
            Event::DragEnd => format!("drag ended at {:.3} {:.3}", sample.x, sample.y),
            Event::Click(x, y) => format!("click at {x:.3} {y:.3}: moving it under the reticle"),
            Event::Waypoint => "waypoint: X pressed".into(),
            Event::Zoom(n) => format!("wheel {n:+}"),
            Event::Centre => "middle button: centre on the player".into(),
        });
    }
    m.events = events;
    merge_map_out(state, &out);
}

fn mouse_init() -> MouseState {
    let test = std::env::var_os("AMERICASM_MAP_MOUSE_TEST").and_then(|p| {
        let text = std::fs::read_to_string(&p).ok()?;
        match Script::parse(&text) {
            Ok(s) => {
                note("scripted map mouse on (AMERICASM_MAP_MOUSE_TEST)".into());
                Some((s, None))
            }
            Err(e) => {
                note(format!("AMERICASM_MAP_MOUSE_TEST: {e}"));
                None
            }
        }
    });
    MouseState {
        map: MapMouse::default(),
        pause: PauseMouse::default(),
        last: None,
        test,
        events: Vec::new(),
        map_was_open: false,
    }
}

/// The mouse at one reading.
#[derive(Debug, Clone, Copy)]
struct RealMouse {
    /// For the map: client heights, buttons, whole wheel notches.
    sample: Sample,
    /// Client width / height.
    aspect: f32,
    /// For the pause menu: pixels.
    pointer: Pointer,
}

/// The mouse now, when it is ours: the game window is in front and no UI of ours (chat, console,
/// focused NUI, overlay) has the input.
#[cfg(all(windows, target_arch = "x86_64"))]
fn read_mouse() -> Option<RealMouse> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetCursorPos, GetForegroundWindow,
    };
    let hwnd = crate::overlay_d3d12::captured_game_hwnd();
    if hwnd == 0
        || crate::input_gate::ui_owns_keyboard()
        || crate::overlay_d3d12::is_overlay_capturing_input()
    {
        return None;
    }
    let hwnd = hwnd as *mut core::ffi::c_void;
    let mut p = POINT { x: 0, y: 0 };
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: plain Win32 queries on the game's window.
    unsafe {
        if GetForegroundWindow() != hwnd
            || GetCursorPos(&mut p) == 0
            || ScreenToClient(hwnd, &mut p) == 0
            || GetClientRect(hwnd, &mut r) == 0
        {
            return None;
        }
    }
    // SAFETY: reads key state only.
    let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
    let w = (r.right - r.left).max(1) as f32;
    let h = (r.bottom - r.top).max(1) as f32;
    // Whole notches; a fine-scrolling wheel's rest stays for later.
    let notches = WHEEL.load(Ordering::Relaxed) / 120;
    WHEEL.fetch_sub(notches * 120, Ordering::Relaxed);
    let (left, right, middle) = (down(0x01), down(0x02), down(0x04));
    Some(RealMouse {
        sample: Sample {
            x: p.x as f32 / h,
            y: p.y as f32 / h,
            left,
            right,
            middle,
            wheel: notches,
        },
        aspect: w / h,
        pointer: Pointer {
            x: p.x as f32,
            y: p.y as f32,
            w,
            h,
            left,
            right,
        },
    })
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn read_mouse() -> Option<RealMouse> {
    None
}

/// A `WM_MOUSEWHEEL` on the game window (`delta` in `WHEEL_DELTA` units).
pub fn on_wheel(delta: i32) {
    if MAP_OPEN.load(Ordering::Relaxed) && INSTALLED.load(Ordering::Relaxed) {
        WHEEL.fetch_add(delta, Ordering::Relaxed);
    }
}

/// The Windows cursor should show: the mouse works on the screen that is up.
pub fn wants_cursor() -> bool {
    ACTIVE.load(Ordering::Acquire)
        && MOUSE_OURS.load(Ordering::Relaxed)
        && ((MAP_OPEN.load(Ordering::Relaxed) && MAP_ENABLED.load(Ordering::Relaxed))
            || (PAUSE_FIRST.load(Ordering::Relaxed) && PAUSE_ENABLED.load(Ordering::Relaxed)))
}

/// Runtime tick: which pause screens are up, then what the mouse did since the last tick goes
/// to the log.
pub fn sync_from_tick(base: usize) {
    if !INSTALLED.load(Ordering::Acquire) || !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let map = crate::pause_ui::map_open(base);
    let up = crate::pause_ui::pause_menu_visible(base) || map;
    let first = crate::pause_ui::pause_first_screen_open(base);
    MAP_OPEN.store(map, Ordering::Relaxed);
    PAUSE_UP.store(up, Ordering::Relaxed);
    if PAUSE_FIRST.swap(first, Ordering::Relaxed) != first {
        note(format!(
            "pause menu {} (rows {})",
            if first { "open" } else { "left" },
            ROWS.load(Ordering::Relaxed)
        ));
    }
    let notes = NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default();
    for n in notes {
        crate::diag_log::log("pad_mouse", &n);
    }
    if TRACE.load(Ordering::Relaxed) {
        let now = now_ms();
        if now.saturating_sub(TRACE_AT.load(Ordering::Relaxed)) >= 2_000 {
            TRACE_AT.store(now, Ordering::Relaxed);
            crate::diag_log::log(
                "pad_trace",
                &format!(
                    "readings={} buttons={:#06x} map_open={map} pause_up={up} first={first} mouse_ours={}",
                    readings(),
                    LAST_BUTTONS.load(Ordering::Relaxed),
                    MOUSE_OURS.load(Ordering::Relaxed)
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taps_are_held_then_released_one_at_a_time() {
        let mut q = TapQueue::default();
        assert!(q.is_idle());
        q.push(0x40);
        q.push(0x04);
        assert_eq!(q.step(0), 0x40);
        assert_eq!(q.step(TAP_HOLD_MS - 1), 0x40);
        assert_eq!(q.step(TAP_HOLD_MS), 0);
        assert_eq!(q.step(TAP_HOLD_MS + TAP_GAP_MS), 0x04);
        assert!(!q.is_idle());
        assert_eq!(q.step(2 * (TAP_HOLD_MS + TAP_GAP_MS)), 0);
        assert!(q.is_idle());
        q.push(0x08);
        q.clear();
        assert!(q.is_idle());
    }

    #[test]
    fn the_map_output_only_pushes_further() {
        let mut s = PadState {
            buttons: 0x0004,
            axes: [0.0, 0.0, 0.9, -0.1, 0.0, 0.0],
        };
        let out = crate::map_mouse::Out {
            lx: -0.5,
            ly: 0.4,
            lt: 0.0,
            rt: 1.0,
            x: true,
            ls: false,
        };
        merge_map_out(&mut s, &out);
        assert_eq!(s.axes, [0.0, 1.0, 0.9, 0.4, 0.0, 0.0]);
        assert_eq!(s.buttons, 0x0004 | BTN_X);
    }

    #[test]
    fn the_fake_vtable_slot_is_the_wrapper() {
        assert_eq!(FAKE_VTABLE.len() * 8, GET_STATE_SLOT + 8);
        assert_eq!(
            FAKE_VTABLE[GET_STATE_SLOT / 8] as usize,
            pad_get_state as GetStateFn as usize
        );
        assert_eq!(std::mem::size_of::<PadState>(), 28);
    }
}

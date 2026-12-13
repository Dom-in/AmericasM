//! The mouse on the game's pause map and pause menu, through the pad the title reads.
//!
//! The title reads pads only, through GameInput: once a frame its pad update asks each device's
//! latest reading for a 28-byte gamepad state (`mov rax, [r12]; call [rax+0xb0]`, pattern
//! `pad_get_gamepad_state_site`) and merges the devices (buttons OR-ed, each axis the larger
//! magnitude). Those two instructions jump to a small thunk of ours ([`build_thunk`]) that reads
//! the same vtable slot and calls [`pad_get_state`] with it, with the stack exactly as the title
//! left it for its own call; [`pad_get_state`] makes the real call and then adds what the mouse
//! means:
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
//!
//! The map's "Set Destination" is the pad's A, but larp's mouse-and-keyboard controls
//! (`LARP_CONTROLS=mnk`, `LARP_MNK=1`) ignore an injected A there and take Space instead. So in
//! that mode a map click also taps Space (tagged `SendInput`, as hold-to-run does);
//! `AMERICASM_MAP_SPACE=1` or `0` forces it on or off.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use americasm_hook::trampoline::TrampolineMem;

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

pub const BTN_A: u32 = 0x0004;
pub const BTN_LS: u32 = 0x1000;
const AXIS_LT: usize = 0;
const AXIS_RT: usize = 1;
const AXIS_LX: usize = 2;
const AXIS_LY: usize = 3;

/// The hooked instructions: `mov rax, [r12]; call qword ptr [rax+0xb0]` (the reading's
/// `GetGamepadState`, `rcx` the reading, `rdx` the state). Checked before they are patched.
const SITE_BYTES: [u8; 10] = [0x49, 0x8B, 0x04, 0x24, 0xFF, 0x90, 0xB0, 0x00, 0x00, 0x00];

/// The thunk the site jumps to:
///
/// ```text
/// mov rax, [r12]          ; the reading's vtable, as the title loads it
/// mov r8, [rax+0xb0]      ; its GetGamepadState
/// mov rax, imm64          ; pad_get_state(rcx = reading, rdx = state, r8 = real)
/// call rax
/// jmp [rip+0] ; dq back   ; the title's next instruction
/// ```
///
/// It is entered by a jump where the title would make its call, so `rsp` is 16-byte aligned with
/// the title's shadow space above it, exactly as for the call it replaces.
pub fn build_thunk(target: usize, back: usize) -> Vec<u8> {
    let mut c = Vec::with_capacity(40);
    c.extend_from_slice(&SITE_BYTES[..4]);
    c.extend_from_slice(&[0x4C, 0x8B, 0x80, 0xB0, 0x00, 0x00, 0x00]);
    c.extend_from_slice(&[0x48, 0xB8]);
    c.extend_from_slice(&(target as u64).to_le_bytes());
    c.extend_from_slice(&[0xFF, 0xD0]);
    c.extend_from_slice(&[0xFF, 0x25, 0x00, 0x00, 0x00, 0x00]);
    c.extend_from_slice(&(back as u64).to_le_bytes());
    c
}

/// The patch over [`SITE_BYTES`]: `jmp rel32` to the thunk, then `nop`s.
pub fn build_site_patch(disp: i32) -> [u8; 10] {
    let mut p = [0x90u8; 10];
    p[0] = 0xE9;
    p[1..5].copy_from_slice(&disp.to_le_bytes());
    p
}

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
    if out.accept {
        state.buttons |= BTN_A;
    }
    if out.ls {
        state.buttons |= BTN_LS;
    }
}

// --- Live state ---------------------------------------------------------------------------

static INSTALLED: AtomicBool = AtomicBool::new(false);
/// Cleared on detach: the hook then only makes the real call.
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

/// Mouse buttons (left, right, middle) that went down since the last pad reading. The title
/// reads the pad only about every 100 ms, so a short click can begin and end between two
/// readings; the window procedure latches each press here ([`on_button_down`]).
static PRESSED: [AtomicBool; 3] = [
    AtomicBool::new(false),
    AtomicBool::new(false),
    AtomicBool::new(false),
];
/// A map click was seen (pad thread); the tick then notes the blips as they were.
static CLICKED: AtomicBool = AtomicBool::new(false);
/// When A was last pressed for a click (ms on [`now_ms`]'s clock).
static CLICK_A_AT: AtomicU64 = AtomicU64::new(0);
/// A map click also taps Space (larp's mouse-and-keyboard "Set Destination"), see
/// [`space_for_destination`].
static SPACE_FOR_DESTINATION: AtomicBool = AtomicBool::new(false);
/// How long that Space is held (ms): over one pad/key read of the title (about 100 ms).
const DEST_SPACE_MS: u64 = 150;

/// Whether larp runs its mouse-and-keyboard controls (`LARP_CONTROLS=mnk` or `LARP_MNK=1`).
pub fn larp_mnk(controls: Option<&str>, mnk: Option<&str>) -> bool {
    controls.is_some_and(|c| c.trim().eq_ignore_ascii_case("mnk"))
        || mnk.is_some_and(|m| m.trim() == "1")
}

/// Whether a map click taps Space as well as the pad's A: with larp's mouse-and-keyboard
/// controls, unless `AMERICASM_MAP_SPACE` (`over`) says `0` or `1`.
pub fn space_for_destination(over: Option<&str>, mnk: bool) -> bool {
    match over.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => mnk,
    }
}

/// How long after a click the tick looks for the destination blip (ms).
const PROBE_MS: u64 = 3_000;

/// After a map click: the blips before it, to find the destination blip it makes.
struct ClickProbe {
    at_ms: u64,
    before: HashMap<u32, [f32; 3]>,
}

static PROBE: Mutex<Option<ClickProbe>> = Mutex::new(None);

/// The thunk's memory, kept for the life of the process.
static THUNK: Mutex<Option<TrampolineMem>> = Mutex::new(None);
static TAPS: Mutex<TapQueue> = Mutex::new(TapQueue {
    queue: VecDeque::new(),
    current: None,
});
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct MouseState {
    map: MapMouse,
    pause: PauseMouse,
    settings: crate::settings_mouse::SettingsMouse,
    last: Option<Instant>,
    /// The scripted mouse (`AMERICASM_MAP_MOUSE_TEST`) and when the map opened.
    test: Option<(Script, Option<Instant>)>,
    events: Vec<Event>,
    map_was_open: bool,
}

static MOUSE: Mutex<Option<MouseState>> = Mutex::new(None);

type GetStateFn = unsafe extern "system" fn(usize, *mut PadState) -> bool;
type PadGetStateFn = unsafe extern "system" fn(usize, *mut PadState, usize) -> bool;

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

/// Points the pad update's `GetGamepadState` call at `base + site_rva` through the thunk.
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
    let controls = std::env::var("LARP_CONTROLS").ok();
    let mnk_env = std::env::var("LARP_MNK").ok();
    let mnk = larp_mnk(controls.as_deref(), mnk_env.as_deref());
    let space = space_for_destination(std::env::var("AMERICASM_MAP_SPACE").ok().as_deref(), mnk);
    SPACE_FOR_DESTINATION.store(space, Ordering::Relaxed);
    note(format!(
        "larp controls: mouse_and_keyboard={mnk} (LARP_CONTROLS={} LARP_MNK={}); map destination \
         by {}",
        controls.as_deref().unwrap_or("unset"),
        mnk_env.as_deref().unwrap_or("unset"),
        if space { "Space and pad A" } else { "pad A" }
    ));
    let code = build_thunk(
        pad_get_state as PadGetStateFn as usize,
        site + SITE_BYTES.len(),
    );
    let thunk = TrampolineMem::allocate_and_seal(site, &code).map_err(|e| format!("{e:?}"))?;
    let disp =
        americasm_hook::trampoline::rel32(site + 5, thunk.addr()).map_err(|e| format!("{e:?}"))?;
    // Active before the jump goes in: the thunk may run as soon as it is written.
    ACTIVE.store(true, Ordering::Release);
    // SAFETY: `site` holds the 10 checked bytes (two whole instructions, nothing jumps between
    // them); `patch_code` suspends the other threads and refuses while one is inside them.
    if let Err(e) = unsafe { americasm_hook::trampoline::patch_code(site, &build_site_patch(disp)) }
    {
        ACTIVE.store(false, Ordering::Release);
        return Err(format!("{e:?}"));
    }
    if let Ok(mut t) = THUNK.lock() {
        *t = Some(thunk);
    }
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

/// Called by the thunk in place of the reading's `GetGamepadState` (`real`, read from the same
/// vtable slot the title calls): the real call with the title's own arguments, then the mouse on
/// top. When detaching, nothing is added.
unsafe extern "system" fn pad_get_state(reading: usize, state: *mut PadState, real: usize) -> bool {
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
    let settings = crate::settings_mouse::current();
    let mouse = if map_open || first || settings.is_some() {
        read_mouse()
    } else {
        for p in &PRESSED {
            p.store(false, Ordering::Relaxed);
        }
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
    let wheel = mouse.map_or(0, |s| s.sample.wheel);
    if let Some((what, taps_for)) =
        m.settings
            .step(settings.as_ref(), pointer, wheel, taps.is_idle())
    {
        note(format!("settings: {what} (taps {taps_for:x?})"));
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
            Event::Click(x, y) => {
                CLICKED.store(true, Ordering::Release);
                if m.map.slides() {
                    format!("click at {x:.3} {y:.3}: moving it under the reticle")
                } else {
                    format!("click at {x:.3} {y:.3}: reticle under the cursor")
                }
            }
            Event::Waypoint => {
                CLICK_A_AT.store(now_ms(), Ordering::Release);
                if SPACE_FOR_DESTINATION.load(Ordering::Relaxed) {
                    // larp's mouse-and-keyboard controls ignore the pad's A on the map: its
                    // "Set Destination" is Space, read from the keyboard.
                    crate::sprint_assist::tap_space_for(DEST_SPACE_MS);
                    "set destination: A pressed, Space tapped".into()
                } else {
                    "set destination: A pressed".into()
                }
            }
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
        map: MapMouse::with_slide(std::env::var("AMERICASM_MAP_CLICK_SLIDE").as_deref() == Ok("1")),
        pause: PauseMouse::default(),
        settings: crate::settings_mouse::SettingsMouse::default(),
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
    // Held now, or pressed since the last reading (a click shorter than the reading interval).
    let pressed = |i: usize| PRESSED[i].swap(false, Ordering::AcqRel);
    let (left, right, middle) = (
        down(0x01) | pressed(0),
        down(0x02) | pressed(1),
        down(0x04) | pressed(2),
    );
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

/// A mouse button went down on the game window (0 left, 1 right, 2 middle): kept for the next
/// pad reading while the map or the pause menu's first screen is up.
pub fn on_button_down(button: usize) {
    if button < PRESSED.len()
        && INSTALLED.load(Ordering::Relaxed)
        && (MAP_OPEN.load(Ordering::Relaxed)
            || PAUSE_FIRST.load(Ordering::Relaxed)
            || crate::settings_mouse::is_up())
    {
        PRESSED[button].store(true, Ordering::Release);
    }
}

/// A `WM_MOUSEWHEEL` on the game window (`delta` in `WHEEL_DELTA` units).
pub fn on_wheel(delta: i32) {
    if (MAP_OPEN.load(Ordering::Relaxed) || crate::settings_mouse::is_up())
        && INSTALLED.load(Ordering::Relaxed)
    {
        WHEEL.fetch_add(delta, Ordering::Relaxed);
    }
}

/// The Windows cursor should show: the mouse works on the screen that is up.
pub fn wants_cursor() -> bool {
    ACTIVE.load(Ordering::Acquire)
        && MOUSE_OURS.load(Ordering::Relaxed)
        && ((MAP_OPEN.load(Ordering::Relaxed) && MAP_ENABLED.load(Ordering::Relaxed))
            || (PAUSE_FIRST.load(Ordering::Relaxed) && PAUSE_ENABLED.load(Ordering::Relaxed))
            || crate::settings_mouse::is_up())
}

/// Runtime tick: which pause screens are up, what a map click did, then what the mouse did since
/// the last tick goes to the log. `blip_pool_global` is the address of the blip pool pointer.
pub fn sync_from_tick(base: usize, blip_pool_global: usize) {
    if !INSTALLED.load(Ordering::Acquire) || !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    probe_click(base, blip_pool_global);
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

/// After a map click: notes the blips as they were, and once A went in, logs the blip that came
/// or moved (the destination) with its world position, or that none did within [`PROBE_MS`].
fn probe_click(base: usize, blip_pool_global: usize) {
    let Ok(mut probe) = PROBE.lock() else { return };
    let now = now_ms();
    if CLICKED.swap(false, Ordering::AcqRel) {
        let hovered = crate::pause_ui::map_hovered_blip_handle(base);
        let before: HashMap<u32, [f32; 3]> = live_blips(blip_pool_global).into_iter().collect();
        crate::diag_log::log(
            "pad_mouse",
            &format!(
                "click: reticle on blip {} ({} blips before)",
                hovered.map_or("none".to_owned(), |h| format!("{h:#x}")),
                before.len()
            ),
        );
        *probe = Some(ClickProbe { at_ms: now, before });
        return;
    }
    let Some(p) = probe.as_ref() else { return };
    let a_at = CLICK_A_AT.load(Ordering::Acquire);
    if a_at >= p.at_ms {
        let changed = changed_blips(&p.before, &live_blips(blip_pool_global));
        if !changed.is_empty() {
            for (h, [x, y, z]) in changed.iter().take(4) {
                crate::diag_log::log(
                    "pad_mouse",
                    &format!(
                        "destination: blip {h:#x} at world {x:.1} {y:.1} {z:.1} ({} ms after A)",
                        now.saturating_sub(a_at)
                    ),
                );
            }
            *probe = None;
            return;
        }
    }
    if now.saturating_sub(p.at_ms) >= PROBE_MS {
        crate::diag_log::log(
            "pad_mouse",
            &format!(
                "destination: no blip came or moved within {PROBE_MS} ms of the click (A {})",
                if a_at >= p.at_ms {
                    "pressed"
                } else {
                    "not pressed"
                }
            ),
        );
        *probe = None;
    }
}

/// Blips that are in `now` but not in `before`, or moved more than 1 m.
pub fn changed_blips(
    before: &HashMap<u32, [f32; 3]>,
    now: &[(u32, [f32; 3])],
) -> Vec<(u32, [f32; 3])> {
    now.iter()
        .filter(|(h, p)| {
            before.get(h).is_none_or(|b| {
                let d = (0..3).map(|i| (b[i] - p[i]).powi(2)).sum::<f32>();
                d > 1.0
            })
        })
        .copied()
        .collect()
}

/// Blip slot layout (build b99f876b; the same reads as the story-blip sweep): pool pointer at the
/// global (low 4 bits tagged), storage +0, stride +8, capacity +0xc, slot flags +0x28, allocated
/// mask +0x30; in a blip, world position +0xd0, handle +0x140, pending delete +0x14a.
const BLIP_STRIDE: usize = 0x150;
const BLIP_POS_OFF: usize = 0xd0;
const BLIP_HANDLE_OFF: usize = 0x140;
const BLIP_PENDING_DELETE_OFF: usize = 0x14a;

/// Every live blip: handle and world position.
fn live_blips(blip_pool_global: usize) -> Vec<(u32, [f32; 3])> {
    use crate::discovery::is_readable_range;
    let rd64 = |a: usize| {
        // SAFETY: each caller checks the range first.
        unsafe { std::ptr::read_unaligned(a as *const u64) as usize & !0xf }
    };
    let rd32 = |a: usize| {
        // SAFETY: each caller checks the range first.
        unsafe { std::ptr::read_unaligned(a as *const u32) }
    };
    let mut out = Vec::new();
    if !is_readable_range(blip_pool_global, 8) {
        return out;
    }
    let pool = rd64(blip_pool_global);
    if pool < 0x1_0000 || !is_readable_range(pool, 0x38) {
        return out;
    }
    let (storage, stride, cap) = (
        rd64(pool),
        rd32(pool + 8) as usize,
        rd32(pool + 0xc) as usize,
    );
    let (flags, mask) = (rd64(pool + 0x28), rd32(pool + 0x30));
    if storage == 0
        || flags == 0
        || mask == 0
        || stride != BLIP_STRIDE
        || cap == 0
        || cap > 8192
        || !is_readable_range(flags, cap * 4)
        || !is_readable_range(storage, cap * BLIP_STRIDE)
    {
        return out;
    }
    for i in 0..cap {
        if (!rd32(flags + i * 4)) & mask != 0 {
            continue;
        }
        let b = storage + i * BLIP_STRIDE;
        // SAFETY: inside the storage range checked above.
        if unsafe { *((b + BLIP_PENDING_DELETE_OFF) as *const u8) } != 0 {
            continue;
        }
        let pos = [0, 4, 8].map(|o| f32::from_bits(rd32(b + BLIP_POS_OFF + o)));
        out.push((rd32(b + BLIP_HANDLE_OFF), pos));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larp_mouse_and_keyboard_mode_is_read_from_either_variable() {
        assert!(larp_mnk(Some("mnk"), None));
        assert!(larp_mnk(Some(" MNK "), Some("0")));
        assert!(larp_mnk(None, Some("1")));
        assert!(!larp_mnk(Some("pad"), Some("0")));
        assert!(!larp_mnk(None, None));
    }

    #[test]
    fn space_follows_the_mode_unless_forced() {
        assert!(space_for_destination(None, true));
        assert!(!space_for_destination(None, false));
        assert!(space_for_destination(Some("1"), false));
        assert!(!space_for_destination(Some("0"), true));
        assert!(space_for_destination(Some("x"), true));
    }

    #[test]
    fn only_new_or_moved_blips_count() {
        let before: HashMap<u32, [f32; 3]> = [(1, [0.0, 0.0, 0.0]), (2, [10.0, 10.0, 0.0])]
            .into_iter()
            .collect();
        let now = [
            (1, [0.2, 0.0, 0.0]),
            (2, [50.0, 10.0, 0.0]),
            (3, [-5.0, 7.0, 1.0]),
        ];
        assert_eq!(
            changed_blips(&before, &now),
            vec![(2, [50.0, 10.0, 0.0]), (3, [-5.0, 7.0, 1.0])]
        );
    }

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
            buttons: 0x0040,
            axes: [0.0, 0.0, 0.9, -0.1, 0.0, 0.0],
        };
        let out = crate::map_mouse::Out {
            lx: -0.5,
            ly: 0.4,
            lt: 0.0,
            rt: 1.0,
            accept: true,
            ls: false,
        };
        merge_map_out(&mut s, &out);
        assert_eq!(s.axes, [0.0, 1.0, 0.9, 0.4, 0.0, 0.0]);
        assert_eq!(s.buttons, 0x0040 | BTN_A);
    }

    #[test]
    fn the_site_patch_is_a_jump_then_nops() {
        let p = build_site_patch(-0x10);
        assert_eq!(
            p,
            [0xE9, 0xF0, 0xFF, 0xFF, 0xFF, 0x90, 0x90, 0x90, 0x90, 0x90]
        );
        assert_eq!(std::mem::size_of::<PadState>(), 28);
    }

    static SEEN_REAL: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn fake_get_state(reading: usize, state: *mut PadState) -> bool {
        // SAFETY: the test's own state.
        unsafe { (*state).buttons = 0x55 };
        reading != 0
    }

    unsafe extern "system" fn spy(reading: usize, state: *mut PadState, real: usize) -> bool {
        SEEN_REAL.store(real, Ordering::Relaxed);
        // SAFETY: `real` is `fake_get_state`, read by the thunk from the object's vtable.
        let ok = unsafe { std::mem::transmute::<usize, GetStateFn>(real)(reading, state) };
        // SAFETY: the test's own state.
        unsafe { (*state).buttons |= 0x0100 };
        ok
    }

    /// Runs the thunk as the title would reach it: `r12` the reading, `rcx` the reading, `rdx`
    /// the state, the reading's vtable slot `+0xb0` the real function; the thunk must call the
    /// target with the real function and come back to the code after the site.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_thunk_calls_the_target_with_the_real_function_and_comes_back() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
        };
        // push r12; sub rsp, 0x20; mov r12, rcx
        let pro: [u8; 9] = [0x41, 0x54, 0x48, 0x83, 0xEC, 0x20, 0x49, 0x89, 0xCC];
        // add rsp, 0x20; pop r12; ret
        let epi: [u8; 7] = [0x48, 0x83, 0xC4, 0x20, 0x41, 0x5C, 0xC3];
        let mut vtable = [0usize; 0xB0 / 8 + 1];
        vtable[0xB0 / 8] = fake_get_state as GetStateFn as usize;
        let object = [vtable.as_ptr() as usize];
        let reading = object.as_ptr() as usize;
        // SAFETY: a fresh page of our own, then calling the code written there.
        unsafe {
            let page = VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_EXECUTE_READWRITE,
            ) as usize;
            assert_ne!(page, 0);
            let thunk_len = build_thunk(0, 0).len();
            let back = page + pro.len() + thunk_len;
            let mut code = pro.to_vec();
            code.extend(build_thunk(spy as PadGetStateFn as usize, back));
            code.extend_from_slice(&epi);
            std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len());
            let run: extern "C" fn(usize, *mut PadState) -> bool = std::mem::transmute(page);
            let mut state = PadState::default();
            assert!(run(reading, &mut state));
            assert_eq!(state.buttons, 0x55 | 0x0100);
            assert_eq!(
                SEEN_REAL.load(Ordering::Relaxed),
                fake_get_state as GetStateFn as usize
            );
            VirtualFree(page as *mut _, 0, MEM_RELEASE);
        }
    }
}

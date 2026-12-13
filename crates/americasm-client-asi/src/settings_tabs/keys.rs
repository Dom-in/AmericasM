//! The keyboard as the settings tabs need it: how many times the menus' accept (Enter) was
//! pressed, and a key capture for the Key Binds page.
//!
//! Read with `GetAsyncKeyState` from our own thread (our calls do not go through the input
//! gate). While a capture waits, and until the keys pressed for it are let go, the input gate
//! keeps the keyboard from the game, so the key (or the Esc that cancels) does nothing there.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const VK_RETURN: u32 = 0x0D;
const VK_ESCAPE: u32 = 0x1B;

/// Poll interval while settings are visible and the game is foreground.
const ACTIVE_POLL: Duration = Duration::from_millis(10);
/// Reduced poll interval while settings are closed, UI-blocked, or the game is unfocused.
const INACTIVE_POLL: Duration = Duration::from_millis(100);

/// Live input-routing context sampled on each worker step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PollContext {
    game_foreground: bool,
    settings_visible: bool,
    ui_blocked: bool,
}

impl PollContext {
    const fn is_active(self) -> bool {
        self.game_foreground && self.settings_visible && !self.ui_blocked
    }
}

/// Edge-tracking state for the keyboard worker across active/inactive transitions.
#[derive(Debug, Default)]
struct WorkerState {
    was_active: bool,
    enter_down: bool,
}

/// Result of one keyboard worker step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StepOutcome {
    accept_edge: bool,
    capture_gated: bool,
    sleep: Duration,
}

/// What a key capture ended with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Captured {
    /// This key (a virtual key a binding can name).
    Key(u32),
    /// Keep the key (Esc).
    Cancel,
}

#[derive(Default)]
struct Capture {
    /// Waiting for a key.
    waiting: bool,
    /// Keys down when the capture started (or the key just taken): not news until let go.
    held: Vec<u32>,
    got: Option<Captured>,
}

static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);
/// Times Enter went down.
static ACCEPTS: AtomicU32 = AtomicU32::new(0);

/// The keys a capture can take: those a binding can name, and Esc (cancel).
fn capturable() -> impl Iterator<Item = u32> {
    (0x03..=0xFE_u32).filter(|&k| k == VK_ESCAPE || crate::keybinds::key_name_for_vk(k).is_some())
}

/// One step of a capture with `down` saying which keys are down: forgets the held keys let go,
/// then takes the first new key. Esc cancels.
fn capture_scan(held: &mut Vec<u32>, down: &dyn Fn(u32) -> bool) -> Option<Captured> {
    held.retain(|&k| down(k));
    let k = capturable().find(|&k| down(k) && !held.contains(&k))?;
    held.push(k);
    Some(if k == VK_ESCAPE {
        Captured::Cancel
    } else {
        Captured::Key(k)
    })
}

#[cfg(windows)]
fn key_down(vk: u32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: reads key state only.
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

#[cfg(not(windows))]
fn key_down(_vk: u32) -> bool {
    false
}

#[cfg(windows)]
fn is_game_foreground() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let hwnd = crate::overlay_d3d12::captured_game_hwnd();
    if hwnd == 0 {
        return false;
    }
    // SAFETY: plain Win32 foreground window query compared with the captured game HWND.
    unsafe { GetForegroundWindow() == hwnd as *mut core::ffi::c_void }
}

#[cfg(not(windows))]
fn is_game_foreground() -> bool {
    false
}

fn live_poll_context() -> PollContext {
    let (_game_paused, nui_blocked, overlay_capturing) =
        crate::overlay_d3d12::gameplay_input_suppression_reasons();
    PollContext {
        game_foreground: is_game_foreground(),
        settings_visible: super::focused().is_some(),
        ui_blocked: nui_blocked || overlay_capturing,
    }
}

fn cancel_capture(capture: &mut Option<Capture>) {
    if let Some(c) = capture.as_mut() {
        if c.waiting {
            c.waiting = false;
            c.got = Some(Captured::Cancel);
        }
        c.held.clear();
    }
}

fn capture_step_inner(capture: &mut Option<Capture>, down: &dyn Fn(u32) -> bool) -> bool {
    let Some(c) = capture.as_mut() else {
        return false;
    };
    if c.waiting {
        if let Some(got) = capture_scan(&mut c.held, down) {
            c.waiting = false;
            c.got = Some(got);
        }
        return true;
    }
    c.held.retain(|&k| down(k));
    !c.held.is_empty()
}

fn worker_step(
    state: &mut WorkerState,
    capture: &mut Option<Capture>,
    ctx: PollContext,
    down: &dyn Fn(u32) -> bool,
) -> StepOutcome {
    if !ctx.is_active() {
        cancel_capture(capture);
        state.was_active = false;
        state.enter_down = false;
        return StepOutcome {
            accept_edge: false,
            capture_gated: false,
            sleep: INACTIVE_POLL,
        };
    }

    let enter = down(VK_RETURN);
    let accept_edge = if !state.was_active {
        // Returning from focus loss, chat, or another screen: discard already-held key edges.
        state.was_active = true;
        state.enter_down = enter;
        if let Some(c) = capture.as_mut()
            && c.waiting
        {
            for k in capturable().filter(|&k| down(k)) {
                if !c.held.contains(&k) {
                    c.held.push(k);
                }
            }
        }
        false
    } else {
        let capture_waiting = capture.as_ref().is_some_and(|c| c.waiting);
        let edge = !capture_waiting && enter && !state.enter_down;
        state.enter_down = enter;
        edge
    };

    let capture_gated = capture_step_inner(capture, down);
    StepOutcome {
        accept_edge,
        capture_gated,
        sleep: ACTIVE_POLL,
    }
}

/// Starts waiting for a key: from now the game gets no keys until one is pressed and let go.
pub fn capture_start() {
    let ctx = live_poll_context();
    if !ctx.is_active() {
        *CAPTURE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Capture {
            waiting: false,
            held: Vec::new(),
            got: Some(Captured::Cancel),
        });
        crate::input_gate::set_capture_gated(false);
        return;
    }
    let held = capturable().filter(|&k| key_down(k)).collect();
    *CAPTURE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Capture {
        waiting: true,
        held,
        got: None,
    });
    crate::input_gate::set_capture_gated(true);
}

/// Stops waiting (nothing taken).
pub fn capture_stop() {
    if let Some(c) = CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        c.waiting = false;
    }
}

/// What the capture ended with, once.
pub fn capture_take() -> Option<Captured> {
    CAPTURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|c| c.got.take())
}

/// One step of the capture; whether the game must not get the keyboard now.
#[cfg(test)]
fn capture_step(down: &dyn Fn(u32) -> bool) -> bool {
    let mut g = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    if !live_poll_context().is_active() {
        cancel_capture(&mut g);
        return false;
    }
    capture_step_inner(&mut g, down)
}

/// How many times Enter has been pressed.
pub fn accepts() -> u32 {
    ACCEPTS.load(Ordering::Relaxed)
}

/// Watches the keyboard, for ever (its own thread): counts Enter presses and runs the capture.
pub fn run() {
    let mut state = WorkerState::default();
    let mut sleep = INACTIVE_POLL;
    loop {
        std::thread::sleep(sleep);
        let ctx = live_poll_context();
        let outcome = {
            let mut g = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
            worker_step(&mut state, &mut g, ctx, &key_down)
        };
        if outcome.accept_edge {
            ACCEPTS.fetch_add(1, Ordering::Relaxed);
        }
        crate::input_gate::set_capture_gated(outcome.capture_gated);
        sleep = outcome.sleep;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_takes_the_first_new_key_and_esc_cancels() {
        // Enter (which started the capture) is held: not news, and not bindable anyway.
        let mut held = vec![0x0D];
        assert_eq!(capture_scan(&mut held, &|k| k == 0x0D), None);
        // Enter let go, V pressed.
        assert_eq!(
            capture_scan(&mut held, &|k| k == u32::from(b'V')),
            Some(Captured::Key(0x56))
        );
        // V still held: nothing new.
        assert_eq!(capture_scan(&mut held, &|k| k == 0x56), None);
        let mut held = Vec::new();
        assert_eq!(
            capture_scan(&mut held, &|k| k == 0x1B),
            Some(Captured::Cancel)
        );
        // Backspace is reserved: not taken.
        let mut held = Vec::new();
        assert_eq!(capture_scan(&mut held, &|k| k == 0x08), None);
    }

    #[test]
    fn u12_capture_cancels_and_does_not_bind_when_unfocused_or_settings_closed() {
        // In unit tests no game HWND is foreground and settings are not visible:
        // starting/stepping a capture must cancel instead of binding background keystrokes.
        capture_start();
        let gated = capture_step(&|k| k == u32::from(b'V'));
        assert!(!gated, "unfocused capture must release the input gate");
        assert_eq!(
            capture_take(),
            Some(Captured::Cancel),
            "unfocused capture must cancel instead of binding 'V'"
        );
    }

    #[test]
    fn u12_focus_loss_cancels_rebind_discards_held_edges_and_sleeps_when_inactive() {
        let active = PollContext {
            game_foreground: true,
            settings_visible: true,
            ui_blocked: false,
        };
        let alt_tabbed = PollContext {
            game_foreground: false,
            settings_visible: true,
            ui_blocked: false,
        };
        let chat_open = PollContext {
            game_foreground: true,
            settings_visible: true,
            ui_blocked: true,
        };
        let settings_closed = PollContext {
            game_foreground: true,
            settings_visible: false,
            ui_blocked: false,
        };

        let mut state = WorkerState::default();
        let mut cap = Some(Capture {
            waiting: true,
            held: Vec::new(),
            got: None,
        });

        // 1. Active in settings: capture is gated and polls at ACTIVE_POLL.
        let out = worker_step(&mut state, &mut cap, active, &|_| false);
        assert_eq!(out.sleep, ACTIVE_POLL);
        assert!(out.capture_gated);
        assert!(!out.accept_edge);

        // 2. Alt-Tab away and type 'V' + Enter in another app: cancels capture, no accept, sleeps longer.
        let out = worker_step(
            &mut state,
            &mut cap,
            alt_tabbed,
            &|k| k == u32::from(b'V') || k == VK_RETURN,
        );
        assert_eq!(out.sleep, INACTIVE_POLL);
        assert!(!out.capture_gated);
        assert!(!out.accept_edge);
        assert_eq!(cap.as_mut().and_then(|c| c.got.take()), Some(Captured::Cancel));

        // 3. Return to foreground with Enter STILL held: edge must be discarded!
        let out = worker_step(&mut state, &mut cap, active, &|k| k == VK_RETURN);
        assert_eq!(out.sleep, ACTIVE_POLL);
        assert!(!out.accept_edge, "held Enter on return must not count as accept");

        // 4. Release Enter, then press Enter cleanly: now counts as an accept edge.
        assert!(!worker_step(&mut state, &mut cap, active, &|_| false).accept_edge);
        assert!(worker_step(&mut state, &mut cap, active, &|k| k == VK_RETURN).accept_edge);
        assert!(
            !worker_step(&mut state, &mut cap, active, &|k| k == VK_RETURN).accept_edge,
            "held Enter must not repeat"
        );

        // 5. Open chat (ui_blocked) or close settings (controller menu / gameplay):
        // Enter must NOT be counted and worker sleeps at INACTIVE_POLL.
        assert!(!worker_step(&mut state, &mut cap, active, &|_| false).accept_edge);
        for inactive_ctx in [chat_open, settings_closed] {
            let out = worker_step(&mut state, &mut cap, inactive_ctx, &|k| k == VK_RETURN);
            assert!(!out.accept_edge);
            assert!(!out.capture_gated);
            assert_eq!(out.sleep, INACTIVE_POLL);
        }

        // 6. Start a capture right before returning with 'K' already held: held 'K' is discarded.
        let mut cap = Some(Capture {
            waiting: true,
            held: Vec::new(),
            got: None,
        });
        let out = worker_step(&mut state, &mut cap, active, &|k| k == u32::from(b'K'));
        assert!(out.capture_gated);
        assert_eq!(
            cap.as_ref().and_then(|c| c.got),
            None,
            "key already held on focus return must not be captured"
        );
        // Pressing a fresh key 'M' after return succeeds.
        let out = worker_step(&mut state, &mut cap, active, &|k| k == u32::from(b'M'));
        assert!(out.capture_gated);
        assert_eq!(
            cap.as_mut().and_then(|c| c.got.take()),
            Some(Captured::Key(u32::from(b'M')))
        );
    }
}

//! The keyboard as the settings tabs need it: how many times the menus' accept (Enter) was
//! pressed, and a key capture for the Key Binds page.
//!
//! Read with `GetAsyncKeyState` from our own thread (our calls do not go through the input
//! gate). While a capture waits, and until the keys pressed for it are let go, the input gate
//! keeps the keyboard from the game, so the key (or the Esc that cancels) does nothing there.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

const VK_RETURN: u32 = 0x0D;
const VK_ESCAPE: u32 = 0x1B;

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

/// Starts waiting for a key: from now the game gets no keys until one is pressed and let go.
pub fn capture_start() {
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
fn capture_step(down: &dyn Fn(u32) -> bool) -> bool {
    let mut g = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(c) = g.as_mut() else {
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

/// How many times Enter has been pressed.
pub fn accepts() -> u32 {
    ACCEPTS.load(Ordering::Relaxed)
}

/// Watches the keyboard, for ever (its own thread): counts Enter presses and runs the capture.
pub fn run() {
    let mut enter_down = false;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(10));
        let enter = key_down(VK_RETURN);
        if enter && !enter_down {
            ACCEPTS.fetch_add(1, Ordering::Relaxed);
        }
        enter_down = enter;
        crate::input_gate::set_capture_gated(capture_step(&key_down));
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
}

//! Feeds client Lua's FiveM-style controls (`IsControlPressed(group, control)` and friends) and
//! hides the inputs of disabled controls from the game.
//!
//! Each runtime tick (once a game frame) [`poll_frame`] reads the keys of the control table with
//! our own `GetAsyncKeyState` import (the game's import is filtered by [`crate::input_gate`],
//! ours is not), the player's pad from [`crate::pad_input`]'s reading hook and the wheel from the
//! window procedure. After the script tick [`publish_blocks`] hands the keys and pad buttons of
//! the controls scripts disabled to the game-side filters: the `GetAsyncKeyState` filter for keys
//! and mouse buttons, the pad hook for pad buttons and triggers. The look axes read the mouse
//! movement [`crate::mouse_sens`] counts and the pad sticks; mouse movement is not filtered.

use std::sync::atomic::{AtomicI32, Ordering};

use americasm_script_lua::controls::{BlockMasks, ControlFrame, polled_vks};

/// Wheel movement since the last frame poll (`WHEEL_DELTA` units, up positive).
static WHEEL: AtomicI32 = AtomicI32::new(0);

/// A `WM_MOUSEWHEEL` on the game window.
pub fn on_wheel(delta: i32) {
    WHEEL.fetch_add(delta, Ordering::Relaxed);
}

/// One frame of input for the scripts. Nothing is read while another app has the focus.
pub fn poll_frame(suppressed: bool) -> ControlFrame {
    let wheel = WHEEL.swap(0, Ordering::Relaxed);
    // Taken every frame, so movement while another app had the focus is not saved up.
    let mouse = crate::mouse_sens::take_script_mouse();
    let mut frame = ControlFrame {
        suppressed,
        ..ControlFrame::default()
    };
    if !crate::runtime::game_window_is_foreground() {
        return frame;
    }
    frame.wheel = wheel;
    frame.mouse = mouse;
    frame.sticks = crate::pad_input::script_sticks();
    read_keys(&mut frame);
    let (buttons, triggers) = crate::pad_input::script_pad();
    frame.pad_buttons = buttons;
    frame.pad_triggers = triggers;
    frame
}

#[cfg(windows)]
fn read_keys(frame: &mut ControlFrame) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    for &vk in polled_vks() {
        // SAFETY: Win32 `GetAsyncKeyState` is safe to poll from any thread.
        if unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000 != 0 {
            frame.set_key(usize::from(vk));
        }
    }
}

#[cfg(not(windows))]
fn read_keys(_frame: &mut ControlFrame) {
    let _ = polled_vks();
}

/// Hands the inputs of disabled controls to the game-side filters (an empty set lifts them).
pub fn publish_blocks(masks: &BlockMasks) {
    crate::input_gate::set_script_blocked(masks.vks);
    crate::pad_input::set_script_block(masks.pad_buttons, masks.left_trigger, masks.right_trigger);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_is_taken_once() {
        on_wheel(120);
        on_wheel(120);
        let _ = poll_frame(false);
        assert_eq!(WHEEL.load(Ordering::Relaxed), 0);
    }
}

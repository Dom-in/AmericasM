//! The game's own highlight mode (both sticks: loot and doors glow) and focus mode, switched for
//! every player by the server's `[story]` switches.
//!
//! Both are abilities the game gives the player's character, not scripts of their own. The
//! game's main story script hands them out a few seconds after the world loads (see
//! `boot_spawn::STORY_MAIN_SCRIPT`), and the game runs them from then on. A switch set to `true`
//! turns its ability off on the player's character; set back to `false`, it is turned on again.
//! Time stays at normal speed in multiplayer either way (`stability_hooks` locks the time
//! scale), so focus mode never slows anyone down.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use americasm_proto::SpDisableSwitches;

use crate::native_invoker::{NativeCallArgs, NativeGuid};

/// The game's "turn this ability off or on" call: `(ped, slot, off)`.
pub const SET_ABILITY_OFF: u64 = 0x10FE_878A_519C_8447;

/// The ability slot of focus mode: the one with a meter.
pub const FOCUS_SLOT: usize = 0;
/// The ability slot of highlight mode.
pub const HIGHLIGHT_SLOT: usize = 1;
/// How many ability slots the player's character has.
pub const SLOTS: usize = 2;

/// A hidden ability is turned off again this often, because the story script hands the
/// abilities out afresh after a respawn or a change of character.
pub const REFRESH_EVERY: Duration = Duration::from_secs(1);

/// Which slots are off for `switches`.
pub fn slots_off(switches: &SpDisableSwitches) -> [bool; SLOTS] {
    let mut off = [false; SLOTS];
    off[FOCUS_SLOT] = switches.disable_focus_mode;
    off[HIGHLIGHT_SLOT] = switches.disable_highlight_mode;
    off
}

/// The calls to make, per slot: `Some(off)` to tell the game, `None` to leave the slot alone.
///
/// `told` is what the game was last told for this character (`false` for a new one: the game
/// starts every ability on). A slot is told when what it should be has changed, and a slot that
/// is off is told again on a `refresh`. A slot that is on is never told twice, so the game stays
/// free to turn its own ability off for a while.
pub fn plan(told: [bool; SLOTS], want: [bool; SLOTS], refresh: bool) -> [Option<bool>; SLOTS] {
    let mut out = [None; SLOTS];
    for slot in 0..SLOTS {
        if want[slot] != told[slot] || (refresh && want[slot]) {
            out[slot] = Some(want[slot]);
        }
    }
    out
}

/// What the game was last told, and for which character.
#[derive(Clone, Copy, Debug, Default)]
pub struct Told {
    ped: Option<NativeGuid>,
    off: [bool; SLOTS],
    at: Option<Instant>,
}

impl Told {
    /// The calls due now for `ped` and `want`.
    pub fn due(&self, ped: NativeGuid, want: [bool; SLOTS], now: Instant) -> [Option<bool>; SLOTS] {
        let same_ped = self.ped == Some(ped);
        let told = if same_ped { self.off } else { [false; SLOTS] };
        let refresh = !same_ped
            || self
                .at
                .is_none_or(|at| now.saturating_duration_since(at) >= REFRESH_EVERY);
        plan(told, want, refresh)
    }

    /// True when there is nothing to do for `want` right now, whoever the character is: no
    /// ability is or should be off, or the game was told the same within [`REFRESH_EVERY`].
    pub fn idle(&self, want: [bool; SLOTS], now: Instant) -> bool {
        if want == [false; SLOTS] && self.off == [false; SLOTS] {
            return true;
        }
        want == self.off
            && self
                .at
                .is_some_and(|at| now.saturating_duration_since(at) < REFRESH_EVERY)
    }

    /// Notes that the game now knows `want` for `ped`.
    pub fn done(&mut self, ped: NativeGuid, want: [bool; SLOTS], now: Instant) {
        *self = Self {
            ped: Some(ped),
            off: want,
            at: Some(now),
        };
    }
}

static TOLD: Mutex<Told> = Mutex::new(Told {
    ped: None,
    off: [false; SLOTS],
    at: None,
});

/// Once per client tick in the world: keeps the player's abilities in line with `switches`.
/// `ped` looks up the local player's character, and is only asked when a call is due.
///
/// The client tick comes on more than one thread and the game answers these calls only on its
/// script thread, so a tick on another thread leaves the work for the next one.
///
/// # Safety
/// Inside the client tick. `ped` must give the local player's live character, or `None`.
pub unsafe fn tick(
    switches: &SpDisableSwitches,
    now: Instant,
    ped: impl FnOnce() -> Option<NativeGuid>,
) {
    let want = slots_off(switches);
    let Ok(mut told) = TOLD.lock() else {
        return;
    };
    if told.idle(want, now) || !crate::native_invoker::is_on_script_main_thread() {
        return;
    }
    let Some(ped) = ped() else {
        return;
    };
    let due = told.due(ped, want, now);
    for (slot, off) in due.iter().enumerate() {
        let Some(off) = *off else {
            continue;
        };
        let mut args = NativeCallArgs::with_returns(0);
        args.push_guid(ped);
        args.push_i32(slot as i32);
        args.push_bool(off);
        // SAFETY: on the game's script thread, with the argument layout the game's own story
        // script uses for this call.
        if unsafe { crate::native_invoker::invoke_sync_optional(SET_ABILITY_OFF, &mut args) }
            .is_none()
        {
            // Not answered: leave the note as it is, so the next tick tries again.
            return;
        }
    }
    if told.ped != Some(ped) || told.off != want {
        crate::diag_log::log(
            "story_abilities",
            &format!(
                "focus_off={} highlight_off={}",
                want[FOCUS_SLOT], want[HIGHLIGHT_SLOT]
            ),
        );
    }
    told.done(ped, want, now);
}

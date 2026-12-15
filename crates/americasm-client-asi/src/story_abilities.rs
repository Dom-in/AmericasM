//! The game's own highlight mode (both sticks: loot and doors glow) and focus mode, switched for
//! every player by the server's `[story]` switches.
//!
//! Both are abilities the game gives the player's character, not scripts of their own. The
//! game's main story script hands them out a few seconds after the world loads (see
//! `boot_spawn::STORY_MAIN_SCRIPT`), and the game runs them from then on. The client hands out
//! any that are missing with the same call, so a respawn, a change of character or a session
//! without that script still has them. A switch set to `true` means its ability is never
//! handed out, by the client or by the story script (`story_guard` drops that call); one
//! handed out earlier is kept off tick by tick, because the game forgets a single "off" within
//! the second. Set back to `false`, it is turned on again.
//! Time stays at normal speed in multiplayer either way (`stability_hooks` locks the time
//! scale), so focus mode never slows anyone down.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use americasm_proto::SpDisableSwitches;

use crate::native_invoker::{NativeCallArgs, NativeGuid};

/// The game's "give this character an ability" call: `(ped, kind, slot)`.
pub const SET_ABILITY_KIND: u64 = 0x5FA5_23DC_FF45_CCC2;
/// The game's "does this character have this ability" call: `(ped, slot) -> bool`.
pub const HAS_ABILITY: u64 = 0xA062_B76B_2193_7A68;
/// The game's "turn this ability off or on" call: `(ped, slot, off)`.
pub const SET_ABILITY_OFF: u64 = 0x10FE_878A_519C_8447;

/// The ability slot of focus mode: the one with a meter.
pub const FOCUS_SLOT: usize = 0;
/// The ability slot of highlight mode.
pub const HIGHLIGHT_SLOT: usize = 1;
/// How many ability slots the player's character has.
pub const SLOTS: usize = 2;
/// The kind of ability the game's story script puts in each slot.
pub const KINDS: [i32; SLOTS] = [2, 9];

/// How often the character is asked which abilities it has. A respawn or a change of character
/// starts without any, so this is also how long a new character waits for its abilities.
pub const CHECK_EVERY: Duration = Duration::from_secs(1);

/// Which slots are off for `switches`.
pub fn slots_off(switches: &SpDisableSwitches) -> [bool; SLOTS] {
    let mut off = [false; SLOTS];
    off[FOCUS_SLOT] = switches.disable_focus_mode;
    off[HIGHLIGHT_SLOT] = switches.disable_highlight_mode;
    off
}

/// One call to the game about one ability slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    /// Hand the ability out.
    Give,
    /// Turn it off.
    Off,
    /// Turn it back on after an [`Call::Off`].
    On,
}

/// The call one slot needs, if any.
///
/// `want_off` is the server's switch, `has` whether the character has the ability, and `held`
/// whether the game was told to keep it off. A shown ability the character lacks is handed out,
/// and one that was held off is turned on again. A hidden ability is never handed out; one the
/// character already has is told off, every time this is asked.
pub fn plan(want_off: bool, has: bool, held: bool) -> Option<Call> {
    match (want_off, has) {
        (false, false) => Some(Call::Give),
        (false, true) => held.then_some(Call::On),
        (true, true) => Some(Call::Off),
        (true, false) => None,
    }
}

/// What is known about the local character's abilities.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keeper {
    /// Which abilities the character had at the last check.
    has: [bool; SLOTS],
    /// Which slots the game was told to keep off, and not told otherwise since.
    held: [bool; SLOTS],
    checked_at: Option<Instant>,
    /// Hand-outs so far, per slot.
    gives: [u32; SLOTS],
    /// The switches at the last tick that did any work, for the log.
    logged: Option<[bool; SLOTS]>,
}

impl Keeper {
    /// A keeper that knows nothing yet.
    pub const fn new() -> Self {
        Self {
            has: [false; SLOTS],
            held: [false; SLOTS],
            checked_at: None,
            gives: [0; SLOTS],
            logged: None,
        }
    }

    /// True when it is time to ask the character which abilities it has.
    pub fn check_due(&self, now: Instant) -> bool {
        self.checked_at
            .is_none_or(|at| now.saturating_duration_since(at) >= CHECK_EVERY)
    }

    /// Notes what the character has.
    pub fn checked(&mut self, has: [bool; SLOTS], now: Instant) {
        self.has = has;
        self.checked_at = Some(now);
    }

    /// The calls due this tick for `want`. `fresh` is true on a tick that just checked the
    /// character: only then is an ability handed out, so a character that cannot take one is
    /// asked once per check and not once per tick.
    pub fn due(&self, want: [bool; SLOTS], fresh: bool) -> [Option<Call>; SLOTS] {
        let mut out = [None; SLOTS];
        for slot in 0..SLOTS {
            out[slot] = plan(want[slot], self.has[slot], self.held[slot])
                .filter(|call| fresh || *call != Call::Give);
        }
        out
    }

    /// True when this tick has work for `want`: a check, or a call that does not wait for one.
    pub fn busy(&self, want: [bool; SLOTS], now: Instant) -> bool {
        self.check_due(now) || self.due(want, false).iter().any(Option::is_some)
    }

    /// Notes that `call` was made for `slot`. True when it is worth a log line: the first
    /// hand-out of a slot, and then every hundredth.
    pub fn made(&mut self, slot: usize, call: Call) -> bool {
        match call {
            Call::Give => {
                self.has[slot] = true;
                self.gives[slot] = self.gives[slot].saturating_add(1);
                self.gives[slot] % 100 == 1
            }
            Call::Off => {
                self.held[slot] = true;
                false
            }
            Call::On => {
                self.held[slot] = false;
                false
            }
        }
    }
}

static KEEPER: Mutex<Keeper> = Mutex::new(Keeper::new());

/// Calls one of the ability natives for `ped` with `cells` after it. `None` when the game did
/// not answer, otherwise what it returned (zero for a call that returns nothing).
///
/// # Safety
/// On the game's script thread, with the local player's live character.
unsafe fn invoke(hash: u64, ped: NativeGuid, cells: &[u64]) -> Option<u64> {
    let mut args = NativeCallArgs::with_returns(u32::from(hash == HAS_ABILITY));
    args.push_guid(ped);
    for cell in cells {
        args.push_u64(*cell);
    }
    // SAFETY: on the game's script thread (checked by the caller), with the argument layout
    // the game's own story script uses for these calls.
    unsafe { crate::native_invoker::invoke_sync_optional(hash, &mut args) }.map(|r| r.as_u64())
}

/// Once per client tick in the world: keeps the player's abilities in line with `switches`.
/// `ped` looks up the local player's character, and is only asked when there is work.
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
    crate::story_guard::set_hidden_slots(want);
    let Ok(mut keeper) = KEEPER.lock() else {
        return;
    };
    if !keeper.busy(want, now) || !crate::native_invoker::is_on_script_main_thread() {
        return;
    }
    let Some(ped) = ped() else {
        return;
    };
    let fresh = keeper.check_due(now);
    if fresh {
        let mut has = [false; SLOTS];
        for (slot, h) in has.iter_mut().enumerate() {
            // SAFETY: on the game's script thread, checked above.
            let Some(v) = (unsafe { invoke(HAS_ABILITY, ped, &[slot as u64]) }) else {
                // Not answered: try again on the next tick.
                return;
            };
            *h = v & 0xFF != 0;
        }
        keeper.checked(has, now);
    }
    for (slot, due) in keeper.due(want, fresh).into_iter().enumerate() {
        let Some(due) = due else {
            continue;
        };
        // SAFETY: on the game's script thread, checked above.
        let answered = unsafe {
            match due {
                Call::Give => invoke(SET_ABILITY_KIND, ped, &[KINDS[slot] as u64, slot as u64]),
                Call::Off => invoke(SET_ABILITY_OFF, ped, &[slot as u64, 1]),
                Call::On => invoke(SET_ABILITY_OFF, ped, &[slot as u64, 0]),
            }
        };
        if answered.is_none() {
            return;
        }
        if keeper.made(slot, due) {
            crate::diag_log::log(
                "story_abilities",
                &format!(
                    "gave slot={slot} kind={} times={}",
                    KINDS[slot], keeper.gives[slot]
                ),
            );
        }
    }
    if keeper.logged != Some(want) {
        keeper.logged = Some(want);
        crate::diag_log::log(
            "story_abilities",
            &format!(
                "focus_off={} highlight_off={}",
                want[FOCUS_SLOT], want[HIGHLIGHT_SLOT]
            ),
        );
    }
}

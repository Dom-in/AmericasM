//! Keeps the game's main story script from changing the multiplayer world.
//!
//! The script runs in multiplayer for the controls that hang off it (the radio wheel, and the
//! highlight and focus abilities; see `boot_spawn::STORY_MAIN_SCRIPT`). Left alone it also does
//! what it does at the start of a story: it swaps the player's character for the story's own,
//! moves the player, and sets the game's clock, speed and weather. Seen live, that put the
//! player under the ground on arrival and had the server pull the player back over and over.
//!
//! So the entry of each native in [`GUARDED`] is hooked, and a call that comes from the story
//! script is dropped before it runs ([`Rule::Skip`]) or only logged ([`Rule::Watch`]). Calls
//! from the client itself and from server scripts go through untouched. The first calls of
//! each kind are logged as `story_guard`, so a game run shows what the script tried.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

use crate::boot_spawn::STORY_MAIN_SCRIPT;

/// What happens to a guarded native when the story script calls it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Dropped: the native does not run. Only for natives that return nothing.
    Skip,
    /// Runs, and is logged: something to look at if the script still misbehaves.
    Watch,
    /// "Give this character an ability": dropped when the server hides that ability, logged
    /// otherwise (the line shows the script got as far as handing its abilities out).
    AbilityKind,
}

/// One guarded native: a name for the log, its hash, what to do, and whether the story script
/// may run at all when this one could not be hooked.
#[derive(Clone, Copy, Debug)]
pub struct Guarded {
    pub name: &'static str,
    pub hash: u64,
    pub rule: Rule,
    pub must: bool,
}

const fn skip(name: &'static str, hash: u64, must: bool) -> Guarded {
    Guarded {
        name,
        hash,
        rule: Rule::Skip,
        must,
    }
}

const fn watch(name: &'static str, hash: u64) -> Guarded {
    Guarded {
        name,
        hash,
        rule: Rule::Watch,
        must: false,
    }
}

/// The natives the story script is kept from, or watched at.
pub const GUARDED: &[Guarded] = &[
    // The game's speed and pause: multiplayer runs at one speed for everyone.
    skip("set_time_scale", 0xAF7A_B7A9_697D_509F, true),
    skip("set_game_paused", 0xD74E_21B5_0513_F772, false),
    // The player's character: the server's, never the story's.
    skip("set_player_model", 0x895C_EAF9_12BF_C7FF, true),
    // Where the player is: the server's spawn and the player's own feet decide.
    skip("set_entity_coords", 0xF9F5_FD94_F97B_C258, true),
    skip("set_entity_coords_no_offset", 0x53E2_5C7A_DC65_CCAE, true),
    skip(
        "set_entity_coords_and_heading",
        0x41ED_1695_DFC4_1002,
        false,
    ),
    skip(
        "set_entity_coords_and_heading_no_offset",
        0xA3DF_0FC3_F6E7_1CA9,
        false,
    ),
    skip(
        "set_entity_coords_no_offset_deferred",
        0x8A3B_B2FC_B350_7760,
        false,
    ),
    skip("start_player_teleport", 0xA122_59A4_2077_DD3A, true),
    skip(
        "network_resurrect_local_player",
        0x557C_5304_15DC_3B61,
        false,
    ),
    // What is streamed in follows the player, not a story scene somewhere else.
    skip("set_focus_pos_and_vel", 0x99BA_BF1D_DA09_1077, false),
    // Time of day and weather come from the server.
    skip("set_clock_time", 0x04D2_1127_C5AD_3A60, false),
    skip("advance_clock_time_to", 0x1772_F4E2_FE7B_8AF5, false),
    skip("pause_clock", 0x6D40_C881_B2E5_A6F3, false),
    skip("set_weather_type", 0x01F6_A4A5_A6E8_B0E5, false),
    skip("set_weather_type_frozen", 0x247E_EB50_28B5_3208, false),
    Guarded {
        name: "set_ability_kind",
        hash: crate::story_abilities::SET_ABILITY_KIND,
        rule: Rule::AbilityKind,
        must: false,
    },
    watch("freeze_entity_position", 0x294E_68AB_8261_0485),
    watch("set_entity_visible", 0x37B2_7ED0_E86B_4B03),
    watch("set_entity_invincible", 0x3BD9_0347_5A3C_78C9),
    watch("set_entity_heading", 0xBA3B_9AE4_30D4_63F9),
    watch("set_entity_velocity", 0x9169_2E90_E366_4484),
    watch("render_script_cams", 0x1B6B_D1B0_CCD7_EE98),
    watch("set_everyone_ignore_player", 0x76DA_47AD_CB9C_F589),
    watch("clear_ped_tasks_immediately", 0x834C_DF67_555C_B075),
    watch("warp_ped_out_of_vehicle", 0x44C8_8ED0_1F49_E127),
    watch("task_warp_ped_into_vehicle", 0xEE3A_097B_6582_F6EB),
    watch("set_ped_into_vehicle", 0x61E3_F9C2_08A4_F29D),
    watch("resurrect_ped", 0x7463_9FCA_8E43_717C),
    watch("new_load_scene_start_sphere", 0x40D0_E830_AEC0_755A),
];

/// What the guard does with one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Not the story script's call, or one it may make: runs as it is.
    Run,
    /// Dropped.
    Skip,
    /// Runs, and is logged.
    Watch,
}

/// The verdict for a call to a native under `rule`.
///
/// `running` is the game script this thread is running, `own_call` whether the client itself is
/// making the call (its calls happen on the same thread, after a script has run), `hidden` the
/// ability slots the server hides, one bit each, and `cells` the call's arguments.
pub fn verdict(rule: Rule, running: u32, own_call: bool, hidden: u8, cells: &[u64]) -> Verdict {
    if own_call || running != STORY_MAIN_SCRIPT {
        return Verdict::Run;
    }
    match rule {
        Rule::Skip => Verdict::Skip,
        Rule::Watch => Verdict::Watch,
        // (ped, ped, kind, slot): the character takes two cells.
        Rule::AbilityKind => match cells.get(3) {
            Some(slot) if *slot < 8 && hidden & (1 << *slot) != 0 => Verdict::Skip,
            _ => Verdict::Watch,
        },
    }
}

thread_local! {
    /// The game script this thread is running, from the script run hook.
    static RUNNING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The script run hook, on a game script thread: the script about to run there.
pub fn note_running_script(prog_hash: u32) {
    RUNNING.with(|c| c.set(prog_hash));
}

/// Set once every hook the story script may not run without is in place.
static READY: AtomicBool = AtomicBool::new(false);
/// The ability slots the server hides, one bit each.
static HIDDEN_SLOTS: AtomicU8 = AtomicU8::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static WATCHED: AtomicU64 = AtomicU64::new(0);

/// True once the story script may run: its guard is in place.
pub fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// Tells the guard which ability slots the server hides.
pub fn set_hidden_slots(off: [bool; crate::story_abilities::SLOTS]) {
    let mut bits = 0u8;
    for (slot, off) in off.iter().enumerate() {
        if *off {
            bits |= 1 << slot;
        }
    }
    HIDDEN_SLOTS.store(bits, Ordering::Relaxed);
}

/// Test only: guarded natives the story script may call after all, as a bit per table index.
static LET_THROUGH: AtomicU64 = AtomicU64::new(0);

/// Test only: the table indexes named in `list` (names from [`GUARDED`], separated by commas),
/// as bits. `AMERICASM_STORY_GUARD_ALLOW` takes such a list, to find out in a game run which
/// dropped call the story script cannot do without: a native on it is watched, not dropped.
pub fn let_through_bits(list: &str) -> u64 {
    let mut bits = 0u64;
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if let Some(index) = GUARDED
            .iter()
            .position(|g| g.name.eq_ignore_ascii_case(name))
        {
            bits |= 1 << index;
        }
    }
    bits
}

/// Calls of the story script dropped and watched so far.
pub fn counts() -> (u64, u64) {
    (
        SKIPPED.load(Ordering::Relaxed),
        WATCHED.load(Ordering::Relaxed),
    )
}

/// Most argument cells of a call that are read and logged.
const MAX_CELLS: usize = 10;
/// Most log lines one guarded native gets.
const MAX_LINES: u32 = 40;

static LINES: [AtomicU32; 64] = [const { AtomicU32::new(0) }; 64];
static SEEN: Mutex<Option<std::collections::HashSet<u64>>> = Mutex::new(None);

const _: () = assert!(GUARDED.len() <= 64);

/// Entry of a guarded native.
fn on_guarded_native(regs: &mut americasm_hook::HookRegs, index: usize) {
    let Some(g) = GUARDED.get(index) else {
        return;
    };
    let running = RUNNING.with(std::cell::Cell::get);
    // The usual case, as cheap as it gets: not the story script's call.
    if running != STORY_MAIN_SCRIPT || crate::native_invoker::in_own_call() {
        return;
    }
    let mut cells = [0u64; MAX_CELLS];
    let mut n = 0;
    let ctx = regs.rcx as usize;
    if crate::discovery::is_readable_range(ctx, 0x18) {
        // SAFETY: 0x18 readable bytes checked above: the argument pointer and the two counts.
        let (args, argc) = unsafe {
            (
                (ctx as *const usize).read_unaligned(),
                ((ctx + 0x10) as *const u32).read_unaligned() as usize,
            )
        };
        let want = argc.min(MAX_CELLS);
        if want > 0 && crate::discovery::is_readable_range(args, want * 8) {
            for (k, c) in cells.iter_mut().enumerate().take(want) {
                // SAFETY: `want` cells readable, checked above.
                *c = unsafe { ((args + k * 8) as *const u64).read_unaligned() };
            }
            n = want;
        }
    }
    let hidden = HIDDEN_SLOTS.load(Ordering::Relaxed);
    let mut v = verdict(g.rule, running, false, hidden, &cells[..n]);
    if v == Verdict::Skip && LET_THROUGH.load(Ordering::Relaxed) & (1 << index) != 0 {
        v = Verdict::Watch;
    }
    match v {
        Verdict::Run => return,
        Verdict::Skip => {
            regs.skip_call = 1;
            SKIPPED.fetch_add(1, Ordering::Relaxed);
        }
        Verdict::Watch => {
            WATCHED.fetch_add(1, Ordering::Relaxed);
        }
    }
    // One line per different call, and not many per native: some come every frame.
    let key = crate::ability_probe::trace_key(index, running, &cells[..n], false);
    {
        let Ok(mut seen) = SEEN.lock() else {
            return;
        };
        if !seen.get_or_insert_with(Default::default).insert(key) {
            return;
        }
    }
    if LINES[index].fetch_add(1, Ordering::Relaxed) >= MAX_LINES {
        return;
    }
    let shown: Vec<String> = cells[..n].iter().map(|c| format!("{c:#x}")).collect();
    crate::diag_log::log(
        "story_guard",
        &format!(
            "{} {} cells=[{}]",
            if v == Verdict::Skip { "skip" } else { "watch" },
            g.name,
            shown.join(",")
        ),
    );
}

/// What [`install`] found: natives hooked, natives the game does not have, and the names of
/// those that could not be hooked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub hooked: usize,
    pub missing: Vec<&'static str>,
    pub failed: Vec<&'static str>,
}

impl Installed {
    /// True when the story script may run: every native it must be kept from is hooked.
    pub fn safe(&self) -> bool {
        let lost = |name: &&'static str| GUARDED.iter().any(|g| g.must && g.name == *name);
        !self.missing.iter().any(lost) && !self.failed.iter().any(lost)
    }
}

static INSTALL: std::sync::Once = std::sync::Once::new();

/// Hooks the natives in [`GUARDED`], once. Call when the native index is built and before the
/// story script first runs; until this has succeeded [`ready`] is false and the script run hook
/// keeps the story script out.
///
/// # Safety
/// The native index must be the running game's.
pub unsafe fn install() {
    INSTALL.call_once(|| {
        let mut out = Installed::default();
        let allow = std::env::var("AMERICASM_STORY_GUARD_ALLOW").unwrap_or_default();
        let bits = let_through_bits(&allow);
        if bits != 0 {
            LET_THROUGH.store(bits, Ordering::Relaxed);
            crate::diag_log::log("story_guard", &format!("let_through={allow}"));
        }
        if crate::native_invoker::native_index_len() == 0 {
            crate::diag_log::log("story_guard", "no native index: story script stays off");
            return;
        }
        for (index, g) in GUARDED.iter().enumerate() {
            let Some(handler) = crate::native_invoker::resolve_native_handler(g.hash) else {
                out.missing.push(g.name);
                continue;
            };
            // SAFETY: the handler is a function entry from the scan of the game's native
            // stubs. Skipping is sound: a native's caller reads nothing but the return slot,
            // and only natives that return nothing are ever skipped.
            match unsafe {
                americasm_hook::EntryDetour::install_skippable_safe(
                    handler,
                    "asi::story_guard",
                    on_guarded_native,
                    index,
                )
            } {
                Ok(detour) => {
                    out.hooked += 1;
                    // Kept for the whole session: never unhooked.
                    std::mem::forget(detour);
                }
                Err(_) => out.failed.push(g.name),
            }
        }
        let safe = out.safe();
        READY.store(safe, Ordering::Release);
        crate::diag_log::log(
            "story_guard",
            &format!(
                "hooked={} of {} ready={safe} missing=[{}] failed=[{}]",
                out.hooked,
                GUARDED.len(),
                out.missing.join(","),
                out.failed.join(",")
            ),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_story_scripts_own_calls_are_dropped() {
        let story = STORY_MAIN_SCRIPT;
        // The story script moves the player: dropped.
        assert_eq!(verdict(Rule::Skip, story, false, 0, &[]), Verdict::Skip);
        // The same native called by the client itself (a server teleport, a script's
        // SetEntityCoords) right after the story script ran on that thread: runs.
        assert_eq!(verdict(Rule::Skip, story, true, 0, &[]), Verdict::Run);
        // Another game script, or none: runs.
        assert_eq!(
            verdict(Rule::Skip, 0xb407_af85, false, 0, &[]),
            Verdict::Run
        );
        assert_eq!(verdict(Rule::Skip, 0, false, 0, &[]), Verdict::Run);
        // A watched native runs either way; only the story script's call is logged.
        assert_eq!(verdict(Rule::Watch, story, false, 0, &[]), Verdict::Watch);
        assert_eq!(verdict(Rule::Watch, story, true, 0, &[]), Verdict::Run);
    }

    #[test]
    fn the_story_script_cannot_hand_out_an_ability_the_server_hides() {
        let story = STORY_MAIN_SCRIPT;
        // (ped, ped, kind, slot), as the script calls it for highlight mode.
        let highlight = [0xea0b, 0x2000, 9, 1];
        let focus = [0xea0b, 0x2000, 2, 0];
        assert_eq!(
            verdict(Rule::AbilityKind, story, false, 0, &highlight),
            Verdict::Watch
        );
        assert_eq!(
            verdict(Rule::AbilityKind, story, false, 0b10, &highlight),
            Verdict::Skip
        );
        assert_eq!(
            verdict(Rule::AbilityKind, story, false, 0b10, &focus),
            Verdict::Watch
        );
        assert_eq!(
            verdict(Rule::AbilityKind, story, false, 0b01, &focus),
            Verdict::Skip
        );
        // The client's own hand-out is never dropped here: it decides for itself.
        assert_eq!(
            verdict(Rule::AbilityKind, story, true, 0b11, &highlight),
            Verdict::Run
        );
        // Too few cells to tell the slot: left alone.
        assert_eq!(
            verdict(Rule::AbilityKind, story, false, 0b11, &[1, 2]),
            Verdict::Watch
        );
    }

    #[test]
    fn the_table_is_sound() {
        // No hash twice (two hooks on one entry), no name twice (the log tells them apart).
        for (i, a) in GUARDED.iter().enumerate() {
            for b in &GUARDED[i + 1..] {
                assert_ne!(a.hash, b.hash, "{} and {}", a.name, b.name);
                assert_ne!(a.name, b.name);
            }
            // Only a native that is dropped can be one the script may not run without.
            assert!(!a.must || a.rule == Rule::Skip, "{}", a.name);
        }
        // The calls seen live to break a session are all dropped.
        for name in ["set_time_scale", "set_player_model", "set_entity_coords"] {
            let g = GUARDED.iter().find(|g| g.name == name).expect(name);
            assert_eq!(g.rule, Rule::Skip);
            assert!(g.must);
        }
    }

    #[test]
    fn the_story_script_stays_off_unless_every_needed_hook_is_in() {
        let mut got = Installed {
            hooked: GUARDED.len(),
            ..Installed::default()
        };
        assert!(got.safe());
        // A watched native or a lesser one missing: still safe.
        got.missing.push("set_entity_visible");
        got.failed.push("set_weather_type");
        assert!(got.safe());
        // One the script may not run without: not safe, whether missing or not hookable.
        got.failed.push("set_entity_coords");
        assert!(!got.safe());
        got.failed.pop();
        got.missing.push("set_player_model");
        assert!(!got.safe());
    }

    #[test]
    fn the_test_setting_names_natives_to_let_through() {
        assert_eq!(let_through_bits(""), 0);
        assert_eq!(let_through_bits("no_such_native"), 0);
        let model = GUARDED
            .iter()
            .position(|g| g.name == "set_player_model")
            .unwrap();
        let coords = GUARDED
            .iter()
            .position(|g| g.name == "set_entity_coords")
            .unwrap();
        assert_eq!(let_through_bits("set_player_model"), 1 << model);
        assert_eq!(
            let_through_bits(" SET_PLAYER_MODEL , set_entity_coords,"),
            (1 << model) | (1 << coords)
        );
    }

    #[test]
    fn hidden_slots_are_kept_as_bits() {
        set_hidden_slots([false, true]);
        assert_eq!(HIDDEN_SLOTS.load(Ordering::Relaxed), 0b10);
        set_hidden_slots([true, false]);
        assert_eq!(HIDDEN_SLOTS.load(Ordering::Relaxed), 0b01);
        set_hidden_slots([false, false]);
        assert_eq!(HIDDEN_SLOTS.load(Ordering::Relaxed), 0);
    }
}

//! The game's own highlight mode (both sticks: loot and doors glow), its red tint on alarmed
//! doors, and focus mode, switched for every player by the server's `[story]` switches.
//!
//! In multiplayer `JustNoScript` kills every game script it does not know, and with them these
//! modes. A switch set to `false` lets the scripts that run its mode keep running, and starts
//! them when they are not; set back to `true`, they are taken off the list and `JustNoScript`
//! stops them on their next run. Time stays at normal speed in multiplayer either way
//! (`stability_hooks` locks the time scale), so focus mode never slows anyone down.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use americasm_proto::SpDisableSwitches;

use crate::discovery::ResolvedCombatVehicleSync;

/// The game scripts that run each mode, by the switch that hides it.
/// Filled in from in-game check 19 in `docs/SYNC_GAP_LIST.md`.
pub const ABILITY_SCRIPTS: &[(&str, &[u32])] = &[
    ("disable_highlight_mode", &[]),
    ("disable_alarm_highlight", &[]),
    ("disable_focus_mode", &[]),
];

/// Reads a test table in place of [`ABILITY_SCRIPTS`]:
/// `disable_highlight_mode=0x1234,0x5678;disable_focus_mode=9abc`. Unknown switch names and bad
/// hashes are skipped.
pub fn parse_ability_scripts(raw: &str) -> Vec<(String, Vec<u32>)> {
    raw.split(';')
        .filter_map(|part| {
            let (name, hashes) = part.split_once('=')?;
            let name = name.trim();
            ABILITY_SCRIPTS.iter().any(|(n, _)| *n == name).then(|| {
                (
                    name.to_owned(),
                    crate::boot_spawn::parse_script_hash_list(hashes),
                )
            })
        })
        .collect()
}

/// The table in use: `AMERICASM_ABILITY_SCRIPTS` when set (tests), else [`ABILITY_SCRIPTS`].
fn table() -> &'static [(String, Vec<u32>)] {
    static TABLE: OnceLock<Vec<(String, Vec<u32>)>> = OnceLock::new();
    TABLE.get_or_init(|| match std::env::var("AMERICASM_ABILITY_SCRIPTS") {
        Ok(raw) if !raw.trim().is_empty() => {
            let t = parse_ability_scripts(&raw);
            crate::diag_log::log("story_abilities", &format!("test_table={t:x?}"));
            t
        }
        _ => ABILITY_SCRIPTS
            .iter()
            .map(|(n, h)| ((*n).to_owned(), h.to_vec()))
            .collect(),
    })
}

/// The scripts that must run for `switches`, sorted and without repeats. The alarm tint only
/// counts while highlight mode is on, and a script shared by a hidden and a shown mode runs.
pub fn wanted_scripts(switches: &SpDisableSwitches, table: &[(String, Vec<u32>)]) -> Vec<u32> {
    let mut out: Vec<u32> = table
        .iter()
        .filter(|(name, _)| switches.get(name) == Some(false))
        .filter(|(name, _)| name != "disable_alarm_highlight" || !switches.disable_highlight_mode)
        .flat_map(|(_, hashes)| hashes.iter().copied())
        .filter(|h| *h != 0)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// What changes from `old` to `new` (both sorted): `(to start, to stop)`.
pub fn plan(old: &[u32], new: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let add = new.iter().filter(|h| !old.contains(h)).copied().collect();
    let drop = old.iter().filter(|h| !new.contains(h)).copied().collect();
    (add, drop)
}

/// The scripts let through so far.
static APPLIED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Brings the allow list in line with `switches`. Cheap; call whenever the switches may change,
/// including before the world loads, so the game's own start of a script is not killed.
pub fn sync(switches: &SpDisableSwitches) -> Vec<u32> {
    let wanted = wanted_scripts(switches, table());
    let Ok(mut applied) = APPLIED.lock() else {
        return wanted;
    };
    let (add, drop) = plan(&applied, &wanted);
    for h in &add {
        if !crate::boot_spawn::allow_extra_script(*h) {
            crate::diag_log::log(
                "story_abilities",
                &format!("allow_list_full hash=0x{h:08x}"),
            );
        }
    }
    for h in &drop {
        crate::boot_spawn::disallow_extra_script(*h);
        crate::hud_script_probe::forget(*h);
    }
    if !add.is_empty() || !drop.is_empty() {
        crate::diag_log::log(
            "story_abilities",
            &format!("on={add:08x?} off={drop:08x?} running={wanted:08x?}"),
        );
    }
    applied.clone_from(&wanted);
    wanted
}

/// Once per script tick in the world: syncs the list and keeps each wanted script running.
///
/// # Safety
/// Main thread only, inside the script tick.
pub unsafe fn tick(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    switches: &SpDisableSwitches,
    now: Instant,
) {
    for hash in sync(switches) {
        // SAFETY: same contract as this function.
        unsafe { crate::hud_script_probe::keep_running(base, cv, hash, now) };
    }
}

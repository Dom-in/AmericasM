//! The game's pause menu, trimmed for multiplayer: only Map and Settings stay. Game (the story's
//! saves), Store, Help and Photo Studio go, and so does the Photo Studio button prompt at the
//! bottom of the menu.
//!
//! The menu is built anew from its data each time it opens. Each entry is a UI panel with a data
//! id of its own (the same in every run) and the game's own "shown" bytes; with those cleared
//! before the list is laid out the game leaves the entry out: no gap, and it cannot be selected.
//! The panels' calls come through [`crate::ui_panels`] (shared with the settings tabs). The
//! Photo Studio prompt is a record of the menu's input prompts (action, label, input): emptied
//! before the menu takes it over, neither the prompt nor its button is there. The prompt class's
//! vtable is hooked here.
//!
//! The pause menu's mouse ([`crate::pause_mouse`]) counts 2 rows while the trim is on.
//!
//! On by default in multiplayer, with every pattern of [`ResolvedPauseTrim`] resolved;
//! `AMERICASM_PAUSE_TRIM=0` turns it off.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::discovery::ResolvedPauseTrim;
use crate::ui_panels::heap;

/// Where a panel's "shown" bytes are (u16; 0 leaves the entry out of the list).
const PANEL_SHOWN: usize = 0x154;
/// The entries taken out (data ids), with names for the log.
const DROP: [(u64, &str); 4] = [
    (0x2455_b2a6_770f_1a11, "game"),
    (0x5575_29ee_770f_1a11, "store"),
    (0x8f20_3e8d_770f_1a11, "help"),
    (0xd59d_f070_770f_1a11, "photo_studio"),
];

/// Slots of the input prompt class's vtable (the next class's vtable follows it directly).
const PROMPT_VT_SLOTS: usize = 28;
/// An input prompt's action, label, "has a label" and input (u32 each).
const PROMPT_ACTION: usize = 0x78;
const PROMPT_LABEL: usize = 0x88;
const PROMPT_LABELLED: usize = 0x8c;
const PROMPT_INPUT: usize = 0x98;
/// The Photo Studio prompt's action and label.
const PHOTO_STUDIO: (u32, u32) = (0x7b52_6a93, 0x343a_a933);

static INSTALLED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static REPORT: Mutex<Report> = Mutex::new(Report::new());

/// The menu is trimmed (installed and on).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// The name of a pause menu entry that is taken out, by its data id.
pub fn dropped(id: u64) -> Option<&'static str> {
    DROP.iter().find(|d| d.0 == id).map(|d| d.1)
}

/// Whether an input prompt (action, label) is the Photo Studio's.
pub fn is_photo_studio_prompt(action: u32, label: u32) -> bool {
    (action, label) == PHOTO_STUDIO
}

/// Takes the Photo Studio prompt out of the menu and has the pause menu's entries looked at (see
/// [`panel_called`]). Returns the vtable slots watched. Called once the title is attached, before
/// the pause menu is first built.
///
/// # Safety
/// `image` must be the running title the addresses were resolved from.
pub unsafe fn install(image: usize, r: &ResolvedPauseTrim) -> Result<usize, String> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return Err("already installed".into());
    }
    // SAFETY: the caller's promise; the vtables were resolved from the running title.
    let n = unsafe {
        crate::ui_panels::hook_panels(image, image + r.vtable_panel, image + r.vtable_holder_part)?
            + crate::ui_panels::hook_vtable(
                image,
                image + r.vtable_input_prompt,
                PROMPT_VT_SLOTS,
                on_prompt_call,
            )?
    };
    ACTIVE.store(true, Ordering::Relaxed);
    Ok(n)
}

/// A UI panel the game is calling, from [`crate::ui_panels`], with its data id: an entry taken
/// out is left out of the list.
pub(crate) fn panel_called(id: u64, this: usize) {
    if !active() {
        return;
    }
    let Some(name) = dropped(id) else {
        return;
    };
    americasm_hook::ffi_guard("pause_trim_panel", (), || {
        // SAFETY: a live panel the game is calling; all are 0x1c8 bytes or more.
        unsafe { ((this + PANEL_SHOWN) as *mut u16).write(0) };
        REPORT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .hidden(this, name);
    });
}

/// Before each call on an input prompt: the Photo Studio's is emptied.
extern "system" fn on_prompt_call(slot: u32, this: usize) {
    if slot == 0 || !heap(this) || !active() {
        return;
    }
    // SAFETY: a live prompt the game is calling; all are 0xa0 bytes or more.
    unsafe {
        let at = |o: usize| (this + o) as *mut u32;
        if !is_photo_studio_prompt(at(PROMPT_ACTION).read(), at(PROMPT_LABEL).read()) {
            return;
        }
        for o in [PROMPT_ACTION, PROMPT_LABEL, PROMPT_LABELLED, PROMPT_INPUT] {
            at(o).write(0);
        }
    }
    REPORT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .hidden(this, "photo_studio_prompt");
}

/// Runtime tick: `menu_up` whether some pause screen is up. Logs what a menu build hid, once
/// the build is over.
pub fn tick(menu_up: bool) {
    if !active() {
        return;
    }
    let line = REPORT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tick(menu_up);
    if let Some(line) = line {
        crate::diag_log::log("pause_trim", &format!("menu built: hidden {line}"));
    }
}

/// What the menu builds hid, for one log line per build: the objects already counted (until the
/// menu closes), and the names not logged yet.
#[derive(Debug)]
struct Report {
    known: Vec<usize>,
    pending: Vec<&'static str>,
    /// Something was hidden since the last tick (the build is still going on).
    fresh: bool,
    was_up: bool,
}

impl Report {
    const fn new() -> Self {
        Self {
            known: Vec::new(),
            pending: Vec::new(),
            fresh: false,
            was_up: false,
        }
    }

    /// The object at `at` (`what`) was hidden; counted once.
    fn hidden(&mut self, at: usize, what: &'static str) {
        if self.known.contains(&at) {
            return;
        }
        if self.known.len() >= 64 {
            self.known.clear();
        }
        self.known.push(at);
        self.pending.push(what);
        self.fresh = true;
    }

    /// A tick: the names hidden, once nothing more was hidden for a whole tick. The menu closing
    /// forgets the objects counted (the next build makes new ones, maybe at the same places).
    fn tick(&mut self, menu_up: bool) -> Option<String> {
        if self.was_up && !menu_up {
            self.known.clear();
        }
        self.was_up = menu_up;
        if std::mem::take(&mut self.fresh) || self.pending.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.pending).join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_singleplayer_entries_are_dropped() {
        assert_eq!(dropped(0x2455_b2a6_770f_1a11), Some("game"));
        assert_eq!(dropped(0x5575_29ee_770f_1a11), Some("store"));
        assert_eq!(dropped(0x8f20_3e8d_770f_1a11), Some("help"));
        assert_eq!(dropped(0xd59d_f070_770f_1a11), Some("photo_studio"));
        // Map and Settings (their selected icons' ids, and another entry of the menu) stay.
        assert_eq!(dropped(0xe60b_1b93_770f_1a11), None);
        assert_eq!(dropped(0xc9f2_196a_770f_1a11), None);
        assert_eq!(dropped(0x7ea7_5d29_770f_1a11), None);
        // The same hash in another screen is another panel.
        assert_eq!(dropped(0x2455_b2a6_0000_0000), None);
    }

    #[test]
    fn only_the_photo_studio_prompt_matches() {
        assert!(is_photo_studio_prompt(0x7b52_6a93, 0x343a_a933));
        assert!(!is_photo_studio_prompt(0x7b52_6a93, 0xd7ed_7f0c));
        assert!(!is_photo_studio_prompt(0, 0x343a_a933));
        assert!(!is_photo_studio_prompt(0, 0));
    }

    #[test]
    fn a_panel_is_left_out_through_its_shown_bytes() {
        ACTIVE.store(true, Ordering::Relaxed);
        let mut panel = vec![0u64; 0x1d0 / 8];
        let at = panel.as_mut_ptr() as usize;
        let shown = |p: &[u64]| (p[PANEL_SHOWN / 8] >> 32) & 0xffff_ffff;
        for (id, want) in [
            (DROP[1].0, 0x6400_0000),
            (0x7ea7_5d29_770f_1a11, 0x6400_0101),
        ] {
            panel[0x80 / 8] = id;
            panel[PANEL_SHOWN / 8] = 0x6400_0101_0100_0000;
            panel_called(id, at);
            assert_eq!(shown(&panel), want);
        }
    }

    #[test]
    fn every_pattern_is_in_the_signatures_file() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../americasm-signatures.toml");
        let toml = std::fs::read_to_string(path).expect("americasm-signatures.toml");
        let mut map = std::collections::HashMap::new();
        for (i, name) in ResolvedPauseTrim::NAMES.iter().enumerate() {
            assert!(
                toml.contains(&format!("name = \"{name}\"")),
                "{name} missing"
            );
            map.insert((*name).to_owned(), 0x1000 * (i + 1));
        }
        let r = ResolvedPauseTrim::from_symbol_map(&map).unwrap();
        assert_eq!(
            (r.vtable_panel, r.vtable_holder_part, r.vtable_input_prompt),
            (0x1000, 0x2000, 0x3000)
        );
        map.remove("vtable_ui_input_prompt");
        assert_eq!(ResolvedPauseTrim::from_symbol_map(&map), None);
    }

    #[test]
    fn one_line_per_menu_build() {
        let mut r = Report::new();
        assert_eq!(r.tick(true), None);
        r.hidden(0x100, "game");
        r.hidden(0x200, "store");
        // Still building.
        assert_eq!(r.tick(true), None);
        r.hidden(0x100, "game");
        r.hidden(0x300, "help");
        assert_eq!(r.tick(true), None);
        assert_eq!(r.tick(true), Some("game,store,help".to_owned()));
        // The same panels called again: nothing new.
        r.hidden(0x100, "game");
        assert_eq!(r.tick(true), None);
        assert_eq!(r.tick(true), None);
        // Closed and opened again: a new build, maybe at the same places.
        assert_eq!(r.tick(false), None);
        r.hidden(0x100, "game");
        assert_eq!(r.tick(true), None);
        assert_eq!(r.tick(true), Some("game".to_owned()));
    }
}

//! Verified R20 Pause Menu SP-tab & left Map Filter/Legend rail hiding for `americasm.asi`.
//!
//! Uses ONLY dynamically AOB-resolved RVAs from [`crate::discovery::ResolvedPauseUi`] and
//! self-contained [`americasm_hook`] detours/call-site hooks. Never touches `MapInputHandler::Update`
//! (`0x0232_2ea0`) so host emulator mouse hooks remain 100% conflict-free.
//!
//! Strictly opt-in via [`americasm_proto::SpDisableSwitches`] and 100% dormant in singleplayer.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use americasm_hook::{CallSiteHook, EntryDetour, HookCriticality, HookRegs};
use americasm_proto::SpDisableSwitches;

use crate::discovery::{ResolvedPauseUi, is_readable_range, is_writable_range};

/// Minimum valid user-space pointer guard.
const MIN_USER_ADDR: usize = 0x1_0000;

/// Maximum `fwuiObject` nodes / depth visited per scene during a Pause UI sweep.
const MAX_FWUI_NODES: usize = 2048;
const MAX_FWUI_DEPTH: usize = 24;

/// Throttle interval between live UI-thread `fwuiScene` sweeps.
const PAUSE_UI_SWEEP_INTERVAL: Duration = Duration::from_millis(100);

/// Verified Pause Map top-bar bumper glyph node `m_NameHash`es (`LB` / `RB`).
pub const TOP_BAR_LB_HASH: u32 = 0xeac1_116f;
pub const TOP_BAR_RB_HASH: u32 = 0x5cec_01fd;
/// The story tab buttons in the pause map's top bar, by node name hash: JASON & LUCIA, BRIEF and
/// PROGRESS (MAP, `0xd156_a1b4`, stays). Read from the live map scene; their labels sit in a text
/// class the text matcher does not read.
pub const SP_TOP_BAR_TAB_HASHES: [u32; 3] = [0xd2a7_c3ca, 0xa31a_ca91, 0xe3d2_ac98];
/// The key hints next to the LB / RB glyphs (Tab / Q on a keyboard).
pub const TOP_BAR_HINT_HASHES: [u32; 2] = [0xa5ba_02cd, 0x1897_91ba];

/// Core Pause Menu / Map / Settings `fwuiApp` hashes.
pub const UI_APP_PAUSE_MENU: u32 = 0x01c4_6ad2;
pub const UI_APP_MAP: u32 = 0x8646_b488;
pub const UI_APP_SETTINGS_MENU: u32 = 0x7241_7e17;

/// Low 32 bits of the 64-bit panel data id (`obj + 0x80`) shared by every UI panel belonging to
/// the Pause Menu first screen (matches `pause_trim.rs`).
pub const PAUSE_FIRST_SCREEN_HASH: u32 = 0x770f_1a11;

/// Verified RAGE9 `fwuiObject` / UI part layout & embedded drawn-node offsets (matching
/// `settings_mouse.rs` and `settings_tabs/native.rs`).
const PART_DATA_ID_OFF: usize = 0x80;
const PART_W_OFF: usize = 0x118;
const PART_H_OFF: usize = 0x11c;
const PART_X_OFF: usize = 0x120;
const PART_Y_OFF: usize = 0x124;
const PART_NODE_OFF: usize = 0xc8;
const PART_NODE_OPACITY_OFF: usize = PART_NODE_OFF + 0x8f;
const PART_NODE_CHILD_COUNT_OFF: usize = PART_NODE_OFF + 0xa0;
const PART_NODE_CHILDREN_OFF: usize = PART_NODE_OFF + 0xa8;
const MAX_PART_NODE_CHILDREN: usize = 96;

/// Y boundary (in 3840×2160 virtual layout pixels) separating the top-left Pause Menu header logo
/// area from the first menu entry row (`Map` starts at `ROW_Y = 448.0`).
const PAUSE_HEADER_BOTTOM_MAX_Y: f32 = 420.0;
/// Right edge boundary (in 3840×2160 virtual layout pixels) for the left sidebar header logo slot
/// (menu rows span `64.0..1024.0`, full sidebar width is ~`1088.0`).
const PAUSE_HEADER_RIGHT_MAX_X: f32 = 1040.0;

/// Returns `true` when `rect = [x, y, w, h]` (in 3840×2160 virtual layout pixels) lies strictly
/// inside the Pause Menu top-left header logo area above `Map` (`ROW_Y = 448.0`), strictly
/// excluding the full-height sidebar backdrop (`h ≈ 2160`), full-screen blur, menu entries
/// (`y >= 448`), bottom-right prompts, and unlaid-out zero-sized nodes.
pub fn is_pause_header_logo_rect(rect: [f32; 4]) -> bool {
    let [x, y, w, h] = rect;
    x.is_finite()
        && y.is_finite()
        && w.is_finite()
        && h.is_finite()
        && x >= 0.0
        && y >= 0.0
        && (24.0..=1024.0).contains(&w)
        && (24.0..=400.0).contains(&h)
        && (x + w) <= PAUSE_HEADER_RIGHT_MAX_X
        && (y + h) <= PAUSE_HEADER_BOTTOM_MAX_Y
}

/// Computes RAGE's lowercase ASCII Jenkins One-At-A-Time (`joaat-32`) hash used by `fwuiObject::m_NameHash`.
pub const fn rage_joaat(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut hash: u32 = 0;
    let mut i = 0usize;
    while i < bytes.len() {
        let mut b = bytes[i];
        if b >= b'A' && b <= b'Z' {
            b += 32;
        }
        hash = hash.wrapping_add(b as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
}

/// Verified & canonical RAGE Pause Menu header logo & emblem `fwuiObject::m_NameHash` candidates.
/// Matched strictly inside `UI_APP_PAUSE_MENU` first screen on non-interactive, non-protected nodes.
/// Host-specific title/emblem identifiers are stored strictly as precomputed `u32` JOAAT hashes.
pub const PAUSE_LOGO_NODE_HASHES: &[u32] = &[
    rage_joaat("logo"),
    rage_joaat("game_logo"),
    rage_joaat("title_logo"),
    rage_joaat("pause_logo"),
    rage_joaat("pause_menu_logo"),
    rage_joaat("header_logo"),
    rage_joaat("brand_logo"),
    rage_joaat("pm_logo"),
    // Expanded emblem / outline / container hashes (prevents stock outline bleed behind brand mark).
    rage_joaat("emblem"),
    rage_joaat("logo_emblem"),
    rage_joaat("title_emblem"),
    rage_joaat("header_emblem"),
    rage_joaat("bg_logo"),
    rage_joaat("logo_bg"),
    rage_joaat("main_logo"),
    rage_joaat("brand_mark"),
    rage_joaat("logo_container"),
    rage_joaat("logo_outline"),
    // Precomputed host-game logo/emblem node name hashes.
    0x66A7_18FD,
    0x00D6_1365,
    0x84FC_ED96,
    0x48E3_F311,
    0x9BEF_6F25,
];

/// Precomputed `u32` JOAAT hashes of stock Pause Menu title/logo text labels.
const PAUSE_LOGO_LABEL_HASHES: &[u32] = &[
    0x06D3_D310,
    0x4CEC_4E7F,
    0xF067_3AE2,
    0xA94B_5764,
    0x6E14_C4C9, // GAME_LOGO
    0xE465_C63E, // PAUSE_LOGO
    0x49B5_4177, // TITLE_LOGO
];

/// Precomputed 3-word stock title prefix JOAAT hash for multi-word header subtitle detection.
const PAUSE_LOGO_TITLE_PREFIX_HASH: u32 = 0x06D3_D310;

/// RAGE9 Pause Menu virtual layout dimensions (3840×2160 letter-boxed 16:9, matching `pause_mouse.rs`).
const PAUSE_LAYOUT_W: f32 = 3840.0;
const PAUSE_LAYOUT_H: f32 = 2160.0;
/// Left-column Pause Menu header logo slot in 3840×2160 layout coordinates (sits cleanly above
/// the first menu entry row at `ROW_Y = 448.0`, aligned with `ROW_X = 64.0`, `ROW_W = 960.0`).
// Exact stock `VI` emblem header geometry (`0x08b14bfb770f1a11`: `[64, 58, 256, 252]`) in
// RAGE9's 3840×2160 virtual layout (`w = 270` matches the folded-ribbon `A`'s 180:168 aspect
// ratio at `h = 252`), keeping the AmericasM mark identically sized and aligned above `ROW_Y = 448`.
const PAUSE_LOGO_SLOT_X: f32 = 64.0;
const PAUSE_LOGO_SLOT_Y: f32 = 58.0;
const PAUSE_LOGO_SLOT_W: f32 = 270.0;
const PAUSE_LOGO_SLOT_H: f32 = 252.0;

/// Logical canvas rectangle where the AmericasM Pause Menu brand mark is rendered.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PauseLogoSlotRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Uniform scale relative to a 1920×1080 logical canvas (`1.0` at 1080p 16:9).
    pub scale: f32,
}

/// Computes the exact Pause Menu header logo slot rectangle for a canvas of `canvas_w × canvas_h`,
/// matching RAGE9's 16:9 letter-boxed 3840×2160 layout across 1080p/1440p/4K and 16:9/21:9 displays.
///
/// Returns `None` for degenerate canvases smaller than `320 × 240`.
pub fn compute_pause_logo_slot_rect(canvas_w: u32, canvas_h: u32) -> Option<PauseLogoSlotRect> {
    if canvas_w < 320 || canvas_h < 240 {
        return None;
    }
    let w = canvas_w as f32;
    let h = canvas_h as f32;
    let layout_scale = (w / PAUSE_LAYOUT_W).min(h / PAUSE_LAYOUT_H);
    let ox = (w - PAUSE_LAYOUT_W * layout_scale) * 0.5;
    let oy = (h - PAUSE_LAYOUT_H * layout_scale) * 0.5;
    Some(PauseLogoSlotRect {
        x: ox + PAUSE_LOGO_SLOT_X * layout_scale,
        y: oy + PAUSE_LOGO_SLOT_Y * layout_scale,
        width: PAUSE_LOGO_SLOT_W * layout_scale,
        height: PAUSE_LOGO_SLOT_H * layout_scale,
        scale: layout_scale * 2.0,
    })
}

/// Returns `true` if `raw` is a stock game title/logo text node eligible for Pause Menu header
/// replacement. Strictly excludes all protected Map/Settings/Exit/Resume/Online labels.
pub fn is_pause_logo_node_label(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let up = trimmed.to_ascii_uppercase();
    if is_protected_map_or_header_label(&up) {
        return false;
    }
    if PAUSE_LOGO_LABEL_HASHES.contains(&rage_joaat(trimmed)) {
        return true;
    }
    // Check any 3-word sliding window against the precomputed stock title prefix hash.
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.len() >= 3 {
        let mut buf = String::with_capacity(32);
        for win in words.windows(3) {
            buf.clear();
            buf.push_str(win[0]);
            buf.push(' ');
            buf.push_str(win[1]);
            buf.push(' ');
            buf.push_str(win[2]);
            if rage_joaat(&buf) == PAUSE_LOGO_TITLE_PREFIX_HASH {
                return true;
            }
        }
    }
    false
}

/// Returns `true` if `name_hash` matches one of [`PAUSE_LOGO_NODE_HASHES`].
#[inline]
pub fn is_pause_logo_node_hash(name_hash: u32) -> bool {
    name_hash != 0 && PAUSE_LOGO_NODE_HASHES.contains(&name_hash)
}

/// `fwuiApp::IsActive` state offset (`*(u8*)(app + 0x3a) == 2`).
const UI_APP_STATE_OFF: usize = 0x3a;
const UI_APP_STATE_ACTIVE: u8 = 2;

/// SP-only Pause Menu / frontend apps blocked in multiplayer mode (`DispatchAppTransition`).
/// How many blocked app requests are logged (to see which app a key asks for).
const BLOCKED_APPS_LOG_MAX: u64 = 40;

pub const BLOCKED_PAUSE_APPS: &[u32] = &[
    0xb417_57a6, // brief
    0x40f5_7733, // progress
    0x0017_1652, // video_editor
    0x4400_59d3, // photo_mode
    0x8d41_e8ea, // home_menu
    0x9690_7bfc, // social_menu
    0x4ce0_2008, // shop_menu
];

/// Returns `true` when SP Pause Menu tab hiding / transition blocking is opted in.
#[inline]
pub const fn pause_sp_tabs_enabled(switches: &SpDisableSwitches) -> bool {
    switches.disable_story_missions || switches.disable_character_switch
}

/// Returns `true` when left-hand Map Filter/Legend rail hiding is opted in.
#[inline]
pub const fn map_filter_rail_enabled(switches: &SpDisableSwitches) -> bool {
    switches.disable_mission_markers_blips || switches.disable_story_missions
}

/// Returns `true` when SP Criminal Profile / Honor popup suppression is opted in.
#[inline]
pub const fn criminal_profile_purge_enabled(switches: &SpDisableSwitches) -> bool {
    switches.disable_sp_criminal_profile
}

/// Returns `true` when SP Story HUD suppression (help toasts, protagonist portrait/wheel,
/// dual SP wallets, SP phone/cutscenes) is opted in.
#[inline]
pub const fn story_hud_purge_enabled(switches: &SpDisableSwitches) -> bool {
    switches.disable_sp_story_hud
}

/// Returns `true` if ANY R20 Pause Menu / Map Filter hook should be installed.
#[inline]
pub const fn pause_ui_hooks_enabled(switches: &SpDisableSwitches) -> bool {
    pause_sp_tabs_enabled(switches) || map_filter_rail_enabled(switches)
}

/// Returns `true` if `app_hash` is an SP-only Pause Menu app blocked in MP mode.
#[inline]
pub fn is_blocked_pause_app(app_hash: u32) -> bool {
    BLOCKED_PAUSE_APPS.contains(&app_hash)
}

/// Returns `true` if `raw` is a protected Map / Settings / Header label that must never be hidden.
pub fn is_protected_map_or_header_label(raw: &str) -> bool {
    let up = raw.trim().to_ascii_uppercase();
    if up.is_empty() {
        return false;
    }
    matches!(
        up.as_str(),
        "MAP" | "SETTINGS" | "EXIT" | "BACK" | "RESUME" | "QUIT" | "ONLINE" | "MULTIPLAYER"
    ) || up.contains("SETT")
        || up.contains("RECENTER")
        || up.contains("2D VIEW")
        || up.contains("3D VIEW")
        || up.contains("ADD MARKER")
        || up.contains("SET DESTINATION")
        || up.contains("WAYPOINT")
        || up.contains("PM_PANE_MAP")
        || up.contains("PM_PANE_SET")
}

/// Returns `true` if `raw` matches an SP-only Pause Menu tab label (`STORY`, `BRIEF`, `PROGRESS`, etc.).
pub fn is_sp_pause_tab_label(raw: &str) -> bool {
    let up = raw.trim().to_ascii_uppercase();
    if up.is_empty() || is_protected_map_or_header_label(&up) {
        return false;
    }
    up.contains("STORY")
        || up.contains("BRIEF")
        || up.contains("PROGRESS")
        || up.contains("PM_PANE_BRI")
        || up.contains("PM_PANE_PRO")
        || up.contains("PM_PANE_STA")
        || up.contains("PM_PANE_CHA")
        || up.contains("VIDEO EDITOR")
        || up.contains("PHOTO MODE")
        || up.contains("PHOTO STUDIO")
}

/// Vtable RVA set needed by [`plan_pause_scene_hides`] to classify `fwuiObject` nodes & behaviors.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PauseUiVtables {
    pub fwui_text: u64,
    pub map_ui_obj: u64,
    pub pause_map_ui_obj: u64,
    pub current_tab: u64,
    pub filter_focus: u64,
    pub fwui_list: u64,
}

impl PauseUiVtables {
    pub const fn from_resolved(r: &ResolvedPauseUi) -> Self {
        Self {
            fwui_text: r.vtable_fwui_text as u64,
            map_ui_obj: r.vtable_map_ui_obj as u64,
            pause_map_ui_obj: r.vtable_pause_map_ui_obj as u64,
            current_tab: r.vtable_current_tab as u64,
            filter_focus: r.vtable_filter_focus as u64,
            fwui_list: r.vtable_fwui_list as u64,
        }
    }
}

/// Flattened snapshot of a single `fwuiObject` node inside an `fwuiScene`, decoupled from raw
/// memory reads so the `TOP_BAR_LCA` + rail-hiding planner is 100% unit-testable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FwuiNodeSnapshot {
    pub ptr: u64,
    pub parent: u64,
    pub vt_rva: u64,
    pub name_hash: u32,
    pub text: Option<String>,
    /// `(behavior_vtable_rva, orientation_byte_if_current_tab)`.
    pub behaviors: Vec<(u64, Option<u8>)>,
    /// Direct tab-button pointers discovered via `CurrentTab::GetTabButtonAt` for horizontal tabs.
    pub horiz_tab_buttons: Vec<u64>,
}

/// Layout & screen-identity metadata for a single `fwuiObject` node, used by
/// [`plan_pause_scene_hides_with_logo_meta`] to locate and hide the stock Pause Menu header
/// emblem strictly inside the Pause Menu first screen without touching the sidebar backdrop,
/// `Map`, or `Settings`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct FwuiNodeMeta {
    pub ptr: u64,
    pub data_id: u64,
    /// Virtual 3840×2160 layout rectangle `[x, y, w, h]` read from `PART_X/Y/W/H`, if valid.
    pub layout_rect: Option<[f32; 4]>,
    /// `true` when `obj + 0xC8` carries the verified `vtable_ui_part_node` (so opacity-only hide
    /// preserves layout height and prevents `Map`/`Settings` from shifting upward).
    pub has_part_node: bool,
}

/// Pure output of [`plan_pause_scene_hides`]: exact `fwuiObject` pointers to hide/disable.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PauseSceneHidePlan {
    pub tab_targets: Vec<u64>,
    pub rail_targets: Vec<u64>,
    /// Stock game logo `fwuiObject` nodes in the Pause Menu header to hide so the AmericasM brand
    /// mark renders cleanly in their slot (opacity-only when a `PART_NODE` is present, otherwise
    /// visibility-only; never touches Map/Settings nodes or the sidebar backdrop).
    pub logo_targets: Vec<u64>,
}

/// Pure R20 Pause Menu / Map scene planner implementing:
/// - **Target A1 (`TOP_BAR_LCA`):** locates `LB` (`0xeac1_116f`) & `RB` (`0x5cec_01fd`)
///   Lowest Common Ancestor, hides bumper branches, finds the horizontal tab strip under LCA,
///   preserves the `MAP` tab subtree, and hides all SP sibling tabs.
/// - **Target A2:** text-label fallback hiding any remaining SP tab labels.
/// - **Target B:** hides & disables left-hand Map Filter/Legend rail roots (`FilterFocus`,
///   vertical `CurrentTab`, or `fwuiList` in map scenes) without touching protected ancestors.
pub fn plan_pause_scene_hides(
    root_obj: u64,
    nodes: &[FwuiNodeSnapshot],
    vt: PauseUiVtables,
    hide_tabs: bool,
    hide_rails: bool,
) -> PauseSceneHidePlan {
    plan_pause_scene_hides_with_logo(root_obj, nodes, vt, hide_tabs, hide_rails, false)
}

/// Full Pause Menu scene planner extending [`plan_pause_scene_hides`] with **Target C**
/// (`hide_logo`): hides non-interactive, non-protected stock game logo `fwuiObject` nodes in the
/// Pause Menu header while strictly protecting `root_obj`, Map, Settings, and all interactive
/// list/tab/focus subtrees.
pub fn plan_pause_scene_hides_with_logo(
    root_obj: u64,
    nodes: &[FwuiNodeSnapshot],
    vt: PauseUiVtables,
    hide_tabs: bool,
    hide_rails: bool,
    hide_logo: bool,
) -> PauseSceneHidePlan {
    plan_pause_scene_hides_with_logo_meta(
        root_obj,
        nodes,
        &[],
        vt,
        hide_tabs,
        hide_rails,
        hide_logo,
    )
}

/// Full Pause Menu scene planner extending [`plan_pause_scene_hides_with_logo`] with per-node
/// layout & screen-identity metadata (`meta`) so stock Pause Menu header emblem nodes inside the
/// `0x770f_1a11` Pause Menu first screen are hidden reliably even when their `m_NameHash` is
/// unnamed or hashed differently from guessed names.
pub fn plan_pause_scene_hides_with_logo_meta(
    root_obj: u64,
    nodes: &[FwuiNodeSnapshot],
    meta: &[FwuiNodeMeta],
    vt: PauseUiVtables,
    hide_tabs: bool,
    hide_rails: bool,
    hide_logo: bool,
) -> PauseSceneHidePlan {
    let mut plan = PauseSceneHidePlan::default();
    if nodes.is_empty() || (!hide_tabs && !hide_rails && !hide_logo) {
        return plan;
    }

    // The map's top bar: hide the story tabs by their fixed name hashes, and the tab-switch
    // glyphs and hints with them, since only MAP is left. Nothing else in that scene changes.
    if hide_tabs
        && nodes
            .iter()
            .any(|n| SP_TOP_BAR_TAB_HASHES.contains(&n.name_hash))
    {
        plan.tab_targets = nodes
            .iter()
            .filter(|n| {
                SP_TOP_BAR_TAB_HASHES.contains(&n.name_hash)
                    || TOP_BAR_HINT_HASHES.contains(&n.name_hash)
                    || n.name_hash == TOP_BAR_LB_HASH
                    || n.name_hash == TOP_BAR_RB_HASH
            })
            .map(|n| n.ptr)
            .collect();
        return plan;
    }

    let parent_map: HashMap<u64, u64> = nodes.iter().map(|n| (n.ptr, n.parent)).collect();
    let mark_ancestors = |start: u64, set: &mut HashSet<u64>| {
        let mut cur = start;
        for _ in 0..=MAX_FWUI_DEPTH {
            if cur == 0 || !set.insert(cur) {
                break;
            }
            cur = parent_map.get(&cur).copied().unwrap_or(0);
        }
    };

    let mut protected: HashSet<u64> = HashSet::new();
    protected.insert(root_obj);
    let mut has_map_obj = false;
    let mut horiz_tab_containers: HashSet<u64> = HashSet::new();
    let mut horiz_tab_buttons: HashSet<u64> = HashSet::new();

    for n in nodes {
        if n.vt_rva == vt.map_ui_obj || n.vt_rva == vt.pause_map_ui_obj {
            has_map_obj = true;
            mark_ancestors(n.ptr, &mut protected);
        }
        if let Some(ref txt) = n.text
            && is_protected_map_or_header_label(txt)
        {
            mark_ancestors(n.ptr, &mut protected);
        }
        if n.behaviors
            .iter()
            .any(|&(bvt, orient)| bvt == vt.current_tab && orient == Some(0))
        {
            horiz_tab_containers.insert(n.ptr);
            mark_ancestors(n.ptr, &mut protected);
            for &btn in &n.horiz_tab_buttons {
                horiz_tab_buttons.insert(btn);
            }
        }
    }

    let mut children_map: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut info_map: HashMap<u64, &FwuiNodeSnapshot> = HashMap::with_capacity(nodes.len());
    for n in nodes {
        info_map.insert(n.ptr, n);
        if n.parent != 0 {
            children_map.entry(n.parent).or_default().push(n.ptr);
        }
    }

    let mut tab_set: HashSet<u64> = HashSet::new();

    // Target A1: Structural Pause Menu top-bar hiding via `LB` & `RB` Lowest Common Ancestor.
    let lb_node = nodes
        .iter()
        .find(|n| {
            n.name_hash == TOP_BAR_LB_HASH
                || n.text
                    .as_deref()
                    .is_some_and(|t| t.contains("INPUT_FRONTEND_LB"))
        })
        .map(|n| n.ptr);
    let rb_node = nodes
        .iter()
        .find(|n| {
            n.name_hash == TOP_BAR_RB_HASH
                || n.text
                    .as_deref()
                    .is_some_and(|t| t.contains("INPUT_FRONTEND_RB"))
        })
        .map(|n| n.ptr);

    if let (Some(lb), Some(rb)) = (lb_node, rb_node) {
        let mut lb_chain: Vec<u64> = Vec::new();
        let mut cur = lb;
        for _ in 0..=MAX_FWUI_DEPTH {
            if cur == 0 || lb_chain.contains(&cur) {
                break;
            }
            lb_chain.push(cur);
            cur = parent_map.get(&cur).copied().unwrap_or(0);
        }

        let mut rb_chain: Vec<u64> = Vec::new();
        let mut lca: u64 = 0;
        cur = rb;
        for _ in 0..=MAX_FWUI_DEPTH {
            if cur == 0 || rb_chain.contains(&cur) {
                break;
            }
            if lb_chain.contains(&cur) {
                lca = cur;
                break;
            }
            rb_chain.push(cur);
            cur = parent_map.get(&cur).copied().unwrap_or(0);
        }

        if lca != 0 {
            let lb_branch = lb_chain
                .iter()
                .position(|&p| p == lca)
                .and_then(|pos| pos.checked_sub(1))
                .map(|idx| lb_chain[idx]);
            let rb_branch = rb_chain.last().copied();

            // Protect `lca` itself and its ancestors so Target B cannot wipe the top header.
            mark_ancestors(lca, &mut protected);

            if hide_tabs {
                for branch in [lb_branch, rb_branch].into_iter().flatten() {
                    if !protected.contains(&branch) && tab_set.insert(branch) {
                        plan.tab_targets.push(branch);
                    }
                }
            }

            // Locate the horizontal tab strip under `lca` (excluding LB/RB branches).
            let mut strip_container: Option<u64> = None;
            let mut best_score = 0u32;
            let mut q: VecDeque<(u64, usize)> = VecDeque::new();
            let mut seen_s: HashSet<u64> = HashSet::new();
            if let Some(lca_kids) = children_map.get(&lca) {
                for &k in lca_kids {
                    if Some(k) == lb_branch || Some(k) == rb_branch || protected.contains(&k) {
                        continue;
                    }
                    if seen_s.insert(k) {
                        q.push_back((k, 1));
                    }
                }
            }
            while let Some((p, d)) = q.pop_front() {
                if d > 5 {
                    continue;
                }
                if let Some(kids) = children_map.get(&p) {
                    let unprotected_kids = kids.iter().filter(|k| !protected.contains(k)).count();
                    let has_tab_beh = info_map.get(&p).is_some_and(|ni| {
                        ni.behaviors
                            .iter()
                            .any(|&(bvt, _)| bvt == vt.current_tab || bvt == vt.fwui_list)
                    });
                    let score = if unprotected_kids == 4 && has_tab_beh {
                        40
                    } else if unprotected_kids == 4 {
                        30
                    } else if (2..=6).contains(&unprotected_kids) && has_tab_beh {
                        20
                    } else {
                        0
                    };
                    if score > best_score {
                        best_score = score;
                        strip_container = Some(p);
                    }
                    for &k in kids {
                        if !protected.contains(&k) && seen_s.insert(k) {
                            q.push_back((k, d + 1));
                        }
                    }
                }
            }

            if let Some(strip) = strip_container
                && let Some(strip_kids) = children_map.get(&strip)
                && strip_kids.len() >= 2
            {
                let subtree_matches_map = |root: u64| -> bool {
                    let mut sq = VecDeque::new();
                    let mut sv = HashSet::new();
                    sq.push_back((root, 0usize));
                    sv.insert(root);
                    while let Some((np, nd)) = sq.pop_front() {
                        if nd > 4 {
                            continue;
                        }
                        if let Some(ni) = info_map.get(&np)
                            && (ni.name_hash == UI_APP_MAP
                                || ni.text.as_deref().is_some_and(|t| {
                                    let u = t.trim().to_ascii_uppercase();
                                    u == "MAP" || u.contains("PM_PANE_MAP")
                                }))
                        {
                            return true;
                        }
                        if let Some(ck) = children_map.get(&np) {
                            for &c in ck {
                                if sv.insert(c) {
                                    sq.push_back((c, nd + 1));
                                }
                            }
                        }
                    }
                    false
                };

                let keep_idx = strip_kids
                    .iter()
                    .position(|&k| subtree_matches_map(k))
                    .unwrap_or(if strip_kids.len() == 4 { 1 } else { 0 });

                // Protect strip container + kept `MAP` tab subtree from Target B!
                mark_ancestors(strip, &mut protected);
                if let Some(&map_tab) = strip_kids.get(keep_idx) {
                    let mut pq = VecDeque::new();
                    pq.push_back(map_tab);
                    while let Some(np) = pq.pop_front() {
                        if protected.insert(np)
                            && let Some(ck) = children_map.get(&np)
                        {
                            for &c in ck {
                                pq.push_back(c);
                            }
                        }
                    }
                }

                if hide_tabs {
                    for (idx, &tab_obj) in strip_kids.iter().enumerate() {
                        if idx != keep_idx
                            && !protected.contains(&tab_obj)
                            && tab_set.insert(tab_obj)
                        {
                            plan.tab_targets.push(tab_obj);
                        }
                    }
                }
            }
        }
    }

    // Target A2: Text-label fallback for any remaining SP tab labels.
    if hide_tabs {
        for n in nodes {
            if let Some(ref txt) = n.text
                && is_sp_pause_tab_label(txt)
            {
                let mut target = n.ptr;
                for _ in 0..MAX_FWUI_DEPTH {
                    if horiz_tab_buttons.contains(&target) {
                        break;
                    }
                    let p = parent_map.get(&target).copied().unwrap_or(0);
                    if p == 0 || protected.contains(&p) || horiz_tab_containers.contains(&p) {
                        break;
                    }
                    target = p;
                }
                if !protected.contains(&target) && tab_set.insert(target) {
                    plan.tab_targets.push(target);
                }
            }
        }
    }

    // Target B: Hide & disable left-hand Map Filter/Legend rail roots.
    if hide_rails {
        let mut rail_set: HashSet<u64> = HashSet::new();
        for n in nodes {
            let is_rail_member = n.behaviors.iter().any(|&(bvt, orient)| {
                bvt == vt.filter_focus
                    || (has_map_obj
                        && ((bvt == vt.current_tab && orient == Some(1)) || bvt == vt.fwui_list))
            });
            if !is_rail_member || protected.contains(&n.ptr) {
                continue;
            }
            let mut cur = n.ptr;
            for _ in 0..MAX_FWUI_DEPTH {
                let p = parent_map.get(&cur).copied().unwrap_or(0);
                if p == 0 || protected.contains(&p) {
                    break;
                }
                cur = p;
            }
            if !protected.contains(&cur) && rail_set.insert(cur) {
                plan.rail_targets.push(cur);
            }
        }
    }

    // Target C: Hide stock game logo `fwuiObject` nodes in the Pause Menu header (never touching
    // `root_obj`, Map/Settings/Resume/Exit labels, the full-height sidebar backdrop, or any
    // interactive list/tab/filter/entry node or ancestor!).
    if hide_logo {
        let meta_map: HashMap<u64, &FwuiNodeMeta> = meta.iter().map(|m| (m.ptr, m)).collect();
        let is_pause_first_screen_scene = meta
            .iter()
            .any(|m| (m.data_id & 0xFFFF_FFFF) == u64::from(PAUSE_FIRST_SCREEN_HASH));

        let mut logo_protected = protected.clone();
        for n in nodes {
            let is_interactive = n.behaviors.iter().any(|&(bvt, _)| {
                bvt == vt.current_tab || bvt == vt.fwui_list || bvt == vt.filter_focus
            });
            if is_interactive {
                mark_ancestors(n.ptr, &mut logo_protected);
            }
            // Protect every node (and its ancestor containers) that lies in the menu rows /
            // prompts region (`y >= 420`) or spans the full sidebar/screen (`h > 400 || w > 1040`).
            if let Some(m) = meta_map.get(&n.ptr)
                && let Some([x, y, w, h]) = m.layout_rect
                && x.is_finite()
                && y.is_finite()
                && w.is_finite()
                && h.is_finite()
                && (y >= PAUSE_HEADER_BOTTOM_MAX_Y
                    || (y + h) > PAUSE_HEADER_BOTTOM_MAX_Y
                    || h > 400.0
                    || w > PAUSE_HEADER_RIGHT_MAX_X
                    || x > PAUSE_HEADER_RIGHT_MAX_X)
            {
                mark_ancestors(n.ptr, &mut logo_protected);
            }
        }
        let mut logo_set: HashSet<u64> = HashSet::new();
        for n in nodes {
            if logo_protected.contains(&n.ptr) {
                continue;
            }
            let hash_or_label_match = is_pause_logo_node_hash(n.name_hash)
                || n.text.as_deref().is_some_and(is_pause_logo_node_label);
            let header_slot_match = is_pause_first_screen_scene
                && meta_map
                    .get(&n.ptr)
                    .and_then(|m| m.layout_rect)
                    .is_some_and(is_pause_header_logo_rect);
            if (hash_or_label_match || header_slot_match) && logo_set.insert(n.ptr) {
                plan.logo_targets.push(n.ptr);
            }
        }
    }

    plan
}

// ---------------------------------------------------------------------------
// Lock-free UI-thread runtime state & RAII `americasm-hook` installer
// ---------------------------------------------------------------------------

static TITLE_BASE: AtomicUsize = AtomicUsize::new(0);
static WORLD_READY: AtomicBool = AtomicBool::new(false);
static HIDE_SP_TABS: AtomicBool = AtomicBool::new(false);
static HIDE_FILTER_RAIL: AtomicBool = AtomicBool::new(false);
static HIDE_CRIMINAL_PROFILE: AtomicBool = AtomicBool::new(false);
static HIDE_STORY_HUD: AtomicBool = AtomicBool::new(false);
static HIDE_PAUSE_LOGO: AtomicBool = AtomicBool::new(false);
static PAUSE_LOGO_SLOT_ACTIVE: AtomicBool = AtomicBool::new(false);

static RVA_FWUI_SET_VISIBLE: AtomicUsize = AtomicUsize::new(0);
static RVA_FWUI_SET_ENABLED: AtomicUsize = AtomicUsize::new(0);
static RVA_FWUI_CAST_TO_CONTAINER: AtomicUsize = AtomicUsize::new(0);
static RVA_CURRENT_TAB_GET_BUTTON: AtomicUsize = AtomicUsize::new(0);
static RVA_G_FWUI_SCENE_MGR: AtomicUsize = AtomicUsize::new(0);
static RVA_G_UI_HUD_MGR: AtomicUsize = AtomicUsize::new(0);
static RVA_G_MAP_MGR: AtomicUsize = AtomicUsize::new(0);
static RVA_VT_FWUI_TEXT: AtomicUsize = AtomicUsize::new(0);
static RVA_VT_MAP_UI_OBJ: AtomicUsize = AtomicUsize::new(0);
static RVA_VT_PAUSE_MAP_UI_OBJ: AtomicUsize = AtomicUsize::new(0);
static RVA_VT_CURRENT_TAB: AtomicUsize = AtomicUsize::new(0);
static RVA_VT_FILTER_FOCUS: AtomicUsize = AtomicUsize::new(0);
static RVA_VT_FWUI_LIST: AtomicUsize = AtomicUsize::new(0);
static RVA_VT_PART_NODE: AtomicUsize = AtomicUsize::new(0);

static PAUSE_TABS_HIDDEN: AtomicU64 = AtomicU64::new(0);
static MAP_RAILS_HIDDEN: AtomicU64 = AtomicU64::new(0);
static PAUSE_LOGOS_HIDDEN: AtomicU64 = AtomicU64::new(0);
static APPS_BLOCKED: AtomicU64 = AtomicU64::new(0);
static LOGO_HIDE_LOGS: AtomicU32 = AtomicU32::new(0);
static LOGO_MISS_LOGS: AtomicU32 = AtomicU32::new(0);
static LOGO_TRACK_LOGS: AtomicU32 = AtomicU32::new(0);
const LOGO_DIAG_LOG_MAX: u32 = 8;

/// Pause Menu first-screen header emblem panels captured on frame 0 by `pause_trim::panel_called`
/// so `sweep_pause_menu_ui` can keep their `NODE_OPACITY` pinned to `0` across intro fade-in
/// tweens without collapsing layout (`Map`/`Settings` remain at `ROW_Y = 448`).
static TRACKED_LOGO_PANELS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// Records a Pause Menu header logo panel pointer captured by `pause_trim::panel_called` so
/// subsequent ticks keep its `NODE_OPACITY` zeroed even if the menu's fade-in animation re-writes
/// opacity back toward 255.
pub(crate) fn register_pause_logo_panel(panel_addr: usize, data_id: u64, rect: [f32; 4]) {
    if panel_addr < MIN_USER_ADDR {
        return;
    }
    let mut list = TRACKED_LOGO_PANELS.lock().unwrap_or_else(|e| e.into_inner());
    let is_new = !list.iter().any(|&(p, _)| p == panel_addr);
    if is_new {
        if list.len() >= 16 {
            list.remove(0);
        }
        list.push((panel_addr, data_id));
    }
    drop(list);
    if is_new && LOGO_TRACK_LOGS.fetch_add(1, Ordering::Relaxed) < LOGO_DIAG_LOG_MAX {
        let shown = read_u16_safe(panel_addr + 0x154).unwrap_or(0);
        let op = read_u8_safe(panel_addr + PART_NODE_OPACITY_OFF).unwrap_or(0);
        let kids = read_u32_safe(panel_addr + PART_NODE_CHILD_COUNT_OFF).unwrap_or(0);
        let kid0 = if kids > 0 {
            read_u64_safe(panel_addr + PART_NODE_CHILDREN_OFF)
                .map(|p| p as usize)
                .filter(|&p| p >= MIN_USER_ADDR)
                .and_then(read_u64_safe)
                .map(|p| p as usize)
                .filter(|&p| p >= MIN_USER_ADDR)
                .map(|k| {
                    let k_id = read_u64_safe(k + PART_DATA_ID_OFF).unwrap_or(0);
                    let k_sh = read_u16_safe(k + 0x154).unwrap_or(0);
                    let k_op = read_u8_safe(k + PART_NODE_OPACITY_OFF).unwrap_or(0);
                    let k_n = read_u32_safe(k + PART_NODE_CHILD_COUNT_OFF).unwrap_or(0);
                    let k_rect = read_part_layout_rect(k)
                        .map(|r| format!("[{:.0},{:.0},{:.0},{:.0}]", r[0], r[1], r[2], r[3]))
                        .unwrap_or_else(|| "none".to_string());
                    format!("id={k_id:#018x} rect={k_rect} shown={k_sh:#06x} op={k_op} kids={k_n}")
                })
                .unwrap_or_else(|| "unreadable".to_string())
        } else {
            "none".to_string()
        };
        crate::diag_log::log(
            "pause_logo_tracked",
            &format!(
                "id={data_id:#018x} ptr={panel_addr:#x} rect=[{:.0},{:.0},{:.0},{:.0}] shown={shown:#06x} op={op} kids={kids} kid0=({kid0})",
                rect[0], rect[1], rect[2], rect[3]
            ),
        );
    }
}

fn clear_tracked_pause_logo_panels() {
    if let Ok(mut list) = TRACKED_LOGO_PANELS.try_lock() {
        list.clear();
    }
}

fn hide_tracked_pause_logo_panels(base: usize) -> u64 {
    let part_node_vt = part_node_vtable_abs() as u64;
    if base == 0 || part_node_vt == 0 {
        return 0;
    }
    let snapshot: Vec<(usize, u64)> = match TRACKED_LOGO_PANELS.try_lock() {
        Ok(list) => list.clone(),
        Err(_) => return 0,
    };
    let mut changed_total = 0u64;
    let mut live: Vec<(usize, u64)> = Vec::with_capacity(snapshot.len());
    for (addr, data_id) in snapshot {
        let valid = read_u64_safe(addr + PART_DATA_ID_OFF) == Some(data_id)
            && read_u64_safe(addr + PART_NODE_OFF) == Some(part_node_vt)
            && read_part_layout_rect(addr).is_some_and(is_pause_header_logo_rect);
        if !valid {
            continue;
        }
        live.push((addr, data_id));
        changed_total += hide_part_node_tree_opacity(addr, part_node_vt) as u64;
    }
    if let Ok(mut list) = TRACKED_LOGO_PANELS.try_lock()
        && live.len() != list.len()
    {
        *list = live;
    }
    changed_total
}

thread_local! {
    static PAUSE_UPDATE_INNER: Cell<usize> = const { Cell::new(0) };
    static CURRENT_TAB_HASH_OUT: Cell<usize> = const { Cell::new(0) };
    static LAST_PAUSE_UI_SWEEP: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Active R20 Pause Menu & Map Filter Rail `americasm_hook` handles.
/// Automatically restores every hooked site on [`Drop`].
pub struct PauseUiHooks {
    _dispatch_detour: Option<EntryDetour>,
    _update_flags_hook: Option<CallSiteHook>,
    _tab_hash_hook: Option<CallSiteHook>,
    _filter_focus_detour: Option<EntryDetour>,
    installed_count: usize,
}

// SAFETY: `PauseUiHooks` is synchronized exclusively behind `runtime::RUNTIME`.
unsafe impl Send for PauseUiHooks {}

impl PauseUiHooks {
    /// Installs the AOB-resolved R20 Pause Menu SP-tab & Map Filter Rail hooks when opted in
    /// via `switches`. Returns `None` without touching any code bytes if `switches` disables
    /// both features.
    ///
    /// # Safety
    /// `base` and `resolved` must point into a validated mapped host engine `.text` image whose
    /// code pages remain valid until this struct is dropped.
    pub unsafe fn install(
        base: usize,
        resolved: &ResolvedPauseUi,
        switches: &SpDisableSwitches,
    ) -> Option<Self> {
        let want_tabs = pause_sp_tabs_enabled(switches);
        let want_rails = map_filter_rail_enabled(switches);
        if !want_tabs && !want_rails {
            return None;
        }

        // Publish AOB-resolved RVAs atomically before activating any hook.
        RVA_FWUI_SET_VISIBLE.store(resolved.fwui_set_visible, Ordering::Release);
        RVA_FWUI_SET_ENABLED.store(resolved.fwui_set_enabled, Ordering::Release);
        RVA_FWUI_CAST_TO_CONTAINER.store(resolved.fwui_cast_to_container, Ordering::Release);
        RVA_CURRENT_TAB_GET_BUTTON.store(resolved.current_tab_get_button, Ordering::Release);
        RVA_G_FWUI_SCENE_MGR.store(resolved.g_fwui_scene_manager, Ordering::Release);
        RVA_G_UI_HUD_MGR.store(resolved.g_ui_hud_mgr, Ordering::Release);
        RVA_G_MAP_MGR.store(resolved.g_map_mgr, Ordering::Release);
        RVA_VT_FWUI_TEXT.store(resolved.vtable_fwui_text, Ordering::Release);
        RVA_VT_MAP_UI_OBJ.store(resolved.vtable_map_ui_obj, Ordering::Release);
        RVA_VT_PAUSE_MAP_UI_OBJ.store(resolved.vtable_pause_map_ui_obj, Ordering::Release);
        RVA_VT_CURRENT_TAB.store(resolved.vtable_current_tab, Ordering::Release);
        RVA_VT_FILTER_FOCUS.store(resolved.vtable_filter_focus, Ordering::Release);
        RVA_VT_FWUI_LIST.store(resolved.vtable_fwui_list, Ordering::Release);
        TITLE_BASE.store(base, Ordering::Release);

        // Stay dormant until `world_ready` flips true on the script tick thread!
        WORLD_READY.store(false, Ordering::Release);
        HIDE_SP_TABS.store(want_tabs, Ordering::Release);
        HIDE_FILTER_RAIL.store(want_rails && !map_rail_test_off(), Ordering::Release);
        HIDE_PAUSE_LOGO.store(!pause_logo_opt_out(), Ordering::Release);
        PAUSE_LOGO_SLOT_ACTIVE.store(false, Ordering::Release);

        let mut installed_count = 0usize;

        let dispatch_detour = if want_tabs {
            match unsafe {
                EntryDetour::install_guarded(
                    base + resolved.dispatch_app_transition,
                    "asi::on_dispatch_app_transition",
                    HookCriticality::NonCritical,
                    on_dispatch_app_transition,
                    0,
                )
            } {
                Ok(h) => {
                    installed_count += 1;
                    Some(h)
                }
                Err(err) => {
                    tracing::warn!(%err, "cta-mp: DispatchAppTransition detour skipped");
                    None
                }
            }
        } else {
            None
        };

        let update_flags_hook = match unsafe {
            CallSiteHook::install_before_after_guarded(
                base + resolved.pause_update_flags_site,
                "asi::on_pause_update_flags_before",
                on_pause_update_flags_before,
                "asi::on_pause_update_flags_after",
                on_pause_update_flags_after,
                HookCriticality::NonCritical,
                0,
            )
        } {
            Ok(h) => {
                installed_count += 1;
                Some(h)
            }
            Err(err) => {
                tracing::warn!(%err, "cta-mp: PauseUpdateFlags hook skipped");
                None
            }
        };

        let tab_hash_hook = if want_tabs {
            match unsafe {
                CallSiteHook::install_before_after_guarded(
                    base + resolved.current_tab_hash_site,
                    "asi::on_current_tab_hash_before",
                    on_current_tab_hash_before,
                    "asi::on_current_tab_hash_after",
                    on_current_tab_hash_after,
                    HookCriticality::NonCritical,
                    0,
                )
            } {
                Ok(h) => {
                    installed_count += 1;
                    Some(h)
                }
                Err(err) => {
                    tracing::warn!(%err, "cta-mp: CurrentTab::OnInput hook skipped");
                    None
                }
            }
        } else {
            None
        };

        let filter_focus_detour = if want_rails {
            match unsafe {
                EntryDetour::install_guarded(
                    base + resolved.filter_focus_on_msg,
                    "asi::on_filter_focus_on_msg",
                    HookCriticality::NonCritical,
                    on_filter_focus_on_msg,
                    0,
                )
            } {
                Ok(h) => {
                    installed_count += 1;
                    Some(h)
                }
                Err(err) => {
                    tracing::warn!(%err, "cta-mp: FilterFocus::OnMessage detour skipped");
                    None
                }
            }
        } else {
            None
        };

        if installed_count == 0 {
            deactivate();
            return None;
        }

        Some(Self {
            _dispatch_detour: dispatch_detour,
            _update_flags_hook: update_flags_hook,
            _tab_hash_hook: tab_hash_hook,
            _filter_focus_detour: filter_focus_detour,
            installed_count,
        })
    }

    pub fn installed_count(&self) -> usize {
        self.installed_count
    }
}

impl Drop for PauseUiHooks {
    fn drop(&mut self) {
        deactivate();
    }
}

/// Enables or updates runtime Pause UI & Story HUD purge switches once `world_ready` becomes true.
pub fn sync_switches(world_ready: bool, switches: &SpDisableSwitches) {
    HIDE_SP_TABS.store(pause_sp_tabs_enabled(switches), Ordering::Release);
    HIDE_FILTER_RAIL.store(
        map_filter_rail_enabled(switches) && !map_rail_test_off(),
        Ordering::Release,
    );
    HIDE_CRIMINAL_PROFILE.store(criminal_profile_purge_enabled(switches), Ordering::Release);
    HIDE_STORY_HUD.store(story_hud_purge_enabled(switches), Ordering::Release);
    HIDE_PAUSE_LOGO.store(world_ready && !pause_logo_opt_out(), Ordering::Release);
    if !world_ready {
        PAUSE_LOGO_SLOT_ACTIVE.store(false, Ordering::Release);
    }
    WORLD_READY.store(world_ready, Ordering::Release);
}

/// Test switch for the map cursor A/B: `AMERICASM_MAP_RAIL_OFF=1` leaves the map's filter rail
/// and its hover id alone.
fn map_rail_test_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("AMERICASM_MAP_RAIL_OFF").is_ok_and(|v| v.trim() == "1"))
}

/// Pure env-value evaluator for the Pause Menu AmericasM logo replacement opt-out switch:
/// `AMERICASM_PAUSE_LOGO_OFF=1` or `AMERICASM_PAUSE_LOGO=0` keeps the stock game logo untouched.
pub fn pause_logo_opt_out_from_values(off_var: Option<&str>, logo_var: Option<&str>) -> bool {
    off_var.is_some_and(|v| v.trim() == "1") || logo_var.is_some_and(|v| v.trim() == "0")
}

/// Returns `true` when the user opted out of Pause Menu AmericasM logo replacement.
pub fn pause_logo_opt_out() -> bool {
    static OPT_OUT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OPT_OUT.get_or_init(|| {
        pause_logo_opt_out_from_values(
            std::env::var("AMERICASM_PAUSE_LOGO_OFF").ok().as_deref(),
            std::env::var("AMERICASM_PAUSE_LOGO").ok().as_deref(),
        )
    })
}

/// Updates whether the Pause Menu header AmericasM logo slot is currently active (true ONLY when
/// in multiplayer `world_ready`, on the Pause Menu first screen, and not opted out).
pub fn sync_pause_logo_slot(active: bool) {
    let effective = active && !pause_logo_opt_out();
    let prev = PAUSE_LOGO_SLOT_ACTIVE.swap(effective, Ordering::Release);
    if prev && !effective {
        clear_tracked_pause_logo_panels();
    }
}

/// Lock-free query: returns `true` when the Pause Menu is open in MP mode and the AmericasM
/// header brand mark should be rendered in the pause-menu logo slot.
#[inline]
pub fn is_pause_logo_slot_active() -> bool {
    PAUSE_LOGO_SLOT_ACTIVE.load(Ordering::Acquire) && !pause_logo_opt_out()
}

/// Publishes the verified `vtable_ui_part_node` RVA (and title base if not yet published) so Pause
/// Menu stock logo hiding can zero `NODE_OPACITY` (`obj + 0xC8 + 0x8F`) cleanly without collapsing
/// layout or shifting `Map`/`Settings`.
pub fn publish_part_node_vtable(base: usize, vtable_rva: usize) {
    if base != 0 {
        let _ = TITLE_BASE.compare_exchange(0, base, Ordering::AcqRel, Ordering::Acquire);
    }
    if vtable_rva != 0 {
        RVA_VT_PART_NODE.store(vtable_rva, Ordering::Release);
    }
}

/// Returns the absolute `vtable_ui_part_node` address when both the title base and RVA are known.
#[inline]
pub(crate) fn part_node_vtable_abs() -> usize {
    let base = TITLE_BASE.load(Ordering::Acquire);
    let rva = RVA_VT_PART_NODE.load(Ordering::Acquire);
    if base != 0 && rva != 0 {
        base.wrapping_add(rva)
    } else {
        0
    }
}

/// Lock-free query: returns `true` when stock Pause Menu header logo hiding is currently active
/// (multiplayer `world_ready`, not opted out via `AMERICASM_PAUSE_LOGO_OFF=1`).
#[inline]
pub fn pause_logo_hide_active() -> bool {
    WORLD_READY.load(Ordering::Acquire)
        && HIDE_PAUSE_LOGO.load(Ordering::Acquire)
        && !pause_logo_opt_out()
}

/// Returns the logical screen rectangle for the AmericasM Pause Menu logo when the slot is active,
/// or `None` when the Pause Menu is closed, opted out, or not in multiplayer mode.
pub fn pause_logo_slot_rect(canvas_w: u32, canvas_h: u32) -> Option<PauseLogoSlotRect> {
    if !is_pause_logo_slot_active() {
        return None;
    }
    compute_pause_logo_slot_rect(canvas_w, canvas_h)
}

/// Lock-free emergency disable used on `DLL_PROCESS_DETACH` / `Drop`.
pub fn deactivate() {
    WORLD_READY.store(false, Ordering::SeqCst);
    HIDE_SP_TABS.store(false, Ordering::SeqCst);
    HIDE_FILTER_RAIL.store(false, Ordering::SeqCst);
    HIDE_CRIMINAL_PROFILE.store(false, Ordering::SeqCst);
    HIDE_STORY_HUD.store(false, Ordering::SeqCst);
    HIDE_PAUSE_LOGO.store(false, Ordering::SeqCst);
    PAUSE_LOGO_SLOT_ACTIVE.store(false, Ordering::SeqCst);
}

pub fn criminal_profile_purge_active() -> bool {
    WORLD_READY.load(Ordering::Acquire) && HIDE_CRIMINAL_PROFILE.load(Ordering::Acquire)
}

pub fn story_hud_purge_active() -> bool {
    WORLD_READY.load(Ordering::Acquire) && HIDE_STORY_HUD.load(Ordering::Acquire)
}

pub fn tabs_hidden_count() -> u64 {
    PAUSE_TABS_HIDDEN.load(Ordering::Relaxed)
}

pub fn rails_hidden_count() -> u64 {
    MAP_RAILS_HIDDEN.load(Ordering::Relaxed)
}

pub fn pause_logos_hidden_count() -> u64 {
    PAUSE_LOGOS_HIDDEN.load(Ordering::Relaxed)
}

pub fn blocked_apps_count() -> u64 {
    APPS_BLOCKED.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// Hook callbacks (UI thread, strictly lock-free)
// ---------------------------------------------------------------------------

/// App whose transition requests are logged (0 = none), set by the weapon wheel probe.
static LOG_APP_REQUESTS: AtomicU32 = AtomicU32::new(0);
static APP_REQUESTS_LOGGED: AtomicU32 = AtomicU32::new(0);
const APP_REQUESTS_LOG_MAX: u32 = 60;

/// Logs the first [`APP_REQUESTS_LOG_MAX`] transition requests the engine dispatches to `app_hash`.
pub fn log_app_requests(app_hash: u32) {
    LOG_APP_REQUESTS.store(app_hash, Ordering::Relaxed);
}

fn log_app_request(app_hash: u32, req: usize) {
    let wanted = LOG_APP_REQUESTS.load(Ordering::Relaxed);
    if wanted == 0 || app_hash != wanted {
        return;
    }
    let n = APP_REQUESTS_LOGGED.fetch_add(1, Ordering::Relaxed);
    if n >= APP_REQUESTS_LOG_MAX {
        return;
    }
    let words: Vec<String> = (0..4)
        .map(|i| read_u64_safe(req + i * 8).map_or_else(|| "?".to_owned(), |w| format!("{w:016x}")))
        .collect();
    crate::diag_log::log(
        "app_request",
        &format!("n={n} app=0x{app_hash:08x} req=[{}]", words.join(" ")),
    );
}

fn on_dispatch_app_transition(regs: &mut HookRegs, _user: usize) {
    if crate::runtime::is_detaching() {
        return;
    }
    let req = regs.rdx as usize;
    if req < MIN_USER_ADDR {
        return;
    }
    let Some(app_hash) = read_u32_safe(req + 8) else {
        return;
    };
    log_app_request(app_hash, req);
    if !WORLD_READY.load(Ordering::Relaxed) || !HIDE_SP_TABS.load(Ordering::Relaxed) {
        return;
    }
    if is_blocked_pause_app(app_hash) {
        // Zero `req + 0x08` so `DispatchAppTransition` misses the sorted UIApp registry
        // binary search and returns `0` cleanly without opening SP-only Pause Menu apps.
        if write_u32_safe(req + 8, 0) {
            let n = APPS_BLOCKED.fetch_add(1, Ordering::Relaxed);
            if n < BLOCKED_APPS_LOG_MAX {
                crate::diag_log::log("pause_app_blocked", &format!("app=0x{app_hash:08x}"));
            }
        }
    }
}

fn on_pause_update_flags_before(regs: &mut HookRegs, _user: usize) {
    if crate::runtime::is_detaching() || !WORLD_READY.load(Ordering::Relaxed) {
        PAUSE_UPDATE_INNER.with(|c| c.set(0));
        return;
    }
    PAUSE_UPDATE_INNER.with(|c| c.set(regs.rcx as usize));
}

fn on_pause_update_flags_after(_regs: &mut HookRegs, _user: usize) {
    let inner = PAUSE_UPDATE_INNER.with(|c| c.replace(0));
    if crate::runtime::is_detaching() || !WORLD_READY.load(Ordering::Relaxed) {
        return;
    }
    let hide_tabs = HIDE_SP_TABS.load(Ordering::Relaxed);
    let hide_rails = HIDE_FILTER_RAIL.load(Ordering::Relaxed);
    let hide_logo = HIDE_PAUSE_LOGO.load(Ordering::Relaxed) && !pause_logo_opt_out();
    if !hide_tabs && !hide_rails && !hide_logo {
        return;
    }
    let base = TITLE_BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }

    if hide_tabs && inner >= MIN_USER_ADDR {
        // Clear SP-only `CPauseMenuApp` story/photo flags while keeping `MapAvailable = 1`.
        let _ = write_u8_safe(inner + 0x89, 0); // PhotoModeAvailable
        let _ = write_u8_safe(inner + 0x8a, 0); // Story-only flag
    }
    if hide_rails {
        clear_map_filter_state(base);
    }

    let first_open = pause_first_screen_open(base);
    sync_pause_logo_slot(first_open);

    if !is_pause_or_map_ui_context(base) {
        return;
    }

    // SAFETY: executing on the game's UI thread inside `CPauseMenuApp::UpdateFlags`.
    unsafe { sweep_if_due(base, hide_tabs, hide_rails, hide_logo && first_open) };
}

/// Sweeps at most every `PAUSE_UI_SWEEP_INTERVAL` on this thread.
///
/// # Safety
/// Game main thread, with the pause menu or map on screen.
unsafe fn sweep_if_due(base: usize, hide_tabs: bool, hide_rails: bool, hide_logo: bool) {
    let now = Instant::now();
    let should_sweep = LAST_PAUSE_UI_SWEEP.with(|c| {
        if c.get()
            .is_none_or(|last| now.duration_since(last) >= PAUSE_UI_SWEEP_INTERVAL)
        {
            c.set(Some(now));
            true
        } else {
            false
        }
    });
    if should_sweep {
        unsafe { sweep_pause_menu_ui(base, hide_tabs, hide_rails, hide_logo) };
    }
}

/// Hides the story tabs (and stock pause-menu header logo on the first screen) from the script
/// tick as well: the pause flag update hooked above runs as the pause menu opens, before the
/// map scene and its top bar exist, so it never saw them.
pub fn sweep_from_tick() {
    if crate::runtime::is_detaching() || !WORLD_READY.load(Ordering::Relaxed) {
        return;
    }
    let hide_tabs = HIDE_SP_TABS.load(Ordering::Relaxed);
    let hide_logo = HIDE_PAUSE_LOGO.load(Ordering::Relaxed) && !pause_logo_opt_out();
    if !hide_tabs && !hide_logo {
        return;
    }
    let base = TITLE_BASE.load(Ordering::Acquire);
    if base == 0 || !is_pause_or_map_ui_context(base) {
        return;
    }
    let first_open = pause_first_screen_open(base);
    // SAFETY: the script tick runs on the game's main thread, as the UI update does.
    unsafe { sweep_if_due(base, hide_tabs, false, hide_logo && first_open) };
}

fn on_current_tab_hash_before(regs: &mut HookRegs, _user: usize) {
    CURRENT_TAB_HASH_OUT.with(|c| c.set(0));
    if crate::runtime::is_detaching()
        || !WORLD_READY.load(Ordering::Relaxed)
        || !HIDE_SP_TABS.load(Ordering::Relaxed)
    {
        return;
    }
    let base = TITLE_BASE.load(Ordering::Acquire);
    if !is_pause_or_map_ui_context(base) {
        return;
    }
    let orient = (regs.rcx & 0xff) as u8;
    let hash_out = regs.rdx as usize;
    if (orient == 0 || orient == 1) && hash_out >= MIN_USER_ADDR {
        CURRENT_TAB_HASH_OUT.with(|c| c.set(hash_out));
    }
}

fn on_current_tab_hash_after(_regs: &mut HookRegs, _user: usize) {
    let hash_out = CURRENT_TAB_HASH_OUT.with(|c| c.replace(0));
    if hash_out >= MIN_USER_ADDR && !crate::runtime::is_detaching() {
        // Overwrite the returned input-event hash with `0` so `ev->CheckInput(ev, &0)` returns
        // false and LB/RB stay cleanly locked on `MAP`.
        let _ = write_u32_safe(hash_out, 0);
    }
}

fn on_filter_focus_on_msg(regs: &mut HookRegs, _user: usize) {
    if crate::runtime::is_detaching()
        || !WORLD_READY.load(Ordering::Relaxed)
        || !HIDE_FILTER_RAIL.load(Ordering::Relaxed)
    {
        return;
    }
    let base = TITLE_BASE.load(Ordering::Acquire);
    if !is_pause_or_map_ui_context(base) {
        return;
    }
    let self_ptr = regs.rcx as usize;
    if self_ptr >= MIN_USER_ADDR
        && let Some(owner_ref) = read_u64_safe(self_ptr + 0x30)
            .map(|p| p as usize)
            .filter(|&p| p >= MIN_USER_ADDR)
        && let Some(owner) = read_u64_safe(owner_ref + 0x10)
            .map(|p| p as usize)
            .filter(|&p| p >= MIN_USER_ADDR)
    {
        // SAFETY: executing on UI thread; disabling `owner` clears `[owner + 0x153]` so
        // `FilterFocus::OnMessage` bails cleanly without activating hovered map filters.
        unsafe {
            engine_fwui_set_enabled(base, owner as u64, false);
            engine_fwui_set_visible(base, owner as u64, false);
        }
    }
    clear_map_filter_state(base);
}

// ---------------------------------------------------------------------------
// Live UI-thread `fwuiScene` walker & `CUIAppManager` helpers
// ---------------------------------------------------------------------------

fn clear_map_filter_state(base: usize) {
    let map_mgr_rva = RVA_G_MAP_MGR.load(Ordering::Acquire);
    if map_mgr_rva == 0 {
        return;
    }
    if let Some(map_mgr) = read_u64_safe(base + map_mgr_rva)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)
    {
        let _ = write_u32_safe(map_mgr + 0x4c0, 0);
    }
}

/// The UI app object registered under `app_hash` in the HUD app table.
pub fn ui_app_object(base: usize, app_hash: u32) -> Option<usize> {
    let hud_rva = RVA_G_UI_HUD_MGR.load(Ordering::Acquire);
    if hud_rva == 0 {
        return None;
    }
    let mgr = read_u64_safe(base + hud_rva)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)?;
    let entries = read_u64_safe(mgr + 0x20)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)?;
    let count = usize::from(read_u16_safe(mgr + 0x28).unwrap_or(0)).min(256);
    if count == 0 {
        return None;
    }
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry_addr = entries + mid * 16;
        let key = read_u32_safe(entry_addr)?;
        match key.cmp(&app_hash) {
            std::cmp::Ordering::Equal => {
                return read_u64_safe(entry_addr + 8)
                    .map(|p| p as usize)
                    .filter(|&p| p >= MIN_USER_ADDR);
            }
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

fn ui_app_state(base: usize, app_hash: u32) -> Option<u8> {
    read_u8_safe(ui_app_object(base, app_hash)? + UI_APP_STATE_OFF)
}

/// The app's current screen hash (`[app+0x68]+0x148`; `+0x140` holds its default), e.g. `idle`,
/// 0 when it has no screen.
pub fn ui_app_screen_hash(base: usize, app_hash: u32) -> Option<u32> {
    let app = ui_app_object(base, app_hash)?;
    let screens = read_u64_safe(app + 0x68)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)?;
    read_u32_safe(screens + 0x148)
}

#[inline]
fn is_ui_app_active(base: usize, app_hash: u32) -> bool {
    ui_app_state(base, app_hash) == Some(UI_APP_STATE_ACTIVE)
}

#[inline]
/// Whether the game's pause menu, its map or its settings are on screen. In MP the game keeps
/// running under them, so its own pause flags stay off; our overlay uses this to step aside.
pub fn pause_menu_visible(base: usize) -> bool {
    is_pause_or_map_ui_context(base) || is_ui_app_active(base, UI_APP_SETTINGS_MENU)
}

/// Publishes the HUD app table's and the map manager's globals for the UI app reads
/// ([`map_open`], [`pause_menu_visible`], [`map_hovered_blip_handle`]) when the pause UI hooks are
/// not installed (a no-op for each once they are).
pub fn publish_ui_globals(hud_mgr_rva: usize, map_mgr_rva: usize) {
    let _ = RVA_G_UI_HUD_MGR.compare_exchange(0, hud_mgr_rva, Ordering::AcqRel, Ordering::Acquire);
    let _ = RVA_G_MAP_MGR.compare_exchange(0, map_mgr_rva, Ordering::AcqRel, Ordering::Acquire);
}

/// The handle of the blip the pause map's reticle rests on (`map_mgr + 0x4BC`), `None` when it
/// rests on none or the map manager is not known.
pub fn map_hovered_blip_handle(base: usize) -> Option<u32> {
    let rva = RVA_G_MAP_MGR.load(Ordering::Acquire);
    if base == 0 || rva == 0 {
        return None;
    }
    let map_mgr = read_u64_safe(base + rva)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)?;
    read_u32_safe(map_mgr + MAP_MGR_HOVERED_BLIP_HANDLE).filter(|&h| h != 0)
}

/// Whether the pause map is up (its UI app is active), opened from the menu or on its own.
pub fn map_open(base: usize) -> bool {
    base != 0 && is_ui_app_active(base, UI_APP_MAP)
}

/// Whether the pause menu's first screen (its list of entries) is up: the menu is active and
/// neither its map nor its settings is.
pub fn pause_first_screen_open(base: usize) -> bool {
    base != 0
        && is_ui_app_active(base, UI_APP_PAUSE_MENU)
        && !is_ui_app_active(base, UI_APP_MAP)
        && !is_ui_app_active(base, UI_APP_SETTINGS_MENU)
}

/// `map_mgr + 0x4BC`: handle (`CBlip + 0x140`) of the blip the pause map cursor rests on, `0`
/// when none (live read 2026-12-12: set while the ring sits on a blip, cleared off it).
const MAP_MGR_HOVERED_BLIP_HANDLE: usize = 0x4bc;
/// `fwPool<CBlip>` slot stride; a blip handle's slot index is `handle >> 8`.
const BLIP_SLOT_STRIDE: usize = 0x150;
/// `CBlip + 0xD0`: the blip's world `x, y` (the player's arrow follows the player).
const BLIP_WORLD_POS_OFF: usize = 0xd0;
const BLIP_HANDLE_OFF: usize = 0x140;
/// How far (metres, on the map plane) a hovered blip may sit from the local player and still be
/// the player's own arrow.
const OWN_ARROW_RADIUS_M: f32 = 3.0;

/// Whether the pause map is open with its cursor on the local player's own arrow: the hovered
/// blip (`map_mgr + 0x4BC`) is a live blip standing where the local player stands.
/// `blip_pool_global` is the address of the `g_BlipPool` pointer.
pub fn map_hovers_own_arrow(base: usize, blip_pool_global: usize, local_pos: [f32; 3]) -> bool {
    if base == 0 || !is_ui_app_active(base, UI_APP_MAP) {
        return false;
    }
    let map_mgr_rva = RVA_G_MAP_MGR.load(Ordering::Acquire);
    if map_mgr_rva == 0 {
        return false;
    }
    let Some(map_mgr) = read_u64_safe(base + map_mgr_rva)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)
    else {
        return false;
    };
    let handle = read_u32_safe(map_mgr + MAP_MGR_HOVERED_BLIP_HANDLE).unwrap_or(0);
    if handle == 0 {
        return false;
    }
    let untag = |p: u64| (p & !0x0f) as usize;
    let Some(pool) = read_u64_safe(blip_pool_global)
        .map(untag)
        .filter(|&p| p >= MIN_USER_ADDR)
    else {
        return false;
    };
    let storage = read_u64_safe(pool).map(untag).unwrap_or(0);
    let stride = read_u32_safe(pool + 0x08).unwrap_or(0) as usize;
    let cap = read_u32_safe(pool + 0x0c).unwrap_or(0) as usize;
    let idx = (handle >> 8) as usize;
    if storage < MIN_USER_ADDR || stride != BLIP_SLOT_STRIDE || idx >= cap.min(8192) {
        return false;
    }
    let blip = storage + idx * BLIP_SLOT_STRIDE;
    if read_u32_safe(blip + BLIP_HANDLE_OFF) != Some(handle) {
        return false;
    }
    let (Some(x), Some(y)) = (
        read_u32_safe(blip + BLIP_WORLD_POS_OFF).map(f32::from_bits),
        read_u32_safe(blip + BLIP_WORLD_POS_OFF + 4).map(f32::from_bits),
    ) else {
        return false;
    };
    own_arrow_at([x, y], local_pos)
}

/// Whether a blip at map position `blip_xy` is the local player's own arrow (`local_pos`).
pub fn own_arrow_at(blip_xy: [f32; 2], local_pos: [f32; 3]) -> bool {
    let (dx, dy) = (blip_xy[0] - local_pos[0], blip_xy[1] - local_pos[1]);
    let d2 = dx * dx + dy * dy;
    d2.is_finite() && d2 <= OWN_ARROW_RADIUS_M * OWN_ARROW_RADIUS_M
}

fn is_pause_or_map_ui_context(base: usize) -> bool {
    base != 0
        && !is_ui_app_active(base, UI_APP_SETTINGS_MENU)
        && (is_ui_app_active(base, UI_APP_PAUSE_MENU) || is_ui_app_active(base, UI_APP_MAP))
}

unsafe fn sweep_pause_menu_ui(base: usize, hide_tabs: bool, hide_rails: bool, hide_logo: bool) {
    let scene_mgr_rva = RVA_G_FWUI_SCENE_MGR.load(Ordering::Acquire);
    if scene_mgr_rva == 0 {
        return;
    }
    let Some(scene_mgr) = read_u64_safe(base + scene_mgr_rva)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)
    else {
        return;
    };
    let group_count = (read_u32_safe(scene_mgr + 0x08).unwrap_or(0) as usize).min(256);
    let Some(groups) = read_u64_safe(scene_mgr + 0x10)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)
    else {
        return;
    };
    if group_count == 0 {
        return;
    }

    let vt = PauseUiVtables {
        fwui_text: RVA_VT_FWUI_TEXT.load(Ordering::Acquire) as u64,
        map_ui_obj: RVA_VT_MAP_UI_OBJ.load(Ordering::Acquire) as u64,
        pause_map_ui_obj: RVA_VT_PAUSE_MAP_UI_OBJ.load(Ordering::Acquire) as u64,
        current_tab: RVA_VT_CURRENT_TAB.load(Ordering::Acquire) as u64,
        filter_focus: RVA_VT_FILTER_FOCUS.load(Ordering::Acquire) as u64,
        fwui_list: RVA_VT_FWUI_LIST.load(Ordering::Acquire) as u64,
    };

    let mut hidden_tabs = 0u64;
    let mut hidden_rails = 0u64;
    let mut hidden_logos = 0u64;

    for g in 0..group_count {
        let grp = groups + g * 0x110;
        if !is_readable_range(grp, 16) {
            break;
        }
        // SAFETY: verified 16-byte control header is committed & readable.
        let ctrl = unsafe { std::slice::from_raw_parts(grp as *const u8, 16) };
        for (s, &cbyte) in ctrl.iter().enumerate() {
            if (cbyte & 0x80) != 0 {
                continue;
            }
            let entry = grp + 0x10 + s * 0x10;
            let Some(scene_ptr) = read_u64_safe(entry + 8)
                .map(|p| p as usize)
                .filter(|&p| p >= MIN_USER_ADDR)
            else {
                continue;
            };
            let root_obj = (scene_ptr + 0x18) as u64;

            let part_node_vt = part_node_vtable_abs() as u64;
            let mut nodes: Vec<FwuiNodeSnapshot> = Vec::with_capacity(128);
            let mut metas: Vec<FwuiNodeMeta> = Vec::with_capacity(128);
            let mut queue: VecDeque<(u64, usize)> = VecDeque::new();
            let mut seen: HashSet<u64> = HashSet::new();
            queue.push_back((root_obj, 0));
            seen.insert(root_obj);

            while let Some((obj, depth)) = queue.pop_front() {
                if nodes.len() >= MAX_FWUI_NODES || depth > MAX_FWUI_DEPTH {
                    break;
                }
                let obj_addr = obj as usize;
                let Some(vtable) = read_u64_safe(obj_addr) else {
                    continue;
                };
                let vt_rva = vtable.wrapping_sub(base as u64);
                let parent = read_u64_safe(obj_addr + 0x70)
                    .filter(|&p| (p as usize) >= MIN_USER_ADDR)
                    .unwrap_or(0);
                let data_id = read_u64_safe(obj_addr + PART_DATA_ID_OFF).unwrap_or(0);
                let name_hash = read_u32_safe(obj_addr + 0x134).unwrap_or(0);
                let layout_rect = read_part_layout_rect(obj_addr);
                let has_part_node =
                    part_node_vt != 0 && read_u64_safe(obj_addr + PART_NODE_OFF) == Some(part_node_vt);
                let text = if vt_rva == vt.fwui_text {
                    read_u64_safe(obj_addr + 0x160).and_then(|p| read_cstr_safe(p as usize))
                } else {
                    None
                };

                let mut behaviors = Vec::new();
                let mut horiz_tab_buttons = Vec::new();
                for (beh, bvt) in read_obj_behaviors(base, obj_addr) {
                    let orient = if bvt == vt.current_tab {
                        read_u8_safe(beh + 0x2d1)
                    } else {
                        None
                    };
                    if bvt == vt.current_tab && orient == Some(0) {
                        let btn_count = read_u32_safe(beh + 0x2c4).unwrap_or(0).min(16);
                        for idx in 0..btn_count {
                            if let Some(btn) =
                                unsafe { engine_current_tab_get_button(base, beh as u64, idx) }
                            {
                                horiz_tab_buttons.push(btn);
                            }
                        }
                    }
                    behaviors.push((bvt, orient));
                }

                nodes.push(FwuiNodeSnapshot {
                    ptr: obj,
                    parent,
                    vt_rva,
                    name_hash,
                    text,
                    behaviors,
                    horiz_tab_buttons,
                });
                metas.push(FwuiNodeMeta {
                    ptr: obj,
                    data_id,
                    layout_rect,
                    has_part_node,
                });

                if depth < MAX_FWUI_DEPTH
                    && let Some(cont) = unsafe { engine_fwui_cast_to_container(base, obj) }
                {
                    let cont_addr = cont as usize;
                    let ccount = (read_u32_safe(cont_addr + 0x16c).unwrap_or(0) as usize).min(256);
                    if ccount > 0
                        && let Some(carr) = read_u64_safe(cont_addr + 0x170)
                            .map(|p| p as usize)
                            .filter(|&p| p >= MIN_USER_ADDR)
                    {
                        for ci in 0..ccount {
                            if let Some(child) = read_u64_safe(carr + ci * 8)
                                .filter(|&p| (p as usize) >= MIN_USER_ADDR)
                                && seen.insert(child)
                            {
                                queue.push_back((child, depth + 1));
                            }
                        }
                    }
                }
            }

            let plan = plan_pause_scene_hides_with_logo_meta(
                root_obj,
                &nodes,
                &metas,
                vt,
                hide_tabs,
                hide_rails,
                hide_logo,
            );
            log_sweep_once(&nodes, plan.tab_targets.len(), plan.rail_targets.len());
            let meta_by_ptr: HashMap<u64, FwuiNodeMeta> =
                metas.iter().copied().map(|m| (m.ptr, m)).collect();
            for target in plan.tab_targets {
                let was_vis = read_u8_safe(target as usize + 0x154).unwrap_or(0) != 0;
                unsafe {
                    engine_fwui_set_enabled(base, target, false);
                    engine_fwui_set_visible(base, target, false);
                }
                if was_vis {
                    hidden_tabs += 1;
                }
            }
            for rail in plan.rail_targets {
                let was_vis = read_u8_safe(rail as usize + 0x154).unwrap_or(0) != 0;
                unsafe {
                    engine_fwui_set_enabled(base, rail, false);
                    engine_fwui_set_visible(base, rail, false);
                }
                if was_vis {
                    hidden_rails += 1;
                }
            }
            for &logo in &plan.logo_targets {
                let logo_meta = meta_by_ptr.get(&logo).copied().unwrap_or_default();
                if logo_meta.has_part_node {
                    // Opacity-only hide on verified `PART_NODE` parts (and their drawn children
                    // inside the header zone): keeps layout height intact so `Map`/`Settings`
                    // never shift upward while rendering 0 pixels of the stock `VI` emblem.
                    let changed = hide_part_node_tree_opacity(logo as usize, part_node_vt);
                    if changed > 0 {
                        hidden_logos += changed as u64;
                        if LOGO_HIDE_LOGS.fetch_add(1, Ordering::Relaxed) < LOGO_DIAG_LOG_MAX {
                            crate::diag_log::log(
                                "pause_logo_hidden",
                                &format!(
                                    "mode=opacity nodes={changed} id={:#018x} rect={:?}",
                                    logo_meta.data_id, logo_meta.layout_rect
                                ),
                            );
                        }
                    }
                } else {
                    let was_vis = read_u8_safe(logo as usize + 0x154).unwrap_or(0) != 0;
                    // Visibility-only hide: never disables layout containers or sibling interactive nodes.
                    unsafe {
                        engine_fwui_set_visible(base, logo, false);
                    }
                    if was_vis {
                        hidden_logos += 1;
                        if LOGO_HIDE_LOGS.fetch_add(1, Ordering::Relaxed) < LOGO_DIAG_LOG_MAX {
                            crate::diag_log::log(
                                "pause_logo_hidden",
                                &format!(
                                    "mode=visible id={:#018x} rect={:?}",
                                    logo_meta.data_id, logo_meta.layout_rect
                                ),
                            );
                        }
                    }
                }
            }
            if hide_logo
                && plan.logo_targets.is_empty()
                && metas
                    .iter()
                    .any(|m| (m.data_id & 0xFFFF_FFFF) == u64::from(PAUSE_FIRST_SCREEN_HASH))
                && LOGO_MISS_LOGS.fetch_add(1, Ordering::Relaxed) < 2
            {
                let sample: Vec<String> = metas
                    .iter()
                    .filter_map(|m| {
                        let r = m.layout_rect?;
                        (r[1] < 480.0 && r[0] < 1200.0).then(|| {
                            format!(
                                "id={:#018x}:[{:.0},{:.0},{:.0},{:.0}]:pn={}",
                                m.data_id, r[0], r[1], r[2], r[3], u8::from(m.has_part_node)
                            )
                        })
                    })
                    .take(12)
                    .collect();
                crate::diag_log::log(
                    "pause_logo_miss",
                    &format!("scene_nodes={} top_left={sample:?}", nodes.len()),
                );
            }
        }
    }

    if hide_logo {
        hidden_logos += hide_tracked_pause_logo_panels(base);
    }

    if hidden_tabs > 0 {
        PAUSE_TABS_HIDDEN.fetch_add(hidden_tabs, Ordering::Relaxed);
    }
    if hidden_rails > 0 {
        MAP_RAILS_HIDDEN.fetch_add(hidden_rails, Ordering::Relaxed);
    }
    if hidden_logos > 0 {
        PAUSE_LOGOS_HIDDEN.fetch_add(hidden_logos, Ordering::Relaxed);
    }
}

/// How many pause sweeps are logged with the labels they saw (diagnostics).
const SWEEP_LOG_MAX: u32 = 6;
static SWEEPS_LOGGED: AtomicU32 = AtomicU32::new(0);
const TOP_BAR_SWEEP_LOG_MAX: u32 = 12;
static TOP_BAR_SWEEPS_LOGGED: AtomicU32 = AtomicU32::new(0);

/// Logs the first few sweeps: node count, the labels seen and how many tabs and rails are hidden.
fn log_sweep_once(nodes: &[FwuiNodeSnapshot], tabs: usize, rails: usize) {
    // Scenes with the top bar (the LB / RB glyphs around the tabs) get their own, larger budget:
    // they are the ones whose tabs should be hidden.
    let top_bar: Vec<String> = nodes
        .iter()
        .filter(|n| n.name_hash == TOP_BAR_LB_HASH || n.name_hash == TOP_BAR_RB_HASH)
        .map(|n| format!("{:08x}@{:x}", n.name_hash, n.ptr))
        .collect();
    if !top_bar.is_empty() {
        if TOP_BAR_SWEEPS_LOGGED.fetch_add(1, Ordering::Relaxed) < TOP_BAR_SWEEP_LOG_MAX {
            crate::diag_log::log(
                "pause_sweep_top_bar",
                &format!(
                    "nodes={} tabs={tabs} rails={rails} glyphs={top_bar:?}",
                    nodes.len()
                ),
            );
        }
        return;
    }
    if SWEEPS_LOGGED.fetch_add(1, Ordering::Relaxed) >= SWEEP_LOG_MAX {
        return;
    }
    let labels: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n.text.as_deref())
        .filter(|t| !t.trim().is_empty())
        .take(40)
        .collect();
    crate::diag_log::log(
        "pause_sweep",
        &format!(
            "nodes={} tabs={tabs} rails={rails} labels={labels:?}",
            nodes.len()
        ),
    );
}

#[inline]
unsafe fn engine_fwui_set_visible(base: usize, obj: u64, visible: bool) {
    let rva = RVA_FWUI_SET_VISIBLE.load(Ordering::Acquire);
    if rva == 0 || (obj as usize) < MIN_USER_ADDR {
        return;
    }
    if read_u8_safe(obj as usize + 0x154) == Some(u8::from(visible)) {
        return;
    }
    type SetVisFn = unsafe extern "C" fn(*mut u8, u8);
    // SAFETY: AOB-verified `fwuiObject::SetVisible`, invoked on the UI thread.
    let f: SetVisFn = unsafe { std::mem::transmute(base + rva) };
    unsafe { f(obj as *mut u8, u8::from(visible)) };
}

#[inline]
unsafe fn engine_fwui_set_enabled(base: usize, obj: u64, enabled: bool) {
    let rva = RVA_FWUI_SET_ENABLED.load(Ordering::Acquire);
    if rva == 0 || (obj as usize) < MIN_USER_ADDR {
        return;
    }
    if read_u8_safe(obj as usize + 0x153) == Some(u8::from(enabled)) {
        return;
    }
    type SetEnFn = unsafe extern "C" fn(*mut u8, u8);
    // SAFETY: AOB-verified `fwuiObject::SetEnabled`, invoked on the UI thread.
    let f: SetEnFn = unsafe { std::mem::transmute(base + rva) };
    unsafe { f(obj as *mut u8, u8::from(enabled)) };
}

#[inline]
unsafe fn engine_fwui_cast_to_container(base: usize, obj: u64) -> Option<u64> {
    let rva = RVA_FWUI_CAST_TO_CONTAINER.load(Ordering::Acquire);
    let addr = obj as usize;
    if rva == 0 || addr < MIN_USER_ADDR {
        return None;
    }
    // Guard against non-`fwuiObject` or freed pointers whose vtable / virtual cast slot (+0x18)
    // is not a valid code address inside the title image (fixes `title+0x02328ef4` AV).
    let vt = read_u64_safe(addr)? as usize;
    if vt < base || vt.saturating_sub(base) >= 0x1000_0000 {
        return None;
    }
    let cast_fn = read_u64_safe(vt + 0x18)? as usize;
    if cast_fn < base || cast_fn.saturating_sub(base) >= 0x1000_0000 {
        return None;
    }
    type CastFn = unsafe extern "C" fn(*mut u8) -> u64;
    // SAFETY: AOB-verified `fwuiObject::CastToContainer` on a vtable-validated `fwuiObject`.
    let f: CastFn = unsafe { std::mem::transmute(base + rva) };
    let res = unsafe { f(obj as *mut u8) };
    ((res as usize) >= MIN_USER_ADDR).then_some(res)
}

#[inline]
unsafe fn engine_current_tab_get_button(base: usize, ct: u64, idx: u32) -> Option<u64> {
    let rva = RVA_CURRENT_TAB_GET_BUTTON.load(Ordering::Acquire);
    if rva == 0 || (ct as usize) < MIN_USER_ADDR {
        return None;
    }
    let count = read_u32_safe(ct as usize + 0x2c4)?;
    if idx >= count {
        return None;
    }
    let entries = read_u64_safe(ct as usize + 0x2c8).filter(|&p| (p as usize) >= MIN_USER_ADDR)?;
    type GetBtnFn = unsafe extern "C" fn(u32, *const u8, u32) -> u64;
    // SAFETY: AOB-verified `CurrentTab::GetTabButtonAt`, 3-arg ABI `(count, entries, idx)`.
    let f: GetBtnFn = unsafe { std::mem::transmute(base + rva) };
    let res = unsafe { f(count, entries as *const u8, idx) };
    ((res as usize) >= MIN_USER_ADDR).then_some(res)
}

fn read_obj_behaviors(base: usize, obj: usize) -> Vec<(usize, u64)> {
    let mut out = Vec::new();
    let Some(blist) = read_u64_safe(obj + 0x78)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)
    else {
        return out;
    };
    let Some(data) = read_u64_safe(blist)
        .map(|p| p as usize)
        .filter(|&p| p >= MIN_USER_ADDR)
    else {
        return out;
    };
    let count = usize::from(read_u16_safe(blist + 0x08).unwrap_or(0)).min(32);
    for i in 0..count {
        if let Some(beh) = read_u64_safe(data + i * 8)
            .map(|p| p as usize)
            .filter(|&p| p >= MIN_USER_ADDR)
            && let Some(vt) = read_u64_safe(beh)
        {
            out.push((beh, vt.wrapping_sub(base as u64)));
        }
    }
    out
}

fn read_cstr_safe(ptr: usize) -> Option<String> {
    if ptr < MIN_USER_ADDR {
        return None;
    }
    let mut out = Vec::with_capacity(32);
    for i in 0..96 {
        let b = read_u8_safe(ptr + i)?;
        if b == 0 {
            break;
        }
        out.push(b);
    }
    if out.is_empty() {
        return None;
    }
    String::from_utf8(out).ok()
}

/// Reads a UI part's virtual 3840×2160 layout rectangle `[x, y, w, h]` safely from `PART_X/Y/W/H`.
pub(crate) fn read_part_layout_rect(obj_addr: usize) -> Option<[f32; 4]> {
    let w = f32::from_bits(read_u32_safe(obj_addr + PART_W_OFF)?);
    let h = f32::from_bits(read_u32_safe(obj_addr + PART_H_OFF)?);
    let x = f32::from_bits(read_u32_safe(obj_addr + PART_X_OFF)?);
    let y = f32::from_bits(read_u32_safe(obj_addr + PART_Y_OFF)?);
    if x.is_finite()
        && y.is_finite()
        && w.is_finite()
        && h.is_finite()
        && w > 0.0
        && h > 0.0
        && w <= 4096.0
        && h <= 2400.0
    {
        Some([x, y, w, h])
    } else {
        None
    }
}

/// Hides the stock Pause Menu header emblem (`root_addr` and its drawn `PART_NODE` descendants
/// up to depth 4) without collapsing the outer header container's vertical layout box:
/// - `depth == 0` (the outer header slot `rect=[64,56,960,256]`): zeroes `NODE_OPACITY` only,
///   keeping `PART_SHOWN` intact so `Map`/`Settings` stay pinned at `ROW_Y = 448`.
/// - `depth > 0` (the inner stock `VI` emblem sprite child & descendants): zeroes both
///   `PART_SHOWN` (`+0x154`) and `NODE_OPACITY` (`+0xC8 + 0x8F`), matching `settings_tabs::native`.
///
/// Returns how many nodes had opacity or visibility cleared.
pub(crate) fn hide_part_node_tree_opacity(root_addr: usize, part_node_vt: u64) -> usize {
    if root_addr < MIN_USER_ADDR || part_node_vt == 0 {
        return 0;
    }
    let base = TITLE_BASE.load(Ordering::Acquire);
    let mut stack: Vec<(usize, usize)> = vec![(root_addr, 0)];
    let mut visited: Vec<usize> = Vec::with_capacity(16);
    let mut changed = 0usize;
    while let Some((addr, depth)) = stack.pop() {
        if addr < MIN_USER_ADDR || visited.len() >= 64 || visited.contains(&addr) {
            continue;
        }
        visited.push(addr);
        let node_vt = read_u64_safe(addr + PART_NODE_OFF).unwrap_or(0);
        let is_exact_part_node = node_vt == part_node_vt;
        let is_subclass_part_node = depth > 0
            && base != 0
            && (node_vt as usize) >= base
            && (node_vt as usize).saturating_sub(base) < 0x1000_0000;
        if !is_exact_part_node && !is_subclass_part_node {
            continue;
        }
        if let Some([_, y, _, h]) = read_part_layout_rect(addr)
            && (y >= PAUSE_HEADER_BOTTOM_MAX_Y || (y + h) > PAUSE_HEADER_BOTTOM_MAX_Y)
        {
            continue;
        }
        let mut node_changed = false;
        if read_u8_safe(addr + PART_NODE_OPACITY_OFF).is_some_and(|op| op != 0)
            && write_u8_safe(addr + PART_NODE_OPACITY_OFF, 0)
        {
            node_changed = true;
        }
        if depth > 0
            && read_u16_safe(addr + 0x154).is_some_and(|shown| shown != 0)
            && write_u16_safe(addr + 0x154, 0)
        {
            node_changed = true;
        }
        if node_changed {
            changed += 1;
        }
        if depth >= 4 {
            continue;
        }
        let n = read_u32_safe(addr + PART_NODE_CHILD_COUNT_OFF).unwrap_or(0) as usize;
        if n > 0
            && n <= MAX_PART_NODE_CHILDREN
            && let Some(arr) = read_u64_safe(addr + PART_NODE_CHILDREN_OFF)
                .map(|p| p as usize)
                .filter(|&p| p >= MIN_USER_ADDR)
        {
            for i in 0..n {
                if let Some(child) = read_u64_safe(arr + i * 8)
                    .map(|p| p as usize)
                    .filter(|&p| p >= MIN_USER_ADDR)
                {
                    stack.push((child, depth + 1));
                }
            }
        }
    }
    changed
}

fn read_u8_safe(addr: usize) -> Option<u8> {
    if !is_readable_range(addr, 1) {
        return None;
    }
    // SAFETY: verified 1 byte committed & readable.
    Some(unsafe { *(addr as *const u8) })
}

fn read_u16_safe(addr: usize) -> Option<u16> {
    if !is_readable_range(addr, 2) {
        return None;
    }
    // SAFETY: verified 2 bytes committed & readable.
    Some(unsafe { std::ptr::read_unaligned(addr as *const u16) })
}

fn read_u32_safe(addr: usize) -> Option<u32> {
    if !is_readable_range(addr, 4) {
        return None;
    }
    // SAFETY: verified 4 bytes committed & readable.
    Some(unsafe { std::ptr::read_unaligned(addr as *const u32) })
}

fn read_u64_safe(addr: usize) -> Option<u64> {
    if !is_readable_range(addr, 8) {
        return None;
    }
    // SAFETY: verified 8 bytes committed & readable.
    Some(unsafe { std::ptr::read_unaligned(addr as *const u64) })
}

fn write_u8_safe(addr: usize, val: u8) -> bool {
    if !is_writable_range(addr, 1) {
        return false;
    }
    // SAFETY: verified 1 byte committed & writable.
    unsafe {
        *(addr as *mut u8) = val;
    }
    true
}

fn write_u16_safe(addr: usize, val: u16) -> bool {
    if !is_writable_range(addr, 2) {
        return false;
    }
    // SAFETY: verified 2 bytes committed & writable.
    unsafe {
        std::ptr::write_unaligned(addr as *mut u16, val);
    }
    true
}

fn write_u32_safe(addr: usize, val: u32) -> bool {
    if !is_writable_range(addr, 4) {
        return false;
    }
    // SAFETY: verified 4 bytes committed & writable.
    unsafe {
        std::ptr::write_unaligned(addr as *mut u32, val);
    }
    true
}

#[cfg(test)]
mod top_bar_tests {
    use super::*;

    fn node(ptr: u64, parent: u64, name_hash: u32) -> FwuiNodeSnapshot {
        FwuiNodeSnapshot {
            ptr,
            parent,
            vt_rva: 0x100,
            name_hash,
            text: None,
            behaviors: vec![],
            horiz_tab_buttons: vec![],
        }
    }

    #[test]
    fn hides_story_tabs_and_glyphs_but_keeps_map() {
        let vt = PauseUiVtables {
            fwui_text: 1,
            map_ui_obj: 2,
            pause_map_ui_obj: 3,
            current_tab: 4,
            filter_focus: 5,
            fwui_list: 6,
        };
        let nodes = vec![
            node(0x10, 0, 1),
            node(0x20, 0x10, 0xd2a7_c3ca),
            node(0x30, 0x10, 0xd156_a1b4),
            node(0x40, 0x10, 0xa31a_ca91),
            node(0x50, 0x10, 0xe3d2_ac98),
            node(0x60, 0x10, TOP_BAR_LB_HASH),
            node(0x70, 0x10, 0xa5ba_02cd),
            node(0x80, 0x10, TOP_BAR_RB_HASH),
            node(0x90, 0x10, 0x1897_91ba),
        ];
        let plan = plan_pause_scene_hides(0x10, &nodes, vt, true, true);
        assert_eq!(
            plan.tab_targets,
            vec![0x20, 0x40, 0x50, 0x60, 0x70, 0x80, 0x90]
        );
        assert!(plan.rail_targets.is_empty());
        let off = plan_pause_scene_hides(0x10, &nodes, vt, false, true);
        assert!(!off.tab_targets.contains(&0x20));
    }

    #[test]
    fn hides_stock_pause_logo_node_without_touching_map_or_settings_nodes() {
        let vt = PauseUiVtables {
            fwui_text: 1,
            map_ui_obj: 2,
            pause_map_ui_obj: 3,
            current_tab: 4,
            filter_focus: 5,
            fwui_list: 6,
        };
        let nodes = vec![
            node(0x100, 0, rage_joaat("pause_root")),
            // Header container holding the stock logo + a text fallback logo.
            node(0x200, 0x100, rage_joaat("header")),
            node(0x210, 0x200, rage_joaat("game_logo")),
            FwuiNodeSnapshot {
                ptr: 0x220,
                parent: 0x200,
                vt_rva: vt.fwui_text,
                name_hash: 0x1234_5678,
                text: Some("TITLE_LOGO".to_owned()),
                behaviors: vec![],
                horiz_tab_buttons: vec![],
            },
            // Stock emblem outline node matched strictly via precomputed JOAAT hash.
            node(0x230, 0x200, 0x48E3_F311),
            // Interactive menu list container holding MAP & SETTINGS — must NEVER be touched!
            FwuiNodeSnapshot {
                ptr: 0x300,
                parent: 0x100,
                vt_rva: 0x100,
                name_hash: rage_joaat("pause_logo"), // adversarial colliding hash on interactive list!
                text: None,
                behaviors: vec![(vt.fwui_list, None)],
                horiz_tab_buttons: vec![],
            },
            FwuiNodeSnapshot {
                ptr: 0x310,
                parent: 0x300,
                vt_rva: vt.fwui_text,
                name_hash: rage_joaat("logo"), // adversarial colliding hash on MAP label!
                text: Some("MAP".to_owned()),
                behaviors: vec![],
                horiz_tab_buttons: vec![],
            },
            FwuiNodeSnapshot {
                ptr: 0x320,
                parent: 0x300,
                vt_rva: vt.fwui_text,
                name_hash: rage_joaat("title_logo"), // adversarial colliding hash on SETTINGS label!
                text: Some("SETTINGS".to_owned()),
                behaviors: vec![],
                horiz_tab_buttons: vec![],
            },
        ];

        let plan = plan_pause_scene_hides_with_logo(0x100, &nodes, vt, false, false, true);
        assert_eq!(plan.logo_targets, vec![0x210, 0x220, 0x230]);
        assert!(!plan.logo_targets.contains(&0x100));
        assert!(!plan.logo_targets.contains(&0x200));
        assert!(!plan.logo_targets.contains(&0x300));
        assert!(!plan.logo_targets.contains(&0x310));
        assert!(!plan.logo_targets.contains(&0x320));

        // Opt-out (`hide_logo = false`) leaves logo nodes completely untouched.
        let opt_out = plan_pause_scene_hides_with_logo(0x100, &nodes, vt, false, false, false);
        assert!(opt_out.logo_targets.is_empty());
    }

    #[test]
    fn hides_unnamed_pause_header_logo_by_geometry_without_touching_sidebar_or_rows() {
        let vt = PauseUiVtables {
            fwui_text: 1,
            map_ui_obj: 2,
            pause_map_ui_obj: 3,
            current_tab: 4,
            filter_focus: 5,
            fwui_list: 6,
        };
        let pause_id = |hi: u32| (u64::from(hi) << 32) | u64::from(PAUSE_FIRST_SCREEN_HASH);
        let nodes = vec![
            node(0x100, 0, 0),     // root
            node(0x200, 0x100, 0), // full-height translucent left sidebar
            node(0x210, 0x200, 0), // unnamed stock VI emblem node (zero/unknown name_hash!)
            node(0x220, 0x200, 0), // Map entry row
            node(0x230, 0x200, 0), // Settings entry row
            node(0x240, 0x100, 0), // Bottom-right SELECT/BACK prompt
        ];
        let metas = vec![
            FwuiNodeMeta {
                ptr: 0x100,
                data_id: pause_id(0x1111_0001),
                layout_rect: Some([0.0, 0.0, 3840.0, 2160.0]),
                has_part_node: true,
            },
            FwuiNodeMeta {
                ptr: 0x200,
                data_id: pause_id(0x1111_0002),
                layout_rect: Some([0.0, 0.0, 1088.0, 2160.0]),
                has_part_node: true,
            },
            FwuiNodeMeta {
                ptr: 0x210,
                data_id: pause_id(0x1111_0003),
                // Exact measured stock VI emblem bounds from 4K capture!
                layout_rect: Some([66.0, 92.0, 245.0, 183.0]),
                has_part_node: true,
            },
            FwuiNodeMeta {
                ptr: 0x220,
                data_id: 0xe60b_1b93_770f_1a11,
                layout_rect: Some([64.0, 448.0, 960.0, 96.0]),
                has_part_node: true,
            },
            FwuiNodeMeta {
                ptr: 0x230,
                data_id: 0xc9f2_196a_770f_1a11,
                layout_rect: Some([64.0, 592.0, 960.0, 96.0]),
                has_part_node: true,
            },
            FwuiNodeMeta {
                ptr: 0x240,
                data_id: pause_id(0x1111_0006),
                layout_rect: Some([3200.0, 2000.0, 400.0, 80.0]),
                has_part_node: true,
            },
        ];

        let plan =
            plan_pause_scene_hides_with_logo_meta(0x100, &nodes, &metas, vt, false, false, true);
        assert_eq!(plan.logo_targets, vec![0x210]);
        // Must NEVER touch root, translucent sidebar backdrop, Map, Settings, or prompts!
        assert!(!plan.logo_targets.contains(&0x100));
        assert!(!plan.logo_targets.contains(&0x200));
        assert!(!plan.logo_targets.contains(&0x220));
        assert!(!plan.logo_targets.contains(&0x230));
        assert!(!plan.logo_targets.contains(&0x240));

        // Non-pause scenes (e.g. HUD scene lacking `0x770f_1a11`) must NEVER match by geometry!
        let hud_metas: Vec<FwuiNodeMeta> = metas
            .iter()
            .map(|m| FwuiNodeMeta {
                data_id: 0xDEAD_BEEF_0000_1234,
                ..*m
            })
            .collect();
        let hud_plan = plan_pause_scene_hides_with_logo_meta(
            0x100, &nodes, &hud_metas, vt, false, false, true,
        );
        assert!(hud_plan.logo_targets.is_empty());
    }

    #[test]
    fn pause_logo_opt_out_and_slot_gating_behave_cleanly() {
        assert!(!pause_logo_opt_out_from_values(None, None));
        assert!(!pause_logo_opt_out_from_values(Some("0"), Some("1")));
        assert!(pause_logo_opt_out_from_values(Some("1"), None));
        assert!(pause_logo_opt_out_from_values(None, Some("0")));

        // Slot state starts inactive after deactivate(), activates on pause-open, clears on close.
        deactivate();
        assert!(!is_pause_logo_slot_active());
        assert!(pause_logo_slot_rect(1920, 1080).is_none());

        sync_pause_logo_slot(true);
        if !pause_logo_opt_out() {
            assert!(is_pause_logo_slot_active());
            assert!(pause_logo_slot_rect(1920, 1080).is_some());
        }

        // Deactivate (SP / detach) always clears logo slot cleanly.
        deactivate();
        assert!(!is_pause_logo_slot_active());
        assert!(pause_logo_slot_rect(1920, 1080).is_none());
    }

    #[test]
    fn compute_pause_logo_slot_rect_scales_across_1080p_1440p_4k_and_ultrawide() {
        assert!(compute_pause_logo_slot_rect(0, 0).is_none());
        assert!(compute_pause_logo_slot_rect(200, 150).is_none());

        // 16:9 standard resolutions: 1080p, 1440p, 4K.
        let r1080 = compute_pause_logo_slot_rect(1920, 1080).expect("1080p");
        let r1440 = compute_pause_logo_slot_rect(2560, 1440).expect("1440p");
        let r4k = compute_pause_logo_slot_rect(3840, 2160).expect("4K");

        assert!((r1080.x - 32.0).abs() < 0.01);
        assert!((r1080.y - 29.0).abs() < 0.01);
        assert!((r1080.width - 135.0).abs() < 0.01);
        assert!((r1080.height - 126.0).abs() < 0.01);
        assert!((r1080.scale - 1.0).abs() < 0.001);
        // Sits cleanly above first pause entry row (`ROW_Y = 448` in 4K = `224` in 1080p).
        assert!(r1080.y + r1080.height < 224.0);

        // 1440p is exactly 4/3 of 1080p.
        assert!((r1440.width / r1080.width - (4.0 / 3.0)).abs() < 0.001);
        assert!((r1440.height / r1080.height - (4.0 / 3.0)).abs() < 0.001);
        assert!(r1440.y + r1440.height < 448.0 * (1440.0 / 2160.0));

        // 4K is exactly 2x 1080p.
        assert!((r4k.x - 64.0).abs() < 0.01);
        assert!((r4k.y - 58.0).abs() < 0.01);
        assert!((r4k.width - 270.0).abs() < 0.01);
        assert!((r4k.height - 252.0).abs() < 0.01);
        assert!((r4k.scale - 2.0).abs() < 0.001);
        assert!(r4k.y + r4k.height < 448.0);

        // 21:9 ultrawide (2560x1080 and 3440x1440): letter-boxed horizontally to 16:9!
        let uw1080 = compute_pause_logo_slot_rect(2560, 1080).expect("2560x1080");
        assert!((uw1080.x - (320.0 + 32.0)).abs() < 0.01);
        assert!((uw1080.y - 29.0).abs() < 0.01);
        assert!((uw1080.width - 135.0).abs() < 0.01);
        assert!((uw1080.height - 126.0).abs() < 0.01);

        let uw1440 = compute_pause_logo_slot_rect(3440, 1440).expect("3440x1440");
        let expected_ox = (3440.0 - 2560.0) * 0.5;
        assert!((uw1440.x - (expected_ox + r1440.x)).abs() < 0.05);
        assert!((uw1440.y - r1440.y).abs() < 0.05);
        assert!(uw1440.x + uw1440.width < 3440.0);
    }
}

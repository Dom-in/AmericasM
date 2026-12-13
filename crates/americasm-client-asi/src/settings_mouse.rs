//! The mouse on the game's settings screen (pause menu > Settings): a click on a tab opens it, a
//! click on a row puts the selection there, a click on a row's `<` or `>` changes its value, a
//! click on the row already selected picks it (Enter: a button, a key bind), the wheel moves the
//! selection, a right click goes back.
//!
//! The screen knows only the pad, so the mouse becomes pad presses, worked out from what the
//! screen shows, read on its UI thread ([`capture`]):
//!
//! - the tabs: the tab strip's headers (their rectangles, scrolled with the strip) and the tab
//!   that is open (the screen's tab index); LB and RB step through them;
//! - the rows: the row list's children, each a section header, a row or the gap before a
//!   section ([`kind_of`]). The list keeps only the children near its view, and a row can be
//!   taller than another (a label on two lines), so which item a child shows is learned as the
//!   page is shown ([`Learned`]): from the top of the page, then child by child as the list
//!   scrolls. Up and down move the selection (the screen's focus index, among the rows the page
//!   shows), left and right change a value;
//! - a row's counter ("1 / 4 < >"): its `<` and `>`.
//!
//! The screen is laid out for 3840 x 2160 and scaled to the window like the pause menu
//! ([`crate::pause_mouse::to_layout`]). Part and model layouts as [`crate::settings_tabs`] reads
//! them (build b99f876b), measured in game:
//!
//! | where | what |
//! |---|---|
//! | part + 0x70 | its parent part |
//! | part + 0x118, 0x11c | width, height |
//! | part + 0x120, 0x124 | x, y (in its list: before the list's scroll) |
//! | part + 0xc8 + 0xa0, 0xa8 | children: count, array |
//! | list + 0x190, 0x194 | the list's scroll, x and y |
//! | screen + 0x1b6c | the open tab's index |
//! | screen + 0x1b70 | the selected row's index among the rows the page shows |
//!
//! A click does nothing when what it is on is not known for sure. `AMERICASM_SETTINGS_MOUSE=0`
//! turns this off.

use std::sync::Mutex;
use std::time::Instant;

use crate::pause_mouse::Pointer;

/// Pad buttons (GameInput's gamepad state).
pub const BTN_A: u32 = 0x0004;
pub const BTN_B: u32 = 0x0008;
pub const BTN_UP: u32 = 0x0040;
pub const BTN_DOWN: u32 = 0x0080;
pub const BTN_LEFT: u32 = 0x0100;
pub const BTN_RIGHT: u32 = 0x0200;
pub const BTN_LB: u32 = 0x0400;
pub const BTN_RB: u32 = 0x0800;

/// A rectangle in layout pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn valid(&self) -> bool {
        [self.x, self.y, self.w, self.h]
            .iter()
            .all(|v| v.is_finite())
            && self.w > 0.0
            && self.h > 0.0
    }
}

/// What a child of the row list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Header,
    Row,
    /// The space before a section (every section but the first).
    Gap,
}

/// A child's kind by its height (layout pixels; measured: gaps 64, headers 128, rows 136.6 and
/// 214 for a label on two lines).
pub fn kind_of(h: f32) -> Kind {
    if h < 100.0 {
        Kind::Gap
    } else if h < 132.0 {
        Kind::Header
    } else {
        Kind::Row
    }
}

/// How far two layout values may be apart and still count as the same.
const SLACK: f32 = 3.0;
/// Minimum valid height of a list item (layout pixels; smallest real item is a 64 px gap).
const MIN_ITEM_H: f32 = 16.0;
/// More items than a page here has.
const MAX_ITEMS: usize = 512;
/// Maximum taps emitted for a single click (matches `pad_input::TapQueue` capacity).
const MAX_TAPS: usize = 64;
/// Radius around exact window centre (client pixels) treated as a game-warped initial cursor.
const CENTER_EPS: f32 = 2.0;

/// The row list's items (y and height in the list), learned as the page is shown: the first
/// children seen at the top of the page are its first items, and each child seen next to a known
/// one is the item next to it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Learned {
    page: Option<(usize, Vec<usize>)>,
    items: Vec<(f32, f32)>,
}

impl Learned {
    /// Items known so far.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// One look at the list: `page` names the page shown (a new one starts over), `kids` are the
    /// list's children (in its coordinates, any order; some may be hidden, anywhere), the list
    /// starts at `top` and is scrolled by `scroll`. Returns, per child, its item index when known.
    pub fn update(
        &mut self,
        page: (usize, Vec<usize>),
        kids: &[Rect],
        top: f32,
        scroll: f32,
    ) -> Vec<Option<usize>> {
        if self.page.as_ref() != Some(&page) {
            *self = Self {
                page: Some(page),
                items: Vec::new(),
            };
        }
        let near = |a: f32, b: f32| (a - b).abs() <= SLACK;
        // The first item starts the list, seen while the list is at its top.
        let end = match self.items.last() {
            Some(&(y, h)) => Some(y + h),
            None => (near(scroll, 0.0)).then_some(top),
        };
        // Each next item starts where the one before ends.
        if let Some(mut end) = end {
            while let Some(r) = kids
                .iter()
                .find(|r| r.valid() && r.h >= MIN_ITEM_H && near(r.y, end) && r.y + r.h > end + SLACK)
            {
                if self.items.len() >= MAX_ITEMS {
                    break;
                }
                self.items.push((r.y, r.h));
                end = r.y + r.h;
            }
        }
        kids.iter()
            .map(|r| {
                self.items
                    .iter()
                    .position(|&(y, h)| r.valid() && near(y, r.y) && near(h, r.h))
            })
            .collect()
    }

    /// The kind of item `idx`, and how many rows come before it.
    pub fn row_of(&self, idx: usize) -> Option<(Kind, usize)> {
        let &(_, h) = self.items.get(idx)?;
        let before = self.items[..idx]
            .iter()
            .filter(|&&(_, h)| kind_of(h) == Kind::Row)
            .count();
        Some((kind_of(h), before))
    }
}

/// A child of the row list as captured: its rectangle and its counter's `<` and `>` (in the
/// list's coordinates, like the child), and the row it shows (among the rows the page shows).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Kid {
    pub rect: Rect,
    pub arrows: Option<(Rect, Rect)>,
    pub row: Option<usize>,
}

/// What the settings screen shows, as the mouse needs it (layout pixels).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    /// The tab headers, as drawn, in order.
    pub tabs: Vec<Rect>,
    /// The open tab.
    pub tab: usize,
    /// The row list's scroll, and the part of the screen it shows.
    pub scroll: f32,
    pub clip: Rect,
    pub kids: Vec<Kid>,
    /// How many rows the page has (the model's: more than it shows when some are hidden).
    pub rows: usize,
    /// The selected row, among the rows the page shows.
    pub focus: Option<usize>,
    /// For the log: rows per section, items learned, tab strip candidates.
    pub note: String,
}

/// What a click is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Tab(usize),
    /// A row (among the rows the page shows); `Some(false)` its `<`, `Some(true)` its `>`.
    Row {
        row: usize,
        arrow: Option<bool>,
    },
}

impl View {
    /// What the layout point (`x`, `y`) is on.
    pub fn hit(&self, x: f32, y: f32) -> Option<Target> {
        if let Some(i) = self.tabs.iter().position(|r| r.contains(x, y)) {
            return Some(Target::Tab(i));
        }
        if !self.clip.contains(x, y) {
            return None;
        }
        let cy = y + self.scroll;
        let kid = self.kids.iter().find(|k| k.rect.contains(x, cy))?;
        let row = kid.row?;
        let arrow = kid.arrows.and_then(|(l, r)| {
            if l.contains(x, cy) {
                Some(false)
            } else if r.contains(x, cy) {
                Some(true)
            } else {
                None
            }
        });
        Some(Target::Row { row, arrow })
    }

    /// The presses that do what a click on `t` asks.
    pub fn taps(&self, t: Target) -> Option<Vec<u32>> {
        match t {
            Target::Tab(i) => {
                if i >= self.tabs.len() || self.tab >= self.tabs.len() {
                    return None;
                }
                let steps = i.abs_diff(self.tab);
                if steps > MAX_TAPS {
                    return None;
                }
                Some(if i >= self.tab {
                    vec![BTN_RB; steps]
                } else {
                    vec![BTN_LB; steps]
                })
            }
            Target::Row { row, arrow } => {
                let focus = self.focus?;
                if row >= self.rows || focus >= self.rows {
                    return None;
                }
                let steps = row.abs_diff(focus);
                let extra = usize::from(arrow.is_some() || row == focus);
                if steps + extra > MAX_TAPS {
                    return None;
                }
                let mut v = if row >= focus {
                    vec![BTN_DOWN; steps]
                } else {
                    vec![BTN_UP; steps]
                };
                match arrow {
                    Some(false) => v.push(BTN_LEFT),
                    Some(true) => v.push(BTN_RIGHT),
                    None if row == focus => v.push(BTN_A),
                    None => {}
                }
                Some(v)
            }
        }
    }
}

fn pointer_valid(m: &Pointer) -> bool {
    [m.x, m.y, m.w, m.h].iter().all(|v| v.is_finite()) && m.w > 0.0 && m.h > 0.0
}

fn pointer_in_client(m: &Pointer) -> bool {
    m.x >= 0.0 && m.y >= 0.0 && m.x < m.w && m.y < m.h
}

fn pointer_at_center(m: &Pointer) -> bool {
    (m.x - m.w * 0.5).abs() <= CENTER_EPS && (m.y - m.h * 0.5).abs() <= CENTER_EPS
}

/// Turns the mouse into presses while the settings screen is up.
#[derive(Debug, Default)]
pub struct SettingsMouse {
    up: bool,
    prev_left: bool,
    prev_right: bool,
    /// True once the cursor has been observed away from exact window centre while Settings is up
    /// (guards against the game/host warping the cursor to centre on screen open).
    saw_non_center: bool,
}

impl SettingsMouse {
    /// One pad reading: the screen (`None` when it is not up), the pointer (`None` when the mouse
    /// is not ours), wheel notches (away from the player positive), whether our earlier presses
    /// are all done. Returns what to log and the presses.
    pub fn step(
        &mut self,
        view: Option<&View>,
        mouse: Option<Pointer>,
        wheel: i32,
        idle: bool,
    ) -> Option<(String, Vec<u32>)> {
        let Some(view) = view else {
            *self = Self::default();
            return None;
        };
        let Some(m) = mouse.filter(pointer_valid) else {
            // Focus lost or overlay took input: do not fire a click when focus returns with a
            // button held or the cursor re-centred.
            *self = Self::default();
            return None;
        };
        if !pointer_at_center(&m) {
            self.saw_non_center = true;
        }
        let (left, right) = (m.left && !self.prev_left, m.right && !self.prev_right);
        self.prev_left = m.left;
        self.prev_right = m.right;
        if !self.up {
            // A button held as the screen opened is not a click on it.
            self.up = true;
            return None;
        }
        if !idle {
            return None;
        }
        if right && pointer_in_client(&m) {
            return Some(("right click: back".into(), vec![BTN_B]));
        }
        if wheel != 0 {
            let n = wheel.unsigned_abs().min(8) as usize;
            let b = if wheel > 0 { BTN_UP } else { BTN_DOWN };
            return Some((format!("wheel {wheel:+}"), vec![b; n]));
        }
        if !left || !pointer_in_client(&m) {
            return None;
        }
        if !self.saw_non_center && pointer_at_center(&m) {
            return Some((
                "click ignored: cursor at window centre before moving".into(),
                Vec::new(),
            ));
        }
        let (x, y) = crate::pause_mouse::to_layout(m.x, m.y, m.w, m.h)?;
        let what = view.hit(x, y);
        let taps = what.and_then(|t| view.taps(t)).unwrap_or_default();
        Some((
            format!(
                "click at {x:.0},{y:.0} on {what:?} (tab {}, focus {:?}; {})",
                view.tab, view.focus, view.note
            ),
            taps,
        ))
    }
}

/// The screen as last captured, and when.
static VIEW: Mutex<Option<(Instant, View)>> = Mutex::new(None);
/// How long a capture counts as the screen being up (ms).
const FRESH_MS: u128 = 250;
/// Captures at most this often (ms).
const EVERY_MS: u128 = 30;

/// The screen, when it is up (captured in the last [`FRESH_MS`]).
pub fn current() -> Option<View> {
    if !enabled() {
        return None;
    }
    let g = VIEW.lock().ok()?;
    let (at, v) = g.as_ref()?;
    (at.elapsed().as_millis() < FRESH_MS).then(|| v.clone())
}

/// Whether the screen is up, as [`current`] but without the copy.
pub fn is_up() -> bool {
    enabled()
        && VIEW
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref()
                    .map(|(at, _)| at.elapsed().as_millis() < FRESH_MS)
            })
            .unwrap_or(false)
}

/// Whether settings-screen mouse support is enabled given `AMERICASM_SETTINGS_MOUSE` and
/// `AMERICASM_PAUSE_MOUSE`. An explicit `AMERICASM_SETTINGS_MOUSE=1/0` always wins; otherwise
/// `AMERICASM_PAUSE_MOUSE=0` disables settings mouse too for consistent troubleshooting.
pub fn enabled_from_env(settings_env: Option<&str>, pause_env: Option<&str>) -> bool {
    match settings_env.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => pause_env.map(str::trim) != Some("0"),
    }
}

fn enabled() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        enabled_from_env(
            std::env::var("AMERICASM_SETTINGS_MOUSE").ok().as_deref(),
            std::env::var("AMERICASM_PAUSE_MOUSE").ok().as_deref(),
        )
    })
}

/// Clears cached screen and UI part state (e.g. on detach).
pub fn reset() {
    if let Ok(mut g) = VIEW.lock() {
        *g = None;
    }
    if let Ok(mut p) = PARTS.lock() {
        p.screen = 0;
        p.list = 0;
        p.strip = 0;
        p.learned = Learned::default();
        p.at = None;
    }
}

const PART_PARENT: usize = 0x70;
const PART_W: usize = 0x118;
const PART_H: usize = 0x11c;
const PART_X: usize = 0x120;
const PART_Y: usize = 0x124;
const PART_SHOWN: usize = 0x154;
const PART_NODE: usize = 0xc8;
const NODE_OPACITY: usize = 0x8f;
const NODE_CHILD_COUNT: usize = 0xa0;
const NODE_CHILDREN: usize = 0xa8;
const LIST_SCROLL_X: usize = 0x190;
const LIST_SCROLL_Y: usize = 0x194;
const SCREEN_TAB: usize = 0x1b6c;
const SCREEN_FOCUS: usize = 0x1b70;
const MODEL: usize = 0x1008;
const MODEL_SECTIONS: usize = 0x21c;
const MODEL_SECTION_ARRAY: usize = 0x220;
const SECTION_SIZE: usize = 0x20;
const SECTION_COUNT: usize = 4;
/// More children than a list here has: not one of these.
const MAX_KIDS: u32 = 96;
const MAX_SECTIONS: usize = 32;
/// The tab headers are parts this tall about this far down the screen (layout pixels).
const TAB_Y: (f32, f32) = (120.0, 200.0);
const TAB_H: (f32, f32) = (50.0, 100.0);
/// The arrows of a counter are squares of about this side.
const ARROW_SIDE: f32 = 64.0;
const MIN_VALID_PTR: usize = 0x10000;

fn read<T: Copy>(at: usize) -> Option<T> {
    (at >= MIN_VALID_PTR && crate::discovery::is_readable_range(at, std::mem::size_of::<T>()))
        // SAFETY: readable, as just checked.
        .then(|| unsafe { (at as *const T).read_unaligned() })
}

fn read_at<T: Copy>(base: usize, offset: usize) -> Option<T> {
    if base < MIN_VALID_PTR {
        return None;
    }
    read(base.checked_add(offset)?)
}

fn rect(part: usize) -> Rect {
    let f = |o: usize| read_at::<f32>(part, o).unwrap_or(f32::NAN);
    Rect {
        x: f(PART_X),
        y: f(PART_Y),
        w: f(PART_W),
        h: f(PART_H),
    }
}

/// True when a UI part has been explicitly hidden (`PART_SHOWN == 0 && NODE_OPACITY == 0`, as
/// `settings_tabs::native::on_part` hides counter arrows on the Key Binds tab).
fn is_part_hidden(part: usize) -> bool {
    let shown = read_at::<u16>(part, PART_SHOWN);
    let opacity = read_at::<u8>(part, PART_NODE + NODE_OPACITY);
    matches!((shown, opacity), (Some(0), Some(0)))
}

fn parent(part: usize) -> Option<usize> {
    read_at::<usize>(part, PART_PARENT).filter(|&x| x >= MIN_VALID_PTR)
}

fn children(part: usize) -> Vec<usize> {
    let Some(node) = (part >= MIN_VALID_PTR)
        .then(|| part.checked_add(PART_NODE))
        .flatten()
    else {
        return Vec::new();
    };
    let (Some(n), Some(at)) = (
        read_at::<u32>(node, NODE_CHILD_COUNT),
        read_at::<usize>(node, NODE_CHILDREN),
    ) else {
        return Vec::new();
    };
    if n == 0 || n > MAX_KIDS || at < MIN_VALID_PTR {
        return Vec::new();
    }
    (0..n as usize)
        .filter_map(|i| i.checked_mul(8).and_then(|off| read_at::<usize>(at, off)))
        .filter(|&c| c >= MIN_VALID_PTR)
        .collect()
}

/// A row child's counter's `<` and `>`: the counter part among its children (or theirs), its
/// two visible square children.
fn arrows(kid: usize, counter_vt: usize) -> Option<(Rect, Rect)> {
    let mut level = children(kid);
    for _ in 0..3 {
        if let Some(&c) = level
            .iter()
            .find(|&&c| read::<usize>(c) == Some(counter_vt))
        {
            if is_part_hidden(c) {
                return None;
            }
            let mut sq: Vec<Rect> = children(c)
                .into_iter()
                .filter(|&child| !is_part_hidden(child))
                .map(rect)
                .filter(|r| {
                    r.valid() && (r.w - ARROW_SIDE).abs() < 8.0 && (r.h - ARROW_SIDE).abs() < 8.0
                })
                .collect();
            if sq.len() != 2 {
                return None;
            }
            sq.sort_by(|a, b| a.x.total_cmp(&b.x));
            return Some((sq[0], sq[1]));
        }
        level = level.iter().flat_map(|&c| children(c)).collect();
        if level.len() > 64 {
            return None;
        }
    }
    None
}

/// Captured between calls (the row list and the tab strip are seen through different parts).
struct Parts {
    screen: usize,
    list: usize,
    /// The tab strip: the parent of the parts that hold the tab headers.
    strip: usize,
    learned: Learned,
    at: Option<Instant>,
}

static PARTS: Mutex<Parts> = Mutex::new(Parts {
    screen: 0,
    list: 0,
    strip: 0,
    learned: Learned {
        page: None,
        items: Vec::new(),
    },
    at: None,
});

/// A part of the settings screen is being called (on its UI thread): notes the row list and the
/// tab strip, and every [`EVERY_MS`] reads the screen into [`current`]. `screen` is the screen's
/// instance; `list_vt` and `counter_vt` the row list's and the counters' vtables; `hide_arrows`
/// suppresses counter arrow hitboxes (e.g. on the Key Binds tab where counters are hidden).
///
/// # Safety
/// On the game's UI thread, with a part of the settings screen the game is calling.
pub unsafe fn capture(
    part: usize,
    screen: usize,
    list_vt: usize,
    counter_vt: usize,
    hide_arrows: bool,
) {
    if !enabled() || part < MIN_VALID_PTR || screen < MIN_VALID_PTR {
        return;
    }
    let Ok(mut p) = PARTS.try_lock() else { return };
    if p.screen != screen || p.at.is_some_and(|t| t.elapsed().as_millis() >= FRESH_MS) {
        p.screen = screen;
        p.list = 0;
        p.strip = 0;
        p.learned = Learned::default();
    }
    if let Some(up) = parent(part) {
        if read::<usize>(up) == Some(list_vt) {
            p.list = up;
        } else if p.strip != parent(up).unwrap_or(0) && is_tab(part) {
            // A tab header: in a part of its own, in the tab strip, with the other headers.
            if let Some(strip) = parent(up).filter(|&s| tab_heads(s).len() >= 3) {
                p.strip = strip;
            }
        }
    }
    if p.at.is_some_and(|t| t.elapsed().as_millis() < EVERY_MS) {
        return;
    }
    p.at = Some(Instant::now());
    let view = read_view(&mut p, screen, list_vt, counter_vt, hide_arrows);
    if let Ok(mut g) = VIEW.lock() {
        *g = Some((Instant::now(), view));
    }
}

/// Whether a part is a tab header: as tall as one, as far down the screen.
fn is_tab(part: usize) -> bool {
    let r = rect(part);
    r.valid() && (TAB_Y.0..TAB_Y.1).contains(&r.y) && (TAB_H.0..TAB_H.1).contains(&r.h)
}

/// The tab headers in a tab strip (each in a part of its own).
fn tab_heads(strip: usize) -> Vec<Rect> {
    children(strip)
        .into_iter()
        .filter_map(|c| children(c).first().copied())
        .filter(|&h| is_tab(h))
        .map(rect)
        .collect()
}

/// Reads the screen: model, tab, the row list and the tab strip (when seen).
fn read_view(
    p: &mut Parts,
    screen: usize,
    list_vt: usize,
    counter_vt: usize,
    hide_arrows: bool,
) -> View {
    let mut v = View {
        tab: read_at::<u32>(screen, SCREEN_TAB).unwrap_or(u32::MAX) as usize,
        ..View::default()
    };
    let Some(model) = screen.checked_add(MODEL) else {
        return v;
    };
    let n = read_at::<u32>(model, MODEL_SECTIONS).unwrap_or(0) as usize;
    let array = read_at::<usize>(model, MODEL_SECTION_ARRAY).unwrap_or(0);
    let mut sections = Vec::new();
    if array >= MIN_VALID_PTR && n <= MAX_SECTIONS {
        for s in 0..n {
            let Some(sec) = s
                .checked_mul(SECTION_SIZE)
                .and_then(|off| array.checked_add(off))
            else {
                break;
            };
            let count = read_at::<u32>(sec, SECTION_COUNT).unwrap_or(0) as usize;
            if count > MAX_ITEMS {
                sections.clear();
                v.rows = 0;
                break;
            }
            sections.push(count);
            v.rows = v.rows.saturating_add(count).min(MAX_ITEMS);
        }
    }
    v.focus = read_at::<u32>(screen, SCREEN_FOCUS)
        .map(|f| f as usize)
        .filter(|&f| f < v.rows);
    if p.list >= MIN_VALID_PTR {
        if read::<usize>(p.list) != Some(list_vt) {
            p.list = 0;
        } else {
            let lr = rect(p.list);
            let scroll = read_at::<f32>(p.list, LIST_SCROLL_Y).unwrap_or(f32::NAN);
            let clip = parent(p.list).map(rect).unwrap_or_default();
            if lr.valid() && scroll.is_finite() && clip.valid() {
                v.scroll = scroll;
                v.clip = clip;
                let parts = children(p.list);
                let rects: Vec<Rect> = parts.iter().map(|&k| rect(k)).collect();
                let items =
                    p.learned
                        .update((v.tab, sections.clone()), &rects, lr.y + scroll, scroll);
                v.kids = parts
                    .iter()
                    .zip(&rects)
                    .zip(&items)
                    .map(|((&k, &r), &it)| Kid {
                        rect: r,
                        arrows: (!hide_arrows)
                            .then(|| arrows(k, counter_vt))
                            .flatten(),
                        row: it
                            .and_then(|i| p.learned.row_of(i))
                            .and_then(|(kind, before)| (kind == Kind::Row).then_some(before)),
                    })
                    .collect();
            }
        }
    }
    let mut tab_dx = 0.0;
    // The tab strip: its headers, scrolled with it, as much of each as it shows.
    if p.strip >= MIN_VALID_PTR {
        let mut heads = tab_heads(p.strip);
        if heads.len() < 3 {
            p.strip = 0;
        } else {
            heads.sort_by(|a, b| a.x.total_cmp(&b.x));
            let dx = read_at::<f32>(p.strip, LIST_SCROLL_X)
                .filter(|f| f.is_finite() && f.abs() < 4000.0)
                .unwrap_or(0.0);
            // The strip shows from where its first header starts, as wide as its view.
            let view = parent(p.strip).map(rect).map_or(0.0, |r| r.w);
            if view.is_finite() && view > 0.0 {
                let left = heads[0].x;
                v.tabs = heads
                    .into_iter()
                    .map(|mut r| {
                        r.x -= dx;
                        let (l, rr) = (r.x.max(left), (r.x + r.w).min(left + view));
                        r.x = l;
                        r.w = (rr - l).max(0.0);
                        r
                    })
                    .collect();
            }
            tab_dx = dx;
        }
    }
    v.note = format!(
        "sections {sections:?}, rows {}, items learned {}, kids {}, scroll {:.0}, tab scroll {:.0}, tabs {:?}",
        v.rows,
        p.learned.len(),
        v.kids.len(),
        v.scroll,
        tab_dx,
        v.tabs
            .iter()
            .map(|r| (r.x as i32, r.w as i32))
            .collect::<Vec<_>>()
    );
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(y: f32, h: f32) -> Rect {
        Rect {
            x: 64.0,
            y,
            w: 1874.0,
            h,
        }
    }

    /// A page: a header, a row, a gap, a header, a tall row, then 10 rows.
    fn items() -> Vec<Rect> {
        let mut y = 348.0;
        let mut out = Vec::new();
        for h in [128.0, 136.6, 64.0, 128.0, 214.0]
            .into_iter()
            .chain(std::iter::repeat_n(136.6, 10))
        {
            out.push(r(y, h));
            y += h;
        }
        out
    }

    fn page() -> (usize, Vec<usize>) {
        (0, vec![2, 11])
    }

    #[test]
    fn kinds_by_height() {
        assert_eq!(kind_of(64.0), Kind::Gap);
        assert_eq!(kind_of(128.0), Kind::Header);
        assert_eq!(kind_of(136.6), Kind::Row);
        assert_eq!(kind_of(214.0), Kind::Row);
    }

    #[test]
    fn items_are_learned_from_the_top_then_as_the_list_scrolls() {
        let all = items();
        let mut l = Learned::default();
        // Not at the top: nothing is known.
        assert_eq!(l.update(page(), &all[3..8], 348.0, 300.0), vec![None; 5]);
        assert!(l.is_empty());
        // At the top, in any order.
        let mut kids = all[..8].to_vec();
        kids.swap(0, 7);
        let m = l.update(page(), &kids, 348.0, 0.0);
        assert_eq!(m[0], Some(7));
        assert_eq!(m[7], Some(0));
        assert_eq!(l.len(), 8);
        // Scrolled: an overlapping window extends what is known.
        let m = l.update(page(), &all[5..15], 348.0, 600.0);
        assert_eq!(m[0], Some(5));
        assert_eq!(m[9], Some(14));
        assert_eq!(l.len(), 15);
        // Item 4 is the tall row, the second row of the page.
        assert_eq!(l.row_of(4), Some((Kind::Row, 1)));
        assert_eq!(l.row_of(3), Some((Kind::Header, 1)));
        assert_eq!(l.row_of(14), Some((Kind::Row, 11)));
        // Another page starts over.
        let m = l.update((1, vec![2, 11]), &all[5..9], 348.0, 600.0);
        assert_eq!(m, vec![None; 4]);
        assert!(l.is_empty());
    }

    #[test]
    fn children_out_of_line_are_not_learned() {
        let all = items();
        // A hidden child somewhere else, another over a row: neither is an item.
        let mut kids = all[..6].to_vec();
        kids.push(r(5000.0, 136.6));
        kids.push(r(all[2].y + 10.0, 136.6));
        let mut l = Learned::default();
        let m = l.update(page(), &kids, 348.0, 0.0);
        assert_eq!(l.len(), 6);
        assert_eq!(
            &m[..6],
            &[Some(0), Some(1), Some(2), Some(3), Some(4), Some(5)]
        );
        assert_eq!(&m[6..], &[None, None]);
        // A gap in what is shown: learning stops there, and goes on once the gap is seen.
        let mut kids = all[..10].to_vec();
        kids.remove(7);
        l.update(page(), &kids, 348.0, 0.0);
        assert_eq!(l.len(), 7);
        let m = l.update(page(), &all[5..12], 348.0, 600.0);
        assert_eq!(l.len(), 12);
        assert_eq!(m[0], Some(5));
    }

    fn view() -> View {
        let all = items();
        let mut l = Learned::default();
        let ids = l.update(page(), &all, 348.0, 0.0);
        let kids = all
            .iter()
            .zip(ids)
            .map(|(&rect, id)| Kid {
                rect,
                arrows: (rect.h > 130.0).then_some((
                    Rect {
                        x: 1762.0,
                        y: rect.y + 36.0,
                        w: 64.0,
                        h: 64.0,
                    },
                    Rect {
                        x: 1842.0,
                        y: rect.y + 36.0,
                        w: 64.0,
                        h: 64.0,
                    },
                )),
                row: id
                    .and_then(|i| l.row_of(i))
                    .and_then(|(k, b)| (k == Kind::Row).then_some(b)),
            })
            .collect();
        // The first section has a row the page hides (model row 1).
        View {
            tabs: (0..9)
                .map(|i| Rect {
                    x: 160.0 + 200.0 * i as f32,
                    y: 152.0,
                    w: 190.0,
                    h: 72.0,
                })
                .collect(),
            tab: 2,
            scroll: 0.0,
            clip: Rect {
                x: 64.0,
                y: 348.0,
                w: 1874.0,
                h: 1327.3,
            },
            kids,
            rows: 12,
            focus: Some(0),
            note: String::new(),
        }
    }

    #[test]
    fn a_click_on_a_tab_steps_there() {
        let v = view();
        assert_eq!(v.hit(170.0, 180.0), Some(Target::Tab(0)));
        assert_eq!(v.taps(Target::Tab(0)), Some(vec![BTN_LB, BTN_LB]));
        assert_eq!(v.taps(Target::Tab(5)), Some(vec![BTN_RB; 3]));
    }

    #[test]
    fn a_click_on_a_row_moves_there_and_its_arrows_change_it() {
        let mut v = view();
        // The tall row (shown row 1) starts at 348 + 128 + 136.6 + 64 + 128.
        let y = 348.0 + 128.0 + 136.6 + 64.0 + 128.0 + 100.0;
        let tall = Target::Row {
            row: 1,
            arrow: None,
        };
        assert_eq!(v.hit(400.0, y), Some(tall));
        assert_eq!(v.taps(tall), Some(vec![BTN_DOWN]));
        assert_eq!(
            v.hit(1870.0, y - 64.0),
            Some(Target::Row {
                row: 1,
                arrow: Some(true)
            })
        );
        // The focus on the tall row: a click on it picks it.
        v.focus = Some(1);
        assert_eq!(v.taps(tall), Some(vec![BTN_A]));
        assert_eq!(
            v.taps(Target::Row {
                row: 0,
                arrow: Some(false)
            }),
            Some(vec![BTN_UP, BTN_LEFT])
        );
        // A row the page does not have: nothing.
        assert_eq!(
            v.taps(Target::Row {
                row: 12,
                arrow: None
            }),
            None
        );
        // Scrolled down by 100: the same row is 100 higher on the screen.
        v.focus = Some(0);
        v.scroll = 100.0;
        assert_eq!(v.hit(400.0, y - 100.0), Some(tall));
        // Above the list's view: nothing.
        assert_eq!(v.hit(400.0, 300.0), None);
    }

    #[test]
    fn clicks_wheel_and_right_button() {
        let v = view();
        let at = |lx: f32, ly: f32, left: bool, right: bool| {
            Some(Pointer {
                x: lx / 2.0,
                y: ly / 2.0,
                w: 1920.0,
                h: 1080.0,
                left,
                right,
            })
        };
        let mut m = SettingsMouse::default();
        // Opening with the button held: no click.
        assert_eq!(
            m.step(Some(&v), at(170.0, 180.0, true, false), 0, true),
            None
        );
        assert_eq!(
            m.step(Some(&v), at(170.0, 180.0, true, false), 0, true),
            None
        );
        assert_eq!(
            m.step(Some(&v), at(170.0, 180.0, false, false), 0, true),
            None
        );
        let (_, taps) = m
            .step(Some(&v), at(170.0, 180.0, true, false), 0, true)
            .unwrap();
        assert_eq!(taps, vec![BTN_LB, BTN_LB]);
        // Busy: nothing.
        assert_eq!(
            m.step(Some(&v), at(170.0, 180.0, false, true), 0, false),
            None
        );
        let (_, taps) = m
            .step(Some(&v), at(170.0, 180.0, false, false), -2, true)
            .unwrap();
        assert_eq!(taps, vec![BTN_DOWN, BTN_DOWN]);
        let (_, taps) = m
            .step(Some(&v), at(170.0, 180.0, false, true), 0, true)
            .unwrap();
        assert_eq!(taps, vec![BTN_B]);
        // A click on nothing: logged, nothing pressed.
        let (_, taps) = m
            .step(Some(&v), at(3000.0, 2000.0, true, false), 0, true)
            .unwrap();
        assert!(taps.is_empty());
        // Closed: forgets.
        assert_eq!(m.step(None, at(170.0, 180.0, true, false), 0, true), None);
        assert_eq!(
            m.step(Some(&v), at(170.0, 180.0, true, false), 0, true),
            None
        );
    }

    #[test]
    fn non_4k_and_non_16_9_resolutions_hit_tabs_rows_and_arrows() {
        let v = view();
        let row1_y = 348.0 + 128.0 + 136.6 + 64.0 + 128.0 + 50.0;
        let resolutions = [
            (1280.0f32, 720.0f32),  // 720p
            (1920.0, 1080.0),       // 1080p
            (2560.0, 1440.0),       // 1440p
            (3840.0, 2160.0),       // 4K
            (3440.0, 1440.0),       // 21:9 ultrawide (pillarboxed)
            (1024.0, 768.0),        // 4:3 (letterboxed)
        ];
        for (w, h) in resolutions {
            let scale = (w / 3840.0).min(h / 2160.0);
            let ox = (w - 3840.0 * scale) / 2.0;
            let oy = (h - 2160.0 * scale) / 2.0;
            let px = |lx: f32, ly: f32, left: bool| {
                Some(Pointer {
                    x: ox + lx * scale,
                    y: oy + ly * scale,
                    w,
                    h,
                    left,
                    right: false,
                })
            };
            let mut m = SettingsMouse::default();
            // Arm off-center.
            assert_eq!(m.step(Some(&v), px(170.0, 180.0, false), 0, true), None);
            // Click tab 0.
            let (_, taps) = m
                .step(Some(&v), px(170.0, 180.0, true), 0, true)
                .unwrap_or_else(|| panic!("tab hit failed at {w}x{h}"));
            assert_eq!(taps, vec![BTN_LB, BTN_LB], "tab at {w}x{h}");
            // Release, then click right arrow of row 1.
            assert_eq!(m.step(Some(&v), px(1870.0, row1_y, false), 0, true), None);
            let (_, taps) = m
                .step(Some(&v), px(1870.0, row1_y, true), 0, true)
                .unwrap_or_else(|| panic!("arrow hit failed at {w}x{h}"));
            assert_eq!(taps, vec![BTN_DOWN, BTN_RIGHT], "arrow at {w}x{h}");
        }
        // Clicking inside ultrawide left pillarbox bar hits nothing.
        let mut m = SettingsMouse::default();
        let bar = |left: bool| {
            Some(Pointer {
                x: 20.0,
                y: 500.0,
                w: 3440.0,
                h: 1440.0,
                left,
                right: false,
            })
        };
        assert_eq!(m.step(Some(&v), bar(false), 0, true), None);
        let (_, taps) = m.step(Some(&v), bar(true), 0, true).unwrap();
        assert!(taps.is_empty());
    }

    #[test]
    fn first_click_at_window_centre_is_ignored_until_cursor_moves() {
        let v = view();
        let centre = |left: bool, right: bool| {
            Some(Pointer {
                x: 960.0,
                y: 540.0,
                w: 1920.0,
                h: 1080.0,
                left,
                right,
            })
        };
        let mut m = SettingsMouse::default();
        // Screen opens with cursor warped to window centre (layout 1920, 1080 -> row 2).
        assert_eq!(m.step(Some(&v), centre(false, false), 0, true), None);
        // Clicking at exact centre before moving the mouse produces no pad taps.
        let (msg, taps) = m.step(Some(&v), centre(true, false), 0, true).unwrap();
        assert!(taps.is_empty(), "expected no taps at centre, got {taps:?}");
        assert!(msg.contains("window centre"));
        // Position-independent right-click and wheel still work at centre.
        let (_, taps) = m.step(Some(&v), centre(false, true), 0, true).unwrap();
        assert_eq!(taps, vec![BTN_B]);
        let (_, taps) = m.step(Some(&v), centre(false, false), -1, true).unwrap();
        assert_eq!(taps, vec![BTN_DOWN]);
        // Once the cursor moves away from centre and returns, clicking at centre hits row 2.
        assert_eq!(
            m.step(
                Some(&v),
                Some(Pointer {
                    x: 400.0,
                    y: 400.0,
                    w: 1920.0,
                    h: 1080.0,
                    left: false,
                    right: false,
                }),
                0,
                true,
            ),
            None
        );
        let (_, taps) = m.step(Some(&v), centre(true, false), 0, true).unwrap();
        assert_eq!(taps, vec![BTN_DOWN; 2]);
    }

    #[test]
    fn focus_loss_out_of_client_and_nan_pointers_are_safe() {
        let v = view();
        let mut m = SettingsMouse::default();
        let ok_pt = |left: bool, right: bool| {
            Some(Pointer {
                x: 85.0,
                y: 90.0,
                w: 1920.0,
                h: 1080.0,
                left,
                right,
            })
        };
        assert_eq!(m.step(Some(&v), ok_pt(false, false), 0, true), None);
        // Focus lost (e.g. F8 console / Key Binds key capture): resets state.
        assert_eq!(m.step(Some(&v), None, 0, true), None);
        // Returning with LMB held does NOT fire a click.
        assert_eq!(m.step(Some(&v), ok_pt(true, false), 0, true), None);
        assert_eq!(m.step(Some(&v), ok_pt(false, false), 0, true), None);
        // Clicking title bar (y < 0) ignores both left and right click.
        let title_bar = |left: bool, right: bool| {
            Some(Pointer {
                x: 200.0,
                y: -15.0,
                w: 1920.0,
                h: 1080.0,
                left,
                right,
            })
        };
        assert_eq!(m.step(Some(&v), title_bar(true, false), 0, true), None);
        assert_eq!(m.step(Some(&v), title_bar(false, true), 0, true), None);
        // NaN / zero dimensions never panic or emit taps.
        assert_eq!(
            m.step(
                Some(&v),
                Some(Pointer {
                    x: f32::NAN,
                    y: 100.0,
                    w: 1920.0,
                    h: 1080.0,
                    left: true,
                    right: false,
                }),
                0,
                true,
            ),
            None
        );
    }

    #[test]
    fn corrupt_tab_huge_rows_and_tiny_children_are_bounded() {
        let mut v = view();
        // Corrupt SCREEN_TAB (u32::MAX) must never OOM-allocate.
        v.tab = u32::MAX as usize;
        assert_eq!(v.taps(Target::Tab(0)), None);
        // Out-of-bounds tab target returns None.
        v.tab = 0;
        assert_eq!(v.taps(Target::Tab(99)), None);
        // Huge row jump above TapQueue capacity returns None instead of truncating trailing A.
        v.rows = 200;
        v.focus = Some(0);
        assert_eq!(
            v.taps(Target::Row {
                row: 100,
                arrow: Some(true)
            }),
            None
        );
        // Degenerate zero/tiny height child does not infinite-loop in Learned::update.
        let mut l = Learned::default();
        let kids = vec![r(348.0, 0.5), r(348.0, 128.0), r(476.0, 136.6)];
        let ids = l.update(page(), &kids, 348.0, 0.0);
        assert_eq!(l.len(), 2);
        assert_eq!(ids, vec![None, Some(0), Some(1)]);
    }

    #[test]
    fn key_binds_hidden_arrows_and_env_override() {
        // When arrows are hidden (Key Binds tab), clicking the right side of a row selects/picks
        // the row and never emits Left/Right counter taps.
        let mut v = view();
        for kid in &mut v.kids {
            kid.arrows = None;
        }
        v.focus = Some(1);
        let y = 348.0 + 128.0 + 136.6 + 64.0 + 128.0 + 50.0;
        let hit = v.hit(1870.0, y);
        assert_eq!(
            hit,
            Some(Target::Row {
                row: 1,
                arrow: None
            })
        );
        assert_eq!(v.taps(hit.unwrap()), Some(vec![BTN_A]));

        assert!(enabled_from_env(None, None));
        assert!(enabled_from_env(Some("1"), None));
        assert!(!enabled_from_env(Some("0"), None));
        assert!(!enabled_from_env(Some(" 0 "), None));
        assert!(!enabled_from_env(None, Some("0")));
        assert!(enabled_from_env(Some("1"), Some("0")));
    }
}

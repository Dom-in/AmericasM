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
/// More items than a page here has.
const MAX_ITEMS: usize = 512;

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
            while let Some(r) = kids.iter().find(|r| r.valid() && near(r.y, end)) {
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
            Target::Tab(i) => Some(if i >= self.tab {
                vec![BTN_RB; i - self.tab]
            } else {
                vec![BTN_LB; self.tab - i]
            }),
            Target::Row { row, arrow } => {
                let focus = self.focus?;
                if row >= self.rows {
                    return None;
                }
                let mut v = if row >= focus {
                    vec![BTN_DOWN; row - focus]
                } else {
                    vec![BTN_UP; focus - row]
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

/// Turns the mouse into presses while the settings screen is up.
#[derive(Debug, Default)]
pub struct SettingsMouse {
    up: bool,
    prev_left: bool,
    prev_right: bool,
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
        let m = mouse?;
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
        if right {
            return Some(("right click: back".into(), vec![BTN_B]));
        }
        if wheel != 0 {
            let n = wheel.unsigned_abs().min(8) as usize;
            let b = if wheel > 0 { BTN_UP } else { BTN_DOWN };
            return Some((format!("wheel {wheel:+}"), vec![b; n]));
        }
        if !left {
            return None;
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

fn enabled() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("AMERICASM_SETTINGS_MOUSE").as_deref() != Ok("0"))
}

const PART_PARENT: usize = 0x70;
const PART_W: usize = 0x118;
const PART_H: usize = 0x11c;
const PART_X: usize = 0x120;
const PART_Y: usize = 0x124;
const PART_NODE: usize = 0xc8;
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

fn read<T: Copy>(at: usize) -> Option<T> {
    crate::discovery::is_readable_range(at, std::mem::size_of::<T>())
        // SAFETY: readable, as just checked.
        .then(|| unsafe { (at as *const T).read_unaligned() })
}

fn rect(part: usize) -> Rect {
    let f = |o: usize| read::<f32>(part + o).unwrap_or(f32::NAN);
    Rect {
        x: f(PART_X),
        y: f(PART_Y),
        w: f(PART_W),
        h: f(PART_H),
    }
}

fn parent(part: usize) -> Option<usize> {
    read::<usize>(part + PART_PARENT).filter(|&x| x >= 0x10000)
}

fn children(part: usize) -> Vec<usize> {
    let node = part + PART_NODE;
    let (Some(n), Some(at)) = (
        read::<u32>(node + NODE_CHILD_COUNT),
        read::<usize>(node + NODE_CHILDREN),
    ) else {
        return Vec::new();
    };
    if n == 0 || n > MAX_KIDS || at < 0x10000 {
        return Vec::new();
    }
    (0..n as usize)
        .filter_map(|i| read::<usize>(at + i * 8))
        .filter(|&c| c >= 0x10000)
        .collect()
}

/// A row child's counter's `<` and `>`: the counter part among its children (or theirs), its
/// two square children.
fn arrows(kid: usize, counter_vt: usize) -> Option<(Rect, Rect)> {
    let mut level = children(kid);
    for _ in 0..3 {
        if let Some(&c) = level
            .iter()
            .find(|&&c| read::<usize>(c) == Some(counter_vt))
        {
            let mut sq: Vec<Rect> = children(c)
                .into_iter()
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
    list: usize,
    /// The tab strip: the parent of the parts that hold the tab headers.
    strip: usize,
    learned: Learned,
    at: Option<Instant>,
}

static PARTS: Mutex<Parts> = Mutex::new(Parts {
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
/// instance; `list_vt` and `counter_vt` the row list's and the counters' vtables.
///
/// # Safety
/// On the game's UI thread, with a part of the settings screen the game is calling.
pub unsafe fn capture(part: usize, screen: usize, list_vt: usize, counter_vt: usize) {
    if !enabled() {
        return;
    }
    let Ok(mut p) = PARTS.try_lock() else { return };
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
    let view = read_view(&mut p, screen, counter_vt);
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
fn read_view(p: &mut Parts, screen: usize, counter_vt: usize) -> View {
    let mut v = View {
        tab: read::<u32>(screen + SCREEN_TAB).unwrap_or(0) as usize,
        ..View::default()
    };
    let model = screen + MODEL;
    let n = read::<u32>(model + MODEL_SECTIONS).unwrap_or(0) as usize;
    let array = read::<usize>(model + MODEL_SECTION_ARRAY).unwrap_or(0);
    let mut sections = Vec::new();
    if array >= 0x10000 && n <= MAX_SECTIONS {
        for s in 0..n {
            let sec = array + s * SECTION_SIZE;
            let count = read::<u32>(sec + SECTION_COUNT).unwrap_or(0) as usize;
            sections.push(count);
            v.rows += count;
        }
    }
    v.focus = read::<u32>(screen + SCREEN_FOCUS)
        .map(|f| f as usize)
        .filter(|&f| f < v.rows);
    if p.list >= 0x10000 {
        let lr = rect(p.list);
        let scroll = read::<f32>(p.list + LIST_SCROLL_Y).unwrap_or(f32::NAN);
        let clip = parent(p.list).map(rect).unwrap_or_default();
        if lr.valid() && scroll.is_finite() && clip.valid() {
            v.scroll = scroll;
            v.clip = clip;
            let parts = children(p.list);
            let rects: Vec<Rect> = parts.iter().map(|&k| rect(k)).collect();
            let items = p
                .learned
                .update((v.tab, sections.clone()), &rects, lr.y + scroll, scroll);
            v.kids = parts
                .iter()
                .zip(&rects)
                .zip(&items)
                .map(|((&k, &r), &it)| Kid {
                    rect: r,
                    arrows: arrows(k, counter_vt),
                    row: it
                        .and_then(|i| p.learned.row_of(i))
                        .and_then(|(kind, before)| (kind == Kind::Row).then_some(before)),
                })
                .collect();
        }
    }
    let mut tab_dx = 0.0;
    // The tab strip: its headers, scrolled with it, as much of each as it shows.
    if p.strip >= 0x10000 {
        let mut heads = tab_heads(p.strip);
        heads.sort_by(|a, b| a.x.total_cmp(&b.x));
        let dx = read::<f32>(p.strip + LIST_SCROLL_X)
            .filter(|f| f.is_finite() && f.abs() < 4000.0)
            .unwrap_or(0.0);
        // The strip shows from where its first header starts, as wide as its view.
        let view = parent(p.strip).map(rect).map_or(0.0, |r| r.w);
        if heads.len() >= 3 && view.is_finite() && view > 0.0 {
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
}

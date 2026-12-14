//! Immediate-mode 2D drawing for client scripts (`DrawText`, `DrawRect`, `World3dToScreen2d`
//! and the text commands around them).
//!
//! A script draws for one frame at a time: every `EndTextCommandDisplayText` / `DrawRect` call
//! made during a script tick adds a [`DrawItem`] to that tick's list, and the client shows the
//! list until the next tick replaces it. Coordinates are normalized to the screen (`0..1`, `x`
//! right, `y` down).

use std::collections::HashMap;
use std::sync::Arc;

/// Items one resource may draw in one frame; more are dropped.
pub const MAX_DRAW_ITEMS_PER_RESOURCE: usize = 2000;
/// Items all resources together may draw in one frame.
pub const MAX_DRAW_ITEMS_PER_FRAME: usize = 8000;
/// Bytes of one drawn text (after its components are put in); longer text is cut.
pub const MAX_DRAW_TEXT_BYTES: usize = 1024;
/// Components (`AddTextComponent*`) one text command keeps; more are ignored.
pub const MAX_TEXT_COMPONENTS: usize = 32;
/// Lines (`~n~`) one drawn text keeps.
pub const MAX_TEXT_LINES: usize = 16;
/// `World3dToScreen2d` results a resource remembers per tick for anchoring 3D text (see
/// [`ProjectionMemo`]).
pub const MAX_PROJECTIONS_PER_TICK: usize = 256;
/// The screen size reported when the client does not know it yet.
pub const DEFAULT_SCREEN: (u32, u32) = (1920, 1080);

/// Height of one em of text at text scale `1.0`, in screen heights. The overlay's fonts are not
/// the game's, so this approximates GTA's (a scale `0.35` line is about 23 px at 1080p).
pub const TEXT_EM_PER_SCALE: f32 = 0.06;
/// Line height at text scale `1.0`, in screen heights (`GetTextScaleHeight`).
pub const TEXT_LINE_PER_SCALE: f32 = 0.07;
/// Average advance of a character, in ems (for `EndTextCommandGetWidth`).
pub const AVG_CHAR_EMS: f32 = 0.5;

/// Where a text sits against its `x`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Justify {
    /// Starts at `x` (the default).
    #[default]
    Left,
    /// Centred on `x` (`SetTextCentre(true)`).
    Centre,
    /// Ends at the wrap end (`SetTextRightJustify(true)`).
    Right,
}

/// The text state the next drawn text uses (`SetTextFont`, `SetTextScale`, ...). It goes back to
/// [`TextStyle::default`] after each `EndTextCommandDisplayText`, as in GTA.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Font id (0 Chalet London, 1 House Script, 2 monospace, 4 Chalet Comprime,
    /// 7 Pricedown); the client maps it to one of its own fonts.
    pub font: i32,
    pub scale: f32,
    pub colour: [u8; 4],
    pub justify: Justify,
    /// `SetTextWrap(start, end)`, normalized.
    pub wrap: (f32, f32),
    pub outline: bool,
    pub shadow: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font: 0,
            scale: 0.35,
            colour: [255, 255, 255, 255],
            justify: Justify::Left,
            wrap: (0.0, 1.0),
            outline: false,
            shadow: false,
        }
    }
}

impl TextStyle {
    /// `SetTextScale(scale, size)`: GTA uses `size`; `scale` stands in when `size` is not
    /// positive. Clamped to `0.05..=5`.
    pub fn set_scale(&mut self, scale: f64, size: f64) {
        let v = if size.is_finite() && size > 0.0 {
            size
        } else {
            scale
        };
        if v.is_finite() && v > 0.0 {
            self.scale = (v as f32).clamp(0.05, 5.0);
        }
    }

    /// `SetTextCentre(on)`.
    pub fn set_centre(&mut self, on: bool) {
        if on {
            self.justify = Justify::Centre;
        } else if self.justify == Justify::Centre {
            self.justify = Justify::Left;
        }
    }

    /// `SetTextRightJustify(on)`.
    pub fn set_right(&mut self, on: bool) {
        if on {
            self.justify = Justify::Right;
        } else if self.justify == Justify::Right {
            self.justify = Justify::Left;
        }
    }

    /// `SetTextJustification(kind)`: 0 centre, 1 left, 2 right.
    pub fn set_justification(&mut self, kind: i64) {
        self.justify = match kind {
            0 => Justify::Centre,
            2 => Justify::Right,
            _ => Justify::Left,
        };
    }

    /// `SetTextWrap(start, end)`, normalized; ignored unless `start < end`.
    pub fn set_wrap(&mut self, start: f64, end: f64) {
        if start.is_finite() && end.is_finite() && start < end {
            self.wrap = (start.clamp(-1.0, 2.0) as f32, end.clamp(-1.0, 2.0) as f32);
        }
    }

    /// One em of this style, in screen heights.
    pub fn em(&self) -> f32 {
        self.scale * TEXT_EM_PER_SCALE
    }
}

/// A colour byte from a script number (clamped to `0..=255`; not a number reads `default`).
pub fn colour_byte(v: Option<f64>, default: u8) -> u8 {
    match v {
        Some(n) if n.is_finite() => n.round().clamp(0.0, 255.0) as u8,
        _ => default,
    }
}

/// A run of text in one colour.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextSpan {
    pub text: String,
    pub colour: [u8; 4],
}

/// The colour of a `~x~` colour code (`None`: not a colour code). `~s~` is the text's own
/// colour, given as `base`.
pub fn colour_code(code: &str, base: [u8; 4]) -> Option<[u8; 4]> {
    let rgb = match code {
        "r" => [224, 50, 50],
        "g" => [114, 204, 114],
        "b" => [93, 182, 229],
        "y" => [240, 200, 80],
        "p" => [132, 102, 226],
        "o" => [234, 142, 80],
        "c" => [139, 139, 139],
        "m" => [100, 100, 100],
        "u" => [0, 0, 0],
        "w" => [240, 240, 240],
        "s" => [base[0], base[1], base[2]],
        _ => return None,
    };
    Some([rgb[0], rgb[1], rgb[2], base[3]])
}

/// Splits `text` into lines of coloured spans: `~r~ ~g~ ~b~ ~y~ ~p~ ~o~ ~c~ ~m~ ~u~ ~w~`
/// change the colour, `~s~` goes back to `base`, `~n~` (or a newline) starts a line, and any
/// other `~code~` (`~h~`, `~INPUT_CONTEXT~`, `~a~`, ...) is left out. A `~` without a closing
/// one stays as it is. At most [`MAX_TEXT_LINES`] lines; empty spans are dropped.
pub fn parse_colour_codes(text: &str, base: [u8; 4]) -> Vec<Vec<TextSpan>> {
    let mut lines: Vec<Vec<TextSpan>> = vec![Vec::new()];
    let mut colour = base;
    let mut run = String::new();
    fn flush(lines: &mut [Vec<TextSpan>], run: &mut String, colour: [u8; 4]) {
        if run.is_empty() {
            return;
        }
        let line = lines.last_mut().expect("at least one line");
        match line.last_mut() {
            Some(last) if last.colour == colour => last.text.push_str(run),
            _ => line.push(TextSpan {
                text: run.clone(),
                colour,
            }),
        }
        run.clear();
    }
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        if ch == '~' {
            let after = &rest[1..];
            let close = after
                .char_indices()
                .take(40)
                .find(|&(_, c)| c == '~' || c == '\n')
                .filter(|&(i, c)| {
                    c == '~'
                        && after[..i]
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                })
                .map(|(i, _)| i);
            if let Some(i) = close {
                let code = &after[..i];
                rest = &after[i + 1..];
                if code == "n" {
                    flush(&mut lines, &mut run, colour);
                    if lines.len() >= MAX_TEXT_LINES {
                        break;
                    }
                    lines.push(Vec::new());
                } else if let Some(c) = colour_code(code, base) {
                    flush(&mut lines, &mut run, colour);
                    colour = c;
                }
                continue;
            }
        }
        if ch == '\n' {
            flush(&mut lines, &mut run, colour);
            if lines.len() >= MAX_TEXT_LINES {
                break;
            }
            lines.push(Vec::new());
        } else if ch != '\r' {
            run.push(ch);
        }
        rest = &rest[ch.len_utf8()..];
    }
    flush(&mut lines, &mut run, colour);
    while lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    lines
}

/// The text without its colour codes (what [`parse_colour_codes`] would show, lines joined
/// with `\n`).
pub fn strip_colour_codes(text: &str) -> String {
    parse_colour_codes(text, [255; 4])
        .iter()
        .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Cuts `s` to at most `max` bytes on a character boundary.
pub fn truncate_bytes(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

/// Text entries that simply show their components one after another.
pub fn is_plain_entry(entry: &str) -> bool {
    matches!(
        entry.to_ascii_uppercase().as_str(),
        "STRING" | "CELL_EMAIL_BCON" | "THREESTRINGS" | "TWOSTRINGS" | "ESMINDOLLA" | ""
    )
}

/// Puts components into a text entry's template: each `~a~`, `~1~` or `~f~` takes the next
/// component (left out when none is left). With no template the components are joined.
pub fn compose_text(template: Option<&str>, components: &[String]) -> String {
    let Some(template) = template else {
        return truncate_bytes(components.concat(), MAX_DRAW_TEXT_BYTES);
    };
    let mut out = String::with_capacity(template.len());
    let mut next = components.iter();
    let mut rest = template;
    while let Some(pos) = rest.find('~') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let slot = ["~a~", "~1~", "~f~"].iter().find(|s| tail.starts_with(**s));
        if let Some(slot) = slot {
            if let Some(c) = next.next() {
                out.push_str(c);
            }
            rest = &tail[slot.len()..];
        } else {
            out.push('~');
            rest = &tail[1..];
        }
        if out.len() > MAX_DRAW_TEXT_BYTES {
            break;
        }
    }
    out.push_str(rest);
    truncate_bytes(out, MAX_DRAW_TEXT_BYTES)
}

/// `AddTextComponentFloat(value, decimals)` as text (`decimals` clamped to `0..=9`).
pub fn format_float(value: f64, decimals: i64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    format!("{:.*}", decimals.clamp(0, 9) as usize, value)
}

/// One text command (`BeginTextCommandDisplayText` .. `EndTextCommandDisplayText`) and the text
/// state it draws with.
#[derive(Clone, Debug, Default)]
pub struct TextCommand {
    pub style: TextStyle,
    entry: Option<String>,
    components: Vec<String>,
}

impl TextCommand {
    /// `BeginTextCommandDisplayText(entry)` / `SetTextEntry(entry)`: forgets earlier components.
    pub fn begin(&mut self, entry: &str) {
        self.entry = Some(truncate_bytes(entry.to_owned(), 64));
        self.components.clear();
    }

    /// `AddTextComponent*`: one more component (ignored past [`MAX_TEXT_COMPONENTS`]).
    pub fn add(&mut self, component: String) {
        if self.components.len() < MAX_TEXT_COMPONENTS {
            self.components
                .push(truncate_bytes(component, MAX_DRAW_TEXT_BYTES));
        }
    }

    /// The entry the command began with.
    pub fn entry(&self) -> Option<&str> {
        self.entry.as_deref()
    }

    /// The command's text, then forgets the entry and components. `label` gives a named entry's
    /// template (what `AddTextEntry` registered); a plain entry, or a name with no template,
    /// shows its components joined.
    pub fn take_text(&mut self, label: impl FnOnce(&str) -> Option<String>) -> String {
        let entry = self.entry.take().unwrap_or_default();
        let components = std::mem::take(&mut self.components);
        let template = if is_plain_entry(&entry) {
            None
        } else {
            label(&entry)
        };
        compose_text(template.as_deref(), &components)
    }

    /// `EndTextCommandDisplayText`: the style goes back to the default for the next text.
    pub fn reset_style(&mut self) {
        self.style = TextStyle::default();
    }
}

/// An item that follows a world point: drawn at the point's screen position plus `(dx, dy)`.
/// The client projects it again with the live camera each frame it renders, so 3D text does not
/// trail the camera between script ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawAnchor {
    pub world: [f32; 3],
    pub dx: f32,
    pub dy: f32,
}

/// One thing a script drew this frame.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawItem {
    /// Text whose top edge is at `y`; `x` is its start, centre or ignored (right justified) by
    /// its style. `lines` are coloured spans from [`parse_colour_codes`].
    Text {
        x: f32,
        y: f32,
        anchor: Option<DrawAnchor>,
        style: TextStyle,
        lines: Vec<Vec<TextSpan>>,
    },
    /// A filled box centred on `(x, y)`.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        colour: [u8; 4],
        anchor: Option<DrawAnchor>,
    },
}

impl DrawItem {
    pub fn anchor(&self) -> Option<&DrawAnchor> {
        match self {
            Self::Text { anchor, .. } | Self::Rect { anchor, .. } => anchor.as_ref(),
        }
    }
}

/// One frame of script drawing, shared with the overlay.
#[derive(Clone, Debug, Default)]
pub struct DrawFrame {
    pub items: Vec<DrawItem>,
    /// Fingerprint of `items`: the overlay redraws only when it changes.
    pub hash: u64,
    /// Some item follows a world point (the overlay redraws when the camera moves).
    pub anchored: bool,
}

struct Fnv(u64);
impl Fnv {
    fn u32(&mut self, v: u32) {
        for b in v.to_le_bytes() {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn f(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn bytes(&mut self, v: &[u8]) {
        self.u32(v.len() as u32);
        for &b in v {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn anchor(&mut self, a: Option<&DrawAnchor>) {
        match a {
            None => self.u32(0),
            Some(a) => {
                self.u32(1);
                for v in [a.world[0], a.world[1], a.world[2], a.dx, a.dy] {
                    self.f(v);
                }
            }
        }
    }
}

impl DrawFrame {
    pub fn new(items: Vec<DrawItem>) -> Self {
        let mut h = Fnv(0xcbf2_9ce4_8422_2325);
        let mut anchored = false;
        for item in &items {
            anchored |= item.anchor().is_some();
            match item {
                DrawItem::Text {
                    x,
                    y,
                    anchor,
                    style,
                    lines,
                } => {
                    h.u32(1);
                    h.f(*x);
                    h.f(*y);
                    h.anchor(anchor.as_ref());
                    h.u32(style.font as u32);
                    h.f(style.scale);
                    h.bytes(&style.colour);
                    h.u32(style.justify as u32);
                    h.f(style.wrap.0);
                    h.f(style.wrap.1);
                    h.u32(u32::from(style.outline) | u32::from(style.shadow) << 1);
                    h.u32(lines.len() as u32);
                    for line in lines {
                        h.u32(line.len() as u32);
                        for span in line {
                            h.bytes(span.text.as_bytes());
                            h.bytes(&span.colour);
                        }
                    }
                }
                DrawItem::Rect {
                    x,
                    y,
                    w,
                    h: hh,
                    colour,
                    anchor,
                } => {
                    h.u32(2);
                    for v in [*x, *y, *w, *hh] {
                        h.f(v);
                    }
                    h.bytes(colour);
                    h.anchor(anchor.as_ref());
                }
            }
        }
        h.u32(items.len() as u32);
        Self {
            items,
            hash: h.0,
            anchored,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Collects the items all resources draw during one tick, within the caps.
#[derive(Debug, Default)]
pub struct DrawCollector {
    pending: Vec<DrawItem>,
    counts: HashMap<Arc<str>, usize>,
    dropped: u64,
}

impl DrawCollector {
    /// Adds `item` drawn by `resource`; `false` when a cap dropped it.
    pub fn push(&mut self, resource: &Arc<str>, item: DrawItem) -> bool {
        if self.pending.len() >= MAX_DRAW_ITEMS_PER_FRAME {
            self.dropped += 1;
            return false;
        }
        let n = self.counts.entry(Arc::clone(resource)).or_insert(0);
        if *n >= MAX_DRAW_ITEMS_PER_RESOURCE {
            self.dropped += 1;
            return false;
        }
        *n += 1;
        self.pending.push(item);
        true
    }

    /// Items waiting for the next frame.
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Items dropped by the caps since the last [`Self::take_frame`].
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The tick's items as a frame; the next tick starts empty.
    pub fn take_frame(&mut self) -> DrawFrame {
        self.counts.clear();
        self.dropped = 0;
        DrawFrame::new(std::mem::take(&mut self.pending))
    }
}

/// The `World3dToScreen2d` results of one tick, so text a script draws exactly where it
/// projected a world point (the usual `DrawText3D` helper) can follow that point (see
/// [`DrawAnchor`]).
#[derive(Clone, Debug, Default)]
pub struct ProjectionMemo {
    entries: Vec<([f32; 3], f64, f64)>,
}

impl ProjectionMemo {
    /// Remembers that `world` projected to `(sx, sy)` (ignored past
    /// [`MAX_PROJECTIONS_PER_TICK`]).
    pub fn record(&mut self, world: [f32; 3], sx: f64, sy: f64) {
        if self.entries.len() < MAX_PROJECTIONS_PER_TICK {
            self.entries.push((world, sx, sy));
        }
    }

    /// The anchor of an item drawn at `(x, y)`: a projected point with exactly that `x` and a
    /// `y` within 0.1 of it (helpers draw the box a little below the text), the nearest in `y`.
    pub fn anchor_for(&self, x: f64, y: f64) -> Option<DrawAnchor> {
        self.entries
            .iter()
            .filter(|(_, sx, sy)| (sx - x).abs() < 1e-6 && (sy - y).abs() <= 0.1)
            .min_by(|a, b| (a.2 - y).abs().total_cmp(&(b.2 - y).abs()))
            .map(|&(world, sx, sy)| DrawAnchor {
                world,
                dx: (x - sx) as f32,
                dy: (y - sy) as f32,
            })
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// What the client gives client scripts' drawing natives.
pub trait DrawHost: Send + Sync {
    /// Where `world` is on the screen now (normalized, may be outside `0..1`); `None` behind the
    /// camera or with no camera.
    fn world_to_screen(&self, world: [f32; 3]) -> Option<(f32, f32)>;
    /// The game's screen size in pixels.
    fn screen_resolution(&self) -> (u32, u32);
}

/// Whether a normalized point is on the screen.
pub fn on_screen(x: f32, y: f32) -> bool {
    (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)
}

/// `EndTextCommandGetWidth`: the approximate width of `text` in screen widths (average glyph
/// advance; the overlay's fonts are not the game's). Colour codes take no room.
pub fn approx_text_width(text: &str, style: &TextStyle, aspect: f32) -> f32 {
    let widest = strip_colour_codes(text)
        .lines()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0);
    let aspect = if aspect.is_finite() && aspect > 0.1 {
        aspect
    } else {
        16.0 / 9.0
    };
    widest as f32 * AVG_CHAR_EMS * style.em() / aspect
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: [u8; 4] = [255, 255, 255, 200];

    fn span(t: &str, c: [u8; 4]) -> TextSpan {
        TextSpan {
            text: t.to_owned(),
            colour: c,
        }
    }

    #[test]
    fn colour_codes_split_spans_and_lines() {
        let lines = parse_colour_codes("Hi ~r~red~s~ back~n~~g~two", W);
        let red = [224, 50, 50, 200];
        let green = [114, 204, 114, 200];
        assert_eq!(
            lines,
            vec![
                vec![span("Hi ", W), span("red", red), span(" back", W)],
                vec![span("two", green)],
            ]
        );
    }

    #[test]
    fn every_documented_colour_code_is_known() {
        for c in ["r", "g", "b", "y", "p", "o", "c", "m", "u", "w", "s"] {
            assert!(colour_code(c, W).is_some(), "{c}");
        }
        assert_eq!(colour_code("u", W), Some([0, 0, 0, 200]));
        assert_eq!(colour_code("s", W), Some(W));
        assert_eq!(colour_code("h", W), None);
    }

    #[test]
    fn unknown_codes_are_stripped_and_lone_tildes_kept() {
        assert_eq!(
            strip_colour_codes("~h~Bold ~INPUT_CONTEXT~ key"),
            "Bold  key"
        );
        assert_eq!(strip_colour_codes("a ~ b"), "a ~ b");
        assert_eq!(strip_colour_codes("1 ~ 2 ~r~3"), "1 ~ 2 3");
        assert_eq!(strip_colour_codes("tail~"), "tail~");
        assert_eq!(strip_colour_codes("x~n~y\nz"), "x\ny\nz");
        // Same colour twice stays one span.
        assert_eq!(parse_colour_codes("a~w~~w~b", W)[0].len(), 2);
        assert_eq!(parse_colour_codes("", W), vec![Vec::<TextSpan>::new()]);
    }

    #[test]
    fn lines_are_capped() {
        let many = "x~n~".repeat(100);
        assert_eq!(parse_colour_codes(&many, W).len(), MAX_TEXT_LINES);
    }

    #[test]
    fn components_fill_templates() {
        let c = vec!["Bob".to_owned(), "5".to_owned()];
        assert_eq!(compose_text(None, &c), "Bob5");
        assert_eq!(compose_text(Some("Hi ~a~, ~1~ left"), &c), "Hi Bob, 5 left");
        assert_eq!(compose_text(Some("~r~Hi ~a~ ~a~ ~a~"), &c), "~r~Hi Bob 5 ");
        assert_eq!(format_float(1.23456, 2), "1.23");
        assert_eq!(format_float(2.0, -3), "2");
        assert!(compose_text(None, &["é".repeat(2000)]).len() <= MAX_DRAW_TEXT_BYTES);
    }

    #[test]
    fn text_command_uses_labels_only_for_named_entries() {
        let mut cmd = TextCommand::default();
        cmd.begin("STRING");
        cmd.add("plain".into());
        assert_eq!(cmd.take_text(|_| Some("never".into())), "plain");
        cmd.begin("MY_LABEL");
        cmd.add("World".into());
        assert_eq!(
            cmd.take_text(|e| (e == "MY_LABEL").then(|| "Hello ~a~".into())),
            "Hello World"
        );
        cmd.begin("UNKNOWN");
        cmd.add("raw".into());
        assert_eq!(cmd.take_text(|_| None), "raw");
        for i in 0..100 {
            cmd.add(i.to_string());
        }
        assert_eq!(cmd.components.len(), MAX_TEXT_COMPONENTS);
    }

    #[test]
    fn text_state_setters() {
        let mut s = TextStyle::default();
        s.set_scale(0.0, 0.5);
        assert_eq!(s.scale, 0.5);
        s.set_scale(0.4, 0.0);
        assert_eq!(s.scale, 0.4);
        s.set_scale(f64::NAN, -1.0);
        assert_eq!(s.scale, 0.4);
        s.set_scale(100.0, 100.0);
        assert_eq!(s.scale, 5.0);
        s.set_centre(true);
        assert_eq!(s.justify, Justify::Centre);
        s.set_right(false);
        assert_eq!(s.justify, Justify::Centre);
        s.set_right(true);
        assert_eq!(s.justify, Justify::Right);
        s.set_centre(false);
        assert_eq!(s.justify, Justify::Right);
        s.set_justification(1);
        assert_eq!(s.justify, Justify::Left);
        s.set_wrap(0.6, 0.2);
        assert_eq!(s.wrap, (0.0, 1.0));
        s.set_wrap(0.2, 0.6);
        assert_eq!(s.wrap, (0.2, 0.6));
        assert_eq!(colour_byte(Some(300.0), 0), 255);
        assert_eq!(colour_byte(Some(-4.0), 0), 0);
        assert_eq!(colour_byte(None, 7), 7);
        let mut cmd = TextCommand::default();
        cmd.style.outline = true;
        cmd.reset_style();
        assert_eq!(cmd.style, TextStyle::default());
    }

    #[test]
    fn collector_caps_per_resource_and_resets_each_frame() {
        let mut c = DrawCollector::default();
        let a: Arc<str> = Arc::from("a");
        let b: Arc<str> = Arc::from("b");
        let rect = DrawItem::Rect {
            x: 0.5,
            y: 0.5,
            w: 0.1,
            h: 0.1,
            colour: [0, 0, 0, 255],
            anchor: None,
        };
        for _ in 0..MAX_DRAW_ITEMS_PER_RESOURCE {
            assert!(c.push(&a, rect.clone()));
        }
        assert!(!c.push(&a, rect.clone()));
        assert!(c.push(&b, rect.clone()));
        assert_eq!(c.dropped(), 1);
        let frame = c.take_frame();
        assert_eq!(frame.items.len(), MAX_DRAW_ITEMS_PER_RESOURCE + 1);
        assert!(!frame.anchored);
        assert!(c.push(&a, rect.clone()));
        let next = c.take_frame();
        assert_eq!(next.items.len(), 1);
        assert_ne!(frame.hash, next.hash);
        assert_eq!(DrawFrame::new(vec![rect.clone()]).hash, next.hash);
        assert!(c.take_frame().is_empty());
    }

    #[test]
    fn projections_anchor_text_and_boxes_drawn_at_them() {
        let mut m = ProjectionMemo::default();
        m.record([1.0, 2.0, 3.0], 0.25, 0.5);
        m.record([4.0, 5.0, 6.0], 0.75, 0.5);
        let a = m.anchor_for(0.25, 0.5).expect("text at the point");
        assert_eq!(a.world, [1.0, 2.0, 3.0]);
        assert_eq!((a.dx, a.dy), (0.0, 0.0));
        let b = m.anchor_for(0.75, 0.5125).expect("box just below");
        assert_eq!(b.world, [4.0, 5.0, 6.0]);
        assert!((b.dy - 0.0125).abs() < 1e-6);
        assert!(m.anchor_for(0.5, 0.5).is_none());
        assert!(m.anchor_for(0.25, 0.9).is_none());
        let frame = DrawFrame::new(vec![DrawItem::Rect {
            x: 0.25,
            y: 0.5,
            w: 0.1,
            h: 0.1,
            colour: [0; 4],
            anchor: Some(a),
        }]);
        assert!(frame.anchored);
        m.clear();
        assert!(m.anchor_for(0.25, 0.5).is_none());
    }

    #[test]
    fn screen_helpers() {
        assert!(on_screen(0.0, 1.0));
        assert!(!on_screen(-0.01, 0.5));
        assert!(!on_screen(0.5, 1.2));
        let s = TextStyle::default();
        let w = approx_text_width("~r~abcd~s~", &s, 16.0 / 9.0);
        let expect = 4.0 * AVG_CHAR_EMS * 0.35 * TEXT_EM_PER_SCALE / (16.0 / 9.0);
        assert!((w - expect).abs() < 1e-6);
        assert_eq!(approx_text_width("", &s, 1.0), 0.0);
    }
}

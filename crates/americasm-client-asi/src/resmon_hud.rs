//! The resource monitor window (`resmon`): one row per client resource with its script time,
//! memory and streamed files. Samples are collected in Rust, without polling Lua.
//!
//! Script times turn amber at 250 us a frame and red at the script watchdog's budget (480 us).

use std::collections::BTreeMap;

use crate::overlay_ui::{HitRect, OverlayCanvas, OverlayFont, PixelRect};

/// Warning threshold in microseconds per tick (amber band starts at `250 µs`).
pub const RESMON_WARN_US: u32 = 250;

/// Critical threshold in microseconds per tick matching the release watchdog (`480 µs`).
pub const RESMON_CRIT_US: u32 = 480;

/// Fixed sparkline history depth per resource (zero per-tick heap growth).
pub const SPARKLINE_SAMPLES: usize = 48;

/// Most rows the window shows at once; the rest scroll.
pub const MAX_VISIBLE_ROWS: usize = 10;

pub const COL_RESMON_TITLE: [u8; 4] = [0x4F, 0xB3, 0xEE, 0xFF];
const COL_RESMON_BG: [u8; 4] = [0x16, 0x18, 0x1D, 0xD2];
const COL_RESMON_HEADER: [u8; 4] = [0x2A, 0x2E, 0x36, 0xEE];
const COL_RESMON_ROW_ALT: [u8; 4] = [0x24, 0x27, 0x2D, 0xD2];
const COL_RESMON_GRID: [u8; 4] = [0x3A, 0x3E, 0x47, 0xFF];
const COL_RESMON_TEXT: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xFF];
const COL_RESMON_GRAPH: [u8; 4] = [0xC8, 0xCC, 0xD2, 0xFF];
const COL_RESMON_THUMB: [u8; 4] = [0x5A, 0x62, 0x70, 0xFF];
pub const COL_RESMON_GREEN: [u8; 4] = [0x12, 0xE0, 0x12, 0xFF];
pub const COL_RESMON_AMBER: [u8; 4] = [232, 168, 56, 255];
pub const COL_RESMON_RED: [u8; 4] = [0xFF, 0x50, 0x50, 0xFF];

/// Color severity bucket for per-resource CPU timing.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ResmonSeverity {
    /// `< 250 µs/tick` — green.
    Healthy,
    /// `250..480 µs/tick` — amber.
    Warning,
    /// `>= 480 µs/tick` — red.
    Critical,
}

impl ResmonSeverity {
    /// Classifies a microsecond tick reading into green / amber / red severity.
    #[inline]
    pub const fn from_cpu_us(us: u32) -> Self {
        if us >= RESMON_CRIT_US {
            Self::Critical
        } else if us >= RESMON_WARN_US {
            Self::Warning
        } else {
            Self::Healthy
        }
    }

    /// Returns the RGBA8 swatch for this severity level.
    #[inline]
    pub const fn color(self) -> [u8; 4] {
        match self {
            Self::Healthy => COL_RESMON_GREEN,
            Self::Warning => COL_RESMON_AMBER,
            Self::Critical => COL_RESMON_RED,
        }
    }
}

/// Active sort column for the `F8 resmon` HUD.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum ResmonSort {
    Cpu,
    P99,
    Mem,
    Stream,
    #[default]
    Name,
}

impl ResmonSort {
    /// Parses a sort key from `resmon sort <key>`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cpu" | "us" | "time" => Some(Self::Cpu),
            "p99" | "peak" => Some(Self::P99),
            "mem" | "memory" | "ram" | "kib" => Some(Self::Mem),
            "stream" | "streaming" => Some(Self::Stream),
            "name" | "alpha" => Some(Self::Name),
            _ => None,
        }
    }

    /// The sort's name in upper case (`resmon sort` echoes it).
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::P99 => "P99",
            Self::Mem => "MEM",
            Self::Stream => "STREAM",
            Self::Name => "NAME",
        }
    }
}

/// Result of handling an `F8` console command line targeting `resmon`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResmonCommandOutcome {
    /// Human-readable status line to echo in the `F8` console.
    pub message: String,
    /// `true` when the caller should clear rolling peaks/history in [`ResmonCollector`].
    pub reset_collector: bool,
}

/// Persistent toggle & sort state for the `F8 resmon` HUD.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct ResmonState {
    pub visible: bool,
    pub sort: ResmonSort,
}

impl ResmonState {
    /// Parses and applies an `F8` console command line (`resmon 1`, `resmon 0`,
    /// `resmon sort cpu|peak|mem|stream|name`, `resmon reset`, or bare `resmon` toggle).
    ///
    /// Returns `None` if `raw` is not a `resmon` command.
    pub fn apply_command(&mut self, raw: &str) -> Option<ResmonCommandOutcome> {
        let mut parts = raw.split_whitespace();
        let cmd = parts.next()?;
        if !cmd.eq_ignore_ascii_case("resmon") {
            return None;
        }
        let arg1 = parts.next();
        let arg2 = parts.next();
        match arg1.map(|s| s.to_ascii_lowercase()).as_deref() {
            None => {
                self.visible = !self.visible;
                Some(ResmonCommandOutcome {
                    message: format!(
                        "resmon {} (sort={})",
                        if self.visible { "enabled" } else { "disabled" },
                        self.sort.label().to_ascii_lowercase()
                    ),
                    reset_collector: false,
                })
            }
            Some("1" | "on" | "true" | "show") => {
                self.visible = true;
                Some(ResmonCommandOutcome {
                    message: format!(
                        "resmon enabled (sort={})",
                        self.sort.label().to_ascii_lowercase()
                    ),
                    reset_collector: false,
                })
            }
            Some("0" | "off" | "false" | "hide") => {
                self.visible = false;
                Some(ResmonCommandOutcome {
                    message: "resmon disabled".to_owned(),
                    reset_collector: false,
                })
            }
            Some("sort") => {
                if let Some(key) = arg2.and_then(ResmonSort::parse) {
                    self.sort = key;
                    Some(ResmonCommandOutcome {
                        message: format!(
                            "resmon sort set to {}",
                            key.label().to_ascii_lowercase()
                        ),
                        reset_collector: false,
                    })
                } else {
                    Some(ResmonCommandOutcome {
                        message: "usage: resmon sort cpu|peak|mem|stream|name".to_owned(),
                        reset_collector: false,
                    })
                }
            }
            Some("reset" | "clear") => Some(ResmonCommandOutcome {
                message: "resmon history cleared".to_owned(),
                reset_collector: true,
            }),
            Some(_) => Some(ResmonCommandOutcome {
                message: "usage: resmon [1|0|sort cpu|peak|mem|stream|name|reset]".to_owned(),
                reset_collector: false,
            }),
        }
    }
}

/// Fixed-capacity ring buffer of recent tick durations (`µs`) for one resource.
#[derive(Clone, Debug)]
struct ResourceMetricsEntry {
    last_us: u32,
    ema_us: f32,
    peak_us: u32,
    /// Slowest recent frame and streamed bytes, when the caller knows them.
    recent_peak_us: Option<u32>,
    stream_bytes: u64,
    mem_kib: u64,
    ring: [u32; SPARKLINE_SAMPLES],
    write_idx: usize,
    sample_count: usize,
}

impl Default for ResourceMetricsEntry {
    fn default() -> Self {
        Self {
            last_us: 0,
            ema_us: 0.0,
            peak_us: 0,
            recent_peak_us: None,
            stream_bytes: 0,
            mem_kib: 0,
            ring: [0; SPARKLINE_SAMPLES],
            write_idx: 0,
            sample_count: 0,
        }
    }
}

impl ResourceMetricsEntry {
    fn record(&mut self, cpu_us: u32, mem_kib: u64) {
        self.last_us = cpu_us;
        self.mem_kib = mem_kib;
        if self.sample_count == 0 {
            self.ema_us = cpu_us as f32;
        } else {
            self.ema_us = self.ema_us * 0.8 + (cpu_us as f32) * 0.2;
        }
        self.peak_us = self.peak_us.max(cpu_us);
        self.ring[self.write_idx] = cpu_us;
        self.write_idx = (self.write_idx + 1) % SPARKLINE_SAMPLES;
        self.sample_count = (self.sample_count + 1).min(SPARKLINE_SAMPLES);
    }

    fn p99_us(&self) -> u32 {
        if self.sample_count == 0 {
            return 0;
        }
        let mut scratch = [0u32; SPARKLINE_SAMPLES];
        let active = &mut scratch[..self.sample_count];
        for (dst, val) in active.iter_mut().zip(self.ordered_samples()) {
            *dst = val;
        }
        active.sort_unstable();
        let idx = ((self.sample_count * 99).div_ceil(100))
            .saturating_sub(1)
            .min(self.sample_count - 1);
        active[idx]
    }

    fn ordered_samples(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(self.sample_count);
        if self.sample_count < SPARKLINE_SAMPLES {
            out.extend_from_slice(&self.ring[..self.sample_count]);
        } else {
            out.extend_from_slice(&self.ring[self.write_idx..]);
            out.extend_from_slice(&self.ring[..self.write_idx]);
        }
        out
    }
}

/// Render-ready metrics row for one client resource.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourcePerfRow {
    pub name: String,
    pub last_us: u32,
    pub avg_us: u32,
    pub p99_us: u32,
    pub peak_us: u32,
    pub mem_kib: u64,
    pub stream_bytes: u64,
    pub severity: ResmonSeverity,
    pub sparkline_us: Vec<u32>,
}

/// Complete sorted snapshot fed to [`draw_resmon_hud`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ResmonSnapshot {
    pub total_cpu_us: u32,
    pub total_mem_kib: u64,
    pub rows: Vec<ResourcePerfRow>,
}

/// Zero-Lua-polling native telemetry collector feeding `F8 resmon 1`.
#[derive(Clone, Debug, Default)]
pub struct ResmonCollector {
    resources: BTreeMap<String, ResourceMetricsEntry>,
}

impl ResmonCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one tick sample (`cpu_us`, `mem_kib`) for `resource`.
    pub fn record_tick(&mut self, resource: &str, cpu_us: u32, mem_kib: u64) {
        if resource.is_empty() {
            return;
        }
        let entry = self
            .resources
            .entry(resource.to_owned())
            .or_default();
        entry.record(cpu_us, mem_kib);
    }

    /// Sets the slowest recent frame and the streamed bytes of a recorded resource.
    pub fn set_details(&mut self, resource: &str, recent_peak_us: u32, stream_bytes: u64) {
        if let Some(entry) = self.resources.get_mut(resource) {
            entry.recent_peak_us = Some(recent_peak_us);
            entry.stream_bytes = stream_bytes;
        }
    }

    /// Removes a stopped resource from the monitor.
    pub fn remove_resource(&mut self, resource: &str) {
        self.resources.remove(resource);
    }

    /// Retains only resources for which `keep(name)` returns `true` (pruning stopped resources).
    pub fn retain_resources<F: FnMut(&str) -> bool>(&mut self, mut keep: F) {
        self.resources.retain(|name, _| keep(name));
    }

    /// Clears all collected history and peaks (`resmon reset`).
    pub fn clear(&mut self) {
        self.resources.clear();
    }

    /// Number of tracked resources.
    pub fn len(&self) -> usize {
        self.resources.len()
    }

    /// `true` if no resources have recorded samples yet.
    pub fn is_empty(&self) -> bool {
        self.resources.is_empty()
    }

    /// Produces a sorted [`ResmonSnapshot`] ready for [`draw_resmon_hud`].
    pub fn snapshot(&self, sort: ResmonSort) -> ResmonSnapshot {
        let mut total_cpu_us: u32 = 0;
        let mut total_mem_kib: u64 = 0;
        let mut rows = Vec::with_capacity(self.resources.len());
        for (name, entry) in &self.resources {
            let p99 = entry.recent_peak_us.unwrap_or_else(|| entry.p99_us());
            let avg = entry.ema_us.round().max(0.0) as u32;
            total_cpu_us = total_cpu_us.saturating_add(entry.last_us);
            total_mem_kib = total_mem_kib.saturating_add(entry.mem_kib);
            rows.push(ResourcePerfRow {
                name: name.clone(),
                last_us: entry.last_us,
                avg_us: avg,
                p99_us: p99,
                peak_us: entry.peak_us,
                mem_kib: entry.mem_kib,
                stream_bytes: entry.stream_bytes,
                severity: ResmonSeverity::from_cpu_us(entry.last_us.max(p99)),
                sparkline_us: entry.ordered_samples(),
            });
        }
        rows.sort_by(|a, b| match sort {
            ResmonSort::Cpu => b
                .last_us
                .cmp(&a.last_us)
                .then_with(|| b.p99_us.cmp(&a.p99_us))
                .then_with(|| a.name.cmp(&b.name)),
            ResmonSort::P99 => b
                .p99_us
                .cmp(&a.p99_us)
                .then_with(|| b.last_us.cmp(&a.last_us))
                .then_with(|| a.name.cmp(&b.name)),
            ResmonSort::Mem => b
                .mem_kib
                .cmp(&a.mem_kib)
                .then_with(|| b.last_us.cmp(&a.last_us))
                .then_with(|| a.name.cmp(&b.name)),
            ResmonSort::Stream => b
                .stream_bytes
                .cmp(&a.stream_bytes)
                .then_with(|| a.name.cmp(&b.name)),
            ResmonSort::Name => a.name.cmp(&b.name),
        });
        ResmonSnapshot {
            total_cpu_us,
            total_mem_kib,
            rows,
        }
    }
}

/// Formats a size as `12.00 KiB` or `2.40 MiB`.
pub fn format_mem_kib(mem_kib: u64) -> String {
    if mem_kib >= 1024 {
        format!("{:.2} MiB", (mem_kib as f64) / 1024.0)
    } else {
        format!("{:.2} KiB", mem_kib as f64)
    }
}

fn format_stream(bytes: u64) -> String {
    if bytes == 0 {
        "-".to_owned()
    } else if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} KiB", bytes as f64 / 1024.0)
    }
}

/// The columns: title, share of the width, and what a click on the title sorts by.
const COLUMNS: [(&str, i32, ResmonSort); 6] = [
    ("Resource", 230, ResmonSort::Name),
    ("CPU msec", 160, ResmonSort::Cpu),
    ("Time %", 90, ResmonSort::Cpu),
    ("Peak msec", 100, ResmonSort::P99),
    ("Memory", 110, ResmonSort::Mem),
    ("Streaming", 110, ResmonSort::Stream),
];
const WINDOW_W: i32 = 820;
const TITLE_H: i32 = 26;
const HEADER_H: i32 = 22;
const ROW_H: i32 = 22;
const SCROLLBAR_W: i32 = 8;
const FONT_PX: u16 = 14;

/// Where the window is and what of it shows.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct ResmonWindow {
    /// Top left corner once the player moved it.
    pub pos: Option<(i32, i32)>,
    /// Only the title bar shows.
    pub collapsed: bool,
    /// Rows scrolled past.
    pub scroll: usize,
    /// While the title bar is dragged: the cursor's offset from the window's corner.
    pub grab: Option<(i32, i32)>,
}

/// What [`draw_resmon_window`] drew, in logical pixels.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResmonLayout {
    pub window: HitRect,
    pub title: HitRect,
    pub collapse: HitRect,
    pub close: HitRect,
    /// The column titles and what they sort by.
    pub headers: Vec<(HitRect, ResmonSort)>,
    /// Most rows the window can be scrolled by.
    pub max_scroll: usize,
}

impl ResmonLayout {
    pub fn rect(&self) -> Option<PixelRect> {
        let r = self.window;
        PixelRect::new(r.x as u32, r.y as u32, (r.x + r.w) as u32, (r.y + r.h) as u32)
    }
}

fn cell(canvas: &mut OverlayCanvas, x: i32, y: i32, w: i32, text: &str, color: [u8; 4]) {
    canvas.draw_text_clipped(
        x + 6,
        y + 3,
        (w - 8).max(0),
        text,
        OverlayFont::Consolas,
        FONT_PX,
        500,
        color,
    );
}

/// The recent script times as a thin line; flat at the bottom for an idle resource.
fn graph(canvas: &mut OverlayCanvas, x: i32, y: i32, w: i32, h: i32, samples: &[u32]) {
    if w < 2 {
        return;
    }
    let top = samples.iter().copied().max().unwrap_or(0).max(RESMON_CRIT_US);
    let level = |us: u32| y + h - 1 - (i64::from(us) * i64::from(h - 1) / i64::from(top)) as i32;
    let mut before = None;
    for px in 0..w {
        let us = match samples.len() {
            0 => 0,
            n => samples[(px as usize * (n - 1)) / (w as usize - 1)],
        };
        let at = level(us);
        let from: i32 = before.unwrap_or(at);
        canvas.fill_rect(x + px, at.min(from), 1, (at - from).abs() + 1, COL_RESMON_GRAPH);
        before = Some(at);
    }
}

/// Draws the window. `frame_us` is the length of one game frame, for the time share.
/// `None` when it is off or the canvas is too small.
pub fn draw_resmon_window(
    canvas: &mut OverlayCanvas,
    state: &ResmonState,
    window: &ResmonWindow,
    snapshot: &ResmonSnapshot,
    frame_us: f32,
) -> Option<ResmonLayout> {
    if !state.visible || canvas.width < 320 || canvas.height < 200 {
        return None;
    }
    let (cw, ch) = (canvas.width as i32, canvas.height as i32);
    let w = WINDOW_W.min(cw - 32);
    let fit = ((ch - 32 - TITLE_H - HEADER_H) / ROW_H).max(1) as usize;
    let visible = snapshot.rows.len().min(MAX_VISIBLE_ROWS).min(fit);
    let max_scroll = snapshot.rows.len() - visible;
    let h = if window.collapsed {
        TITLE_H
    } else {
        TITLE_H + HEADER_H + visible.max(1) as i32 * ROW_H + 2
    };
    // Starts below the console, so both can be used together.
    let (x, y) = window.pos.unwrap_or((24, (ch / 2).clamp(220, 480) + 12));
    let x = x.clamp(0, (cw - w).max(0));
    let y = y.clamp(0, (ch - h).max(0));

    canvas.fill_rect(x, y, w, TITLE_H, COL_RESMON_TITLE);
    let cy = y + TITLE_H / 2;
    let arrow = x + 14;
    for i in 0..6 {
        if window.collapsed {
            canvas.fill_rect(arrow - 3 + i, cy - 5 + i, 1, (11 - 2 * i).max(1), COL_RESMON_TEXT);
        } else {
            canvas.fill_rect(arrow - 5 + i, cy - 3 + i, (11 - 2 * i).max(1), 1, COL_RESMON_TEXT);
        }
    }
    canvas.draw_text_clipped(
        x + 28,
        y + 4,
        w - 60,
        "Resource Monitor",
        OverlayFont::Consolas,
        15,
        600,
        COL_RESMON_TEXT,
    );
    let cross = x + w - 15;
    for i in -5..=5 {
        canvas.fill_rect(cross + i, cy + i, 2, 1, COL_RESMON_TEXT);
        canvas.fill_rect(cross + i, cy - i, 2, 1, COL_RESMON_TEXT);
    }
    let mut layout = ResmonLayout {
        window: HitRect::new(x, y, w, h),
        title: HitRect::new(x, y, w, TITLE_H),
        collapse: HitRect::new(x, y, 28, TITLE_H),
        close: HitRect::new(x + w - 28, y, 28, TITLE_H),
        headers: Vec::new(),
        max_scroll,
    };
    if window.collapsed {
        return Some(layout);
    }

    let body_y = y + TITLE_H;
    canvas.fill_rect(x, body_y, w, h - TITLE_H, COL_RESMON_BG);
    canvas.fill_rect(x, body_y, w, HEADER_H, COL_RESMON_HEADER);

    let inner = w - SCROLLBAR_W - 2;
    let total: i32 = COLUMNS.iter().map(|c| c.1).sum();
    let mut cols = [(0i32, 0i32); COLUMNS.len()];
    let mut left = 0;
    for (slot, column) in cols.iter_mut().zip(COLUMNS) {
        let next = left + column.1;
        let (from, to) = (inner * left / total, inner * next / total);
        *slot = (x + from, to - from);
        left = next;
    }
    for (i, (&(cx, cwid), (title, _, sort))) in cols.iter().zip(COLUMNS).enumerate() {
        // Two columns sort by script time; only the first is marked.
        let marked = sort == state.sort && i != 2;
        let color = if marked { COL_RESMON_TITLE } else { COL_RESMON_TEXT };
        cell(canvas, cx, body_y, cwid, title, color);
        layout.headers.push((HitRect::new(cx, body_y, cwid, HEADER_H), sort));
    }

    let rows_y = body_y + HEADER_H;
    let scroll = window.scroll.min(max_scroll);
    for (i, row) in snapshot.rows.iter().skip(scroll).take(visible).enumerate() {
        let ry = rows_y + i as i32 * ROW_H;
        if i % 2 == 1 {
            canvas.fill_rect(x, ry, inner, ROW_H, COL_RESMON_ROW_ALT);
        }
        let ms = |us: u32| format!("{:.2} ms", us as f32 / 1000.0);
        let tint = |us: u32| ResmonSeverity::from_cpu_us(us).color();
        let share = if frame_us > 0.0 {
            row.avg_us as f32 * 100.0 / frame_us
        } else {
            0.0
        };
        cell(canvas, cols[0].0, ry, cols[0].1, &row.name, COL_RESMON_TEXT);
        cell(canvas, cols[1].0, ry, cols[1].1, &ms(row.avg_us), tint(row.avg_us));
        let graph_x = cols[1].0 + 74;
        graph(
            canvas,
            graph_x,
            ry + 4,
            cols[1].0 + cols[1].1 - graph_x - 6,
            ROW_H - 7,
            &row.sparkline_us,
        );
        cell(canvas, cols[2].0, ry, cols[2].1, &format!("{share:.2}%"), COL_RESMON_TEXT);
        cell(canvas, cols[3].0, ry, cols[3].1, &ms(row.p99_us), tint(row.p99_us));
        cell(canvas, cols[4].0, ry, cols[4].1, &format_mem_kib(row.mem_kib), COL_RESMON_TEXT);
        cell(canvas, cols[5].0, ry, cols[5].1, &format_stream(row.stream_bytes), COL_RESMON_TEXT);
        canvas.fill_rect(x, ry + ROW_H - 1, inner, 1, COL_RESMON_GRID);
    }
    if snapshot.rows.is_empty() {
        cell(canvas, x, rows_y, inner, "No client scripts are running", COL_RESMON_TEXT);
    } else {
        for &(cx, _) in &cols[1..] {
            canvas.fill_rect(cx, rows_y, 1, visible as i32 * ROW_H, COL_RESMON_GRID);
        }
    }
    if max_scroll > 0 {
        let track = visible as i32 * ROW_H;
        let thumb = (track * visible as i32 / snapshot.rows.len() as i32).max(16);
        let at = (track - thumb) * scroll as i32 / max_scroll as i32;
        let bar_x = x + w - SCROLLBAR_W - 1;
        canvas.fill_rect(bar_x, rows_y + at, SCROLLBAR_W, thumb, COL_RESMON_THUMB);
    }
    canvas.stroke_rect(x, y, w, h, 1, COL_RESMON_TITLE);
    Some(layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resmon_commands_toggle_visibility_sort_and_reset_cleanly() {
        let mut st = ResmonState::default();
        assert!(!st.visible);
        assert_eq!(st.sort, ResmonSort::Name);

        assert!(st.apply_command("help").is_none());

        let r1 = st.apply_command("resmon 1").expect("resmon 1");
        assert!(st.visible);
        assert!(r1.message.contains("enabled"));
        assert!(!r1.reset_collector);

        let r_sort = st.apply_command("resmon sort mem").expect("sort mem");
        assert_eq!(st.sort, ResmonSort::Mem);
        assert!(r_sort.message.contains("mem"));

        let r_p99 = st.apply_command("resmon sort p99").expect("sort p99");
        assert_eq!(st.sort, ResmonSort::P99);
        assert!(r_p99.message.contains("p99"));

        let r_reset = st.apply_command("resmon reset").expect("reset");
        assert!(r_reset.reset_collector);

        let r0 = st.apply_command("resmon 0").expect("resmon 0");
        assert!(!st.visible);
        assert!(r0.message.contains("disabled"));

        // Bare `resmon` toggles back on.
        st.apply_command("resmon").expect("toggle");
        assert!(st.visible);
    }

    #[test]
    fn resmon_collector_computes_p99_severity_and_sort_orders() {
        assert_eq!(ResmonSeverity::from_cpu_us(0), ResmonSeverity::Healthy);
        assert_eq!(ResmonSeverity::from_cpu_us(249), ResmonSeverity::Healthy);
        assert_eq!(ResmonSeverity::from_cpu_us(250), ResmonSeverity::Warning);
        assert_eq!(ResmonSeverity::from_cpu_us(479), ResmonSeverity::Warning);
        assert_eq!(ResmonSeverity::from_cpu_us(480), ResmonSeverity::Critical);

        let mut col = ResmonCollector::new();
        for i in 0..60u32 {
            // Wrap past SPARKLINE_SAMPLES (48) with one spike at the end.
            let hot_us = if i == 59 { 520 } else { 120 };
            col.record_tick("heavy_hud", hot_us, 420);
            col.record_tick("map_blips", 310, 2048);
            col.record_tick("idle_pack", 15, 64);
        }

        let by_cpu = col.snapshot(ResmonSort::Cpu);
        assert_eq!(by_cpu.total_cpu_us, 520 + 310 + 15);
        assert_eq!(by_cpu.total_mem_kib, 420 + 2048 + 64);
        assert_eq!(by_cpu.rows[0].name, "heavy_hud");
        assert_eq!(by_cpu.rows[0].severity, ResmonSeverity::Critical);
        assert_eq!(by_cpu.rows[0].p99_us, 520);
        assert_eq!(by_cpu.rows[0].sparkline_us.len(), SPARKLINE_SAMPLES);
        assert_eq!(by_cpu.rows[1].name, "map_blips");
        assert_eq!(by_cpu.rows[1].severity, ResmonSeverity::Warning);
        assert_eq!(by_cpu.rows[2].name, "idle_pack");
        assert_eq!(by_cpu.rows[2].severity, ResmonSeverity::Healthy);

        let by_mem = col.snapshot(ResmonSort::Mem);
        assert_eq!(by_mem.rows[0].name, "map_blips");
        assert_eq!(by_mem.rows[1].name, "heavy_hud");
        assert_eq!(by_mem.rows[2].name, "idle_pack");

        let by_name = col.snapshot(ResmonSort::Name);
        assert_eq!(by_name.rows[0].name, "heavy_hud");
        assert_eq!(by_name.rows[1].name, "idle_pack");
        assert_eq!(by_name.rows[2].name, "map_blips");
    }

    fn visible(sort: ResmonSort) -> ResmonState {
        ResmonState {
            visible: true,
            sort,
        }
    }

    fn many(n: u32) -> ResmonCollector {
        let mut col = ResmonCollector::new();
        for i in 0..n {
            let name = format!("res_{i:02}");
            col.record_tick(&name, 10 + i * 30, 100 + u64::from(i));
            col.set_details(&name, 20 + i * 40, u64::from(i) * 2048);
        }
        col
    }

    fn painted_outside(canvas: &OverlayCanvas, r: PixelRect) -> bool {
        canvas.pixels.chunks_exact(4).enumerate().any(|(i, px)| {
            let (x, y) = (i as u32 % canvas.width, i as u32 / canvas.width);
            px[3] != 0 && !(x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1)
        })
    }

    #[test]
    fn the_window_is_off_until_shown_and_stays_in_its_frame_at_every_size() {
        let mut col = ResmonCollector::new();
        col.record_tick("core_ok", 90, 256);
        col.record_tick("warn_mod", 320, 1536);
        col.record_tick("a_very_long_resource_name_that_does_not_fit_its_column", 610, 4096);
        let snap = col.snapshot(ResmonSort::Cpu);
        let window = ResmonWindow::default();

        let mut canvas = OverlayCanvas::new(1920, 1080);
        let off = ResmonState::default();
        assert_eq!(draw_resmon_window(&mut canvas, &off, &window, &snap, 16_667.0), None);
        assert!(canvas.pixels.iter().all(|&b| b == 0));

        let on = visible(ResmonSort::Cpu);
        for (w, h) in [(360u32, 240u32), (1280, 720), (1920, 1080), (2560, 1440)] {
            let mut canvas = OverlayCanvas::new(w, h);
            let layout = draw_resmon_window(&mut canvas, &on, &window, &snap, 16_667.0).unwrap();
            let rect = layout.rect().unwrap();
            assert!(rect.x1 <= w && rect.y1 <= h, "{rect:?} at {w}x{h}");
            assert!(!painted_outside(&canvas, rect), "painted outside at {w}x{h}");
            for color in [COL_RESMON_GREEN, COL_RESMON_AMBER, COL_RESMON_RED] {
                assert!(
                    w < 1280 || canvas.pixels.chunks_exact(4).any(|px| px == color),
                    "{color:?} missing at {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn long_lists_scroll_and_the_folded_window_is_only_its_title() {
        let snap = many(25).snapshot(ResmonSort::Name);
        let on = visible(ResmonSort::Name);
        let draw = |window: ResmonWindow| {
            let mut canvas = OverlayCanvas::new(1920, 1080);
            let layout = draw_resmon_window(&mut canvas, &on, &window, &snap, 16_667.0).unwrap();
            (canvas.pixels, layout)
        };
        let (top, layout) = draw(ResmonWindow::default());
        assert_eq!(layout.max_scroll, 25 - MAX_VISIBLE_ROWS);
        assert_eq!(layout.headers.len(), COLUMNS.len());
        let (end, _) = draw(ResmonWindow { scroll: 15, ..Default::default() });
        let (past, _) = draw(ResmonWindow { scroll: 900, ..Default::default() });
        assert!(top != end);
        assert!(end == past, "scrolling stops at the last row");

        let (_, folded) = draw(ResmonWindow { collapsed: true, ..Default::default() });
        assert_eq!(folded.window, folded.title);
        assert!(folded.headers.is_empty());

        let (_, moved) = draw(ResmonWindow { pos: Some((5000, -40)), ..Default::default() });
        assert_eq!((moved.window.x + moved.window.w, moved.window.y), (1920, 0));
    }

    #[test]
    fn peak_and_streaming_come_from_the_runtime() {
        let snap = many(4).snapshot(ResmonSort::Stream);
        assert_eq!(snap.rows[0].name, "res_03");
        assert_eq!((snap.rows[0].p99_us, snap.rows[0].stream_bytes), (140, 6144));
        assert_eq!(format_stream(0), "-");
        assert_eq!(format_stream(6144), "6.00 KiB");
        assert_eq!(format_mem_kib(2560), "2.50 MiB");
    }
}

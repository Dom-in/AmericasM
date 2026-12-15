//! Native Rust `F8 resmon 1` real-time per-resource performance HUD (`L5a`).
//!
//! Collects per-resource CPU (`µs/tick`, rolling `p99 µs`, peak, and fixed-capacity 48-sample
//! sparkline ring) and memory (`KiB`) metrics directly inside Rust with **zero Lua polling** and
//! renders a crisp industrial HUD panel onto [`OverlayCanvas`].
//!
//! Color thresholds match AmericasM's release tick watchdog budget (`480 µs`):
//! - Green (`#68A829`): `< 250 µs/tick`
//! - Amber (`#E8A838`): `250..480 µs/tick`
//! - Red (`#E04848`): `>= 480 µs/tick`

use std::collections::BTreeMap;

use crate::overlay_ui::{OverlayCanvas, OverlayFont, PixelRect};

/// Warning threshold in microseconds per tick (amber band starts at `250 µs`).
pub const RESMON_WARN_US: u32 = 250;

/// Critical threshold in microseconds per tick matching the release watchdog (`480 µs`).
pub const RESMON_CRIT_US: u32 = 480;

/// Fixed sparkline history depth per resource (zero per-tick heap growth).
pub const SPARKLINE_SAMPLES: usize = 48;

/// Maximum resource rows rendered inside the HUD before showing a `+N more` footer.
pub const MAX_VISIBLE_ROWS: usize = 16;

// Industrial AmericasM HUD palette (RGBA8, opaque Flat Industrial panel).
pub const COL_RESMON_BG: [u8; 4] = [16, 24, 33, 255];
pub const COL_RESMON_HEADER: [u8; 4] = [22, 34, 48, 255];
pub const COL_RESMON_ROW_ALT: [u8; 4] = [26, 39, 54, 255];
pub const COL_RESMON_BORDER: [u8; 4] = [56, 74, 94, 255];
pub const COL_RESMON_TEXT: [u8; 4] = [232, 238, 245, 255];
pub const COL_RESMON_MUTED: [u8; 4] = [148, 166, 186, 255];
pub const COL_RESMON_GREEN: [u8; 4] = [104, 168, 41, 255];
pub const COL_RESMON_AMBER: [u8; 4] = [232, 168, 56, 255];
pub const COL_RESMON_RED: [u8; 4] = [224, 72, 72, 255];
pub const COL_RESMON_TRACK: [u8; 4] = [34, 48, 64, 255];
pub const COL_RESMON_BUDGET_LINE: [u8; 4] = [224, 72, 72, 128];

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
    #[default]
    Cpu,
    P99,
    Mem,
    Name,
}

impl ResmonSort {
    /// Parses a sort key from `resmon sort <key>`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cpu" | "us" | "time" => Some(Self::Cpu),
            "p99" => Some(Self::P99),
            "mem" | "memory" | "ram" | "kib" => Some(Self::Mem),
            "name" | "alpha" => Some(Self::Name),
            _ => None,
        }
    }

    /// Short uppercase badge label rendered in the HUD header.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::P99 => "P99",
            Self::Mem => "MEM",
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
    /// `resmon sort cpu|mem|p99|name`, `resmon reset`, or bare `resmon` toggle).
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
                        message: "usage: resmon sort cpu|p99|mem|name".to_owned(),
                        reset_collector: false,
                    })
                }
            }
            Some("reset" | "clear") => Some(ResmonCommandOutcome {
                message: "resmon history cleared".to_owned(),
                reset_collector: true,
            }),
            Some(_) => Some(ResmonCommandOutcome {
                message: "usage: resmon [1|0|sort cpu|p99|mem|name|reset]".to_owned(),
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
            let p99 = entry.p99_us();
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
            ResmonSort::Name => a.name.cmp(&b.name),
        });
        ResmonSnapshot {
            total_cpu_us,
            total_mem_kib,
            rows,
        }
    }
}

/// Formats a memory footprint in KiB cleanly (`"512 KiB"` or `"2.4 MiB"`).
pub fn format_mem_kib(mem_kib: u64) -> String {
    if mem_kib >= 1024 {
        format!("{:.1} MiB", (mem_kib as f64) / 1024.0)
    } else {
        format!("{mem_kib} KiB")
    }
}

/// Renders the native `F8 resmon 1` performance HUD onto `canvas`.
///
/// Returns `None` immediately (0 pixels touched) when `!state.visible` or the canvas is too small.
pub fn draw_resmon_hud(
    canvas: &mut OverlayCanvas,
    state: &ResmonState,
    snapshot: &ResmonSnapshot,
) -> Option<PixelRect> {
    if !state.visible || canvas.width < 320 || canvas.height < 200 {
        return None;
    }

    let cw = canvas.width as i32;
    let ch = canvas.height as i32;
    let margin = 16i32;
    let panel_w = 540i32.min(cw - margin * 2);
    let visible_rows = snapshot.rows.len().min(MAX_VISIBLE_ROWS);
    let overflow = snapshot.rows.len().saturating_sub(visible_rows);

    let header_h = 34i32;
    let col_header_h = 22i32;
    let row_h = 24i32;
    let body_rows = visible_rows.max(1) as i32;
    let footer_h = if overflow > 0 { 22 } else { 8 };
    let panel_h = (header_h + col_header_h + body_rows * row_h + footer_h).min(ch - margin * 2);

    // Top-left anchor (`x0 = 16, y0 = 16`) avoids colliding with the top-right Economy CASH/BANK
    // HUD while keeping the opaque Flat Industrial panel anchored cleanly in the safe corner.
    let x0 = margin;
    let y0 = margin;
    let panel_right = x0 + panel_w;

    // Panel backdrop + border + brand top accent bar.
    canvas.fill_rect(x0, y0, panel_w, panel_h, COL_RESMON_BG);
    canvas.fill_rect(x0, y0, panel_w, header_h, COL_RESMON_HEADER);
    canvas.fill_rect(x0, y0, panel_w, 3, COL_RESMON_GREEN);
    canvas.stroke_rect(x0, y0, panel_w, panel_h, 1, COL_RESMON_BORDER);

    // Header title & totals (clamped strictly inside `[x0 + 10, panel_right - 10]`).
    let total_sev = ResmonSeverity::from_cpu_us(snapshot.total_cpu_us);
    let header_left = format!("RESMON  [SORT: {}]", state.sort.label());
    let right_w = (panel_w / 2 - 12).clamp(110, 225);
    let right_x = (panel_right - right_w - 8).max(x0 + 10);
    let left_w = (right_x - (x0 + 10) - 6).max(60);
    canvas.draw_text_clipped(
        x0 + 10,
        y0 + 9,
        left_w,
        &header_left,
        OverlayFont::Consolas,
        13,
        700,
        COL_RESMON_TEXT,
    );
    let header_right = format!(
        "TOTAL {} us/t  |  {}",
        snapshot.total_cpu_us,
        format_mem_kib(snapshot.total_mem_kib)
    );
    canvas.draw_text_clipped(
        right_x,
        y0 + 9,
        (panel_right - right_x - 8).max(0),
        &header_right,
        OverlayFont::Consolas,
        12,
        600,
        total_sev.color(),
    );

    // Responsive column layout: keep every column clipped within `[x0, panel_right - 10]`.
    // On narrow viewports (`panel_w < 430`), omit the sparkline column rather than overflowing.
    let col_y = y0 + header_h + 4;
    let show_spark = panel_w >= 430;
    let (
        col_name_x,
        name_w,
        col_cpu_x,
        cpu_w,
        col_p99_x,
        p99_w,
        col_mem_x,
        mem_w,
        col_spark_x,
        spark_w,
    ) = if show_spark {
        let name_x = x0 + 20;
        let spark_w = (panel_w - 428).clamp(48, 120);
        let spark_x = panel_right - 10 - spark_w;
        let mem_w = 76;
        let mem_x = spark_x - mem_w - 6;
        let p99_w = 64;
        let p99_x = mem_x - p99_w - 6;
        let cpu_w = 64;
        let cpu_x = p99_x - cpu_w - 6;
        let name_w = (cpu_x - name_x - 6).max(56);
        (name_x, name_w, cpu_x, cpu_w, p99_x, p99_w, mem_x, mem_w, spark_x, spark_w)
    } else {
        let name_x = x0 + 20;
        let mem_w = 64;
        let mem_x = (panel_right - 10 - mem_w).max(name_x + 120);
        let p99_w = 56;
        let p99_x = (mem_x - p99_w - 4).max(name_x + 64);
        let cpu_w = 56;
        let cpu_x = (p99_x - cpu_w - 4).max(name_x + 48);
        let name_w = (cpu_x - name_x - 4).max(40);
        (name_x, name_w, cpu_x, cpu_w, p99_x, p99_w, mem_x, mem_w, panel_right, 0)
    };

    canvas.draw_text_clipped(
        col_name_x,
        col_y,
        name_w,
        "RESOURCE",
        OverlayFont::Consolas,
        11,
        600,
        COL_RESMON_MUTED,
    );
    canvas.draw_text_clipped(
        col_cpu_x,
        col_y,
        cpu_w,
        "CPU us",
        OverlayFont::Consolas,
        11,
        600,
        COL_RESMON_MUTED,
    );
    canvas.draw_text_clipped(
        col_p99_x,
        col_y,
        p99_w,
        "P99 us",
        OverlayFont::Consolas,
        11,
        600,
        COL_RESMON_MUTED,
    );
    canvas.draw_text_clipped(
        col_mem_x,
        col_y,
        (panel_right - 10 - col_mem_x).min(mem_w).max(0),
        "MEM",
        OverlayFont::Consolas,
        11,
        600,
        COL_RESMON_MUTED,
    );
    if show_spark && spark_w > 0 {
        canvas.draw_text_clipped(
            col_spark_x,
            col_y,
            spark_w,
            "SPARKLINE",
            OverlayFont::Consolas,
            11,
            600,
            COL_RESMON_MUTED,
        );
    }
    canvas.fill_rect(x0 + 1, y0 + header_h + col_header_h - 1, panel_w - 2, 1, COL_RESMON_BORDER);

    let list_y = y0 + header_h + col_header_h;
    if snapshot.rows.is_empty() {
        canvas.draw_text_clipped(
            col_name_x,
            list_y + 5,
            (panel_w - 30).max(0),
            "No active client resources reporting tick timings.",
            OverlayFont::Consolas,
            12,
            400,
            COL_RESMON_MUTED,
        );
    } else {
        for (idx, row) in snapshot.rows.iter().take(visible_rows).enumerate() {
            let ry = list_y + (idx as i32) * row_h;
            if ry + row_h > y0 + panel_h {
                break;
            }
            if idx % 2 == 1 {
                canvas.fill_rect(x0 + 1, ry, panel_w - 2, row_h, COL_RESMON_ROW_ALT);
            }

            // Status pip.
            canvas.fill_rect(x0 + 8, ry + 7, 6, 10, row.severity.color());

            // Resource name, CPU us, P99 us, Mem.
            canvas.draw_text_clipped(
                col_name_x,
                ry + 5,
                name_w,
                &row.name,
                OverlayFont::Consolas,
                12,
                500,
                COL_RESMON_TEXT,
            );
            let cpu_col = ResmonSeverity::from_cpu_us(row.last_us).color();
            let p99_col = ResmonSeverity::from_cpu_us(row.p99_us).color();
            canvas.draw_text_clipped(
                col_cpu_x,
                ry + 5,
                cpu_w,
                &format!("{:>4} us", row.last_us),
                OverlayFont::Consolas,
                12,
                600,
                cpu_col,
            );
            canvas.draw_text_clipped(
                col_p99_x,
                ry + 5,
                p99_w,
                &format!("{:>4} us", row.p99_us),
                OverlayFont::Consolas,
                12,
                500,
                p99_col,
            );
            canvas.draw_text_clipped(
                col_mem_x,
                ry + 5,
                (panel_right - 10 - col_mem_x).min(mem_w).max(0),
                &format_mem_kib(row.mem_kib),
                OverlayFont::Consolas,
                12,
                400,
                COL_RESMON_TEXT,
            );

            // Sparkline bar track + 480 us budget guideline + per-sample bars (wide viewports only).
            if show_spark && spark_w > 0 {
                let spark_y = ry + 4;
                let spark_h = row_h - 8;
                canvas.fill_rect(col_spark_x, spark_y, spark_w, spark_h, COL_RESMON_TRACK);
                let max_scale_us = (RESMON_CRIT_US + 160).max(row.peak_us.min(1200));
                let budget_frac = (RESMON_CRIT_US as f32 / max_scale_us as f32).clamp(0.0, 1.0);
                let budget_y = spark_y + spark_h - ((spark_h as f32) * budget_frac).round() as i32;
                canvas.fill_rect(
                    col_spark_x,
                    budget_y.clamp(spark_y, spark_y + spark_h - 1),
                    spark_w,
                    1,
                    COL_RESMON_BUDGET_LINE,
                );

                if !row.sparkline_us.is_empty() {
                    let n = row.sparkline_us.len();
                    let bar_step = (spark_w / SPARKLINE_SAMPLES as i32).max(2);
                    let max_bars = (spark_w / bar_step).max(1) as usize;
                    let slice = if n > max_bars {
                        &row.sparkline_us[n - max_bars..]
                    } else {
                        &row.sparkline_us[..]
                    };
                    let start_x = col_spark_x + spark_w - (slice.len() as i32) * bar_step;
                    for (i, &sample_us) in slice.iter().enumerate() {
                        let frac = (sample_us as f32 / max_scale_us as f32).clamp(0.0, 1.0);
                        let bh = ((spark_h as f32) * frac).round().max(1.0) as i32;
                        let bx = start_x + (i as i32) * bar_step;
                        let by = spark_y + spark_h - bh;
                        let col = ResmonSeverity::from_cpu_us(sample_us).color();
                        canvas.fill_rect(bx, by, (bar_step - 1).max(1), bh, col);
                    }
                }
            }
        }
    }

    if overflow > 0 {
        let fy = y0 + panel_h - 18;
        canvas.draw_text_clipped(
            col_name_x,
            fy,
            panel_w - 24,
            &format!("+{overflow} more resources (use `resmon sort cpu|mem|p99`)"),
            OverlayFont::Consolas,
            11,
            400,
            COL_RESMON_MUTED,
        );
    }

    PixelRect::new(
        x0 as u32,
        y0 as u32,
        (x0 + panel_w) as u32,
        (y0 + panel_h) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resmon_commands_toggle_visibility_sort_and_reset_cleanly() {
        let mut st = ResmonState::default();
        assert!(!st.visible);
        assert_eq!(st.sort, ResmonSort::Cpu);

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

    #[test]
    fn draw_resmon_hud_skips_when_hidden_and_renders_across_1080p_1440p_4k() {
        let mut col = ResmonCollector::new();
        col.record_tick("core_ok", 90, 256);
        col.record_tick("warn_mod", 320, 1536);
        col.record_tick("crit_mod", 610, 4096);
        let snap = col.snapshot(ResmonSort::Cpu);

        // Hidden HUD touches zero pixels.
        let mut hidden_canvas = OverlayCanvas::new(1920, 1080);
        let hidden_state = ResmonState::default();
        assert_eq!(draw_resmon_hud(&mut hidden_canvas, &hidden_state, &snap), None);
        assert!(hidden_canvas.pixels.iter().all(|&b| b == 0));

        // Visible HUD renders cleanly inside bounds across 1080p, 1440p, and 4K with all 3
        // severity color bands (green, amber, red) present in the rasterized buffer.
        let visible_state = ResmonState {
            visible: true,
            sort: ResmonSort::Cpu,
        };
        for (w, h) in [(1920u32, 1080u32), (2560, 1440), (3840, 2160)] {
            let mut canvas = OverlayCanvas::new(w, h);
            let rect = draw_resmon_hud(&mut canvas, &visible_state, &snap)
                .expect("visible resmon hud must return panel rect");
            assert!(rect.x1 <= w && rect.y1 <= h, "rect out of bounds for {w}x{h}");
            assert!(rect.width() >= 400 && rect.height() >= 100);

            let mut saw_green = false;
            let mut saw_amber = false;
            let mut saw_red = false;
            for px in canvas.pixels.chunks_exact(4) {
                if px == COL_RESMON_GREEN {
                    saw_green = true;
                } else if px == COL_RESMON_AMBER {
                    saw_amber = true;
                } else if px == COL_RESMON_RED {
                    saw_red = true;
                }
            }
            assert!(saw_green, "missing green healthy swatch at {w}x{h}");
            assert!(saw_amber, "missing amber warning swatch at {w}x{h}");
            assert!(saw_red, "missing red critical swatch at {w}x{h}");
            assert_eq!(rect.x0, 16, "resmon must anchor top-left to avoid top-right HUD overlap");
            assert_eq!(rect.y0, 16);
        }
    }

    #[test]
    fn draw_resmon_hud_narrow_viewport_never_writes_outside_panel_rect() {
        let mut col = ResmonCollector::new();
        col.record_tick("very_long_resource_name_that_clips", 520, 4096);
        let snap = col.snapshot(ResmonSort::Cpu);
        let state = ResmonState {
            visible: true,
            sort: ResmonSort::Cpu,
        };
        for (w, h) in [(360u32, 240u32), (480, 360)] {
            let mut canvas = OverlayCanvas::new(w, h);
            let rect = draw_resmon_hud(&mut canvas, &state, &snap).expect("rect");
            assert_eq!(rect.x0, 16);
            assert_eq!(rect.y0, 16);
            assert!(rect.x1 <= w && rect.y1 <= h);
            for y in 0..h {
                for x in 0..w {
                    let inside = x >= rect.x0 && x < rect.x1 && y >= rect.y0 && y < rect.y1;
                    if !inside {
                        let idx = ((y * w + x) * 4) as usize;
                        assert_eq!(
                            canvas.pixels[idx + 3],
                            0,
                            "pixel ({x},{y}) painted outside panel rect {rect:?} at {w}x{h}"
                        );
                    }
                }
            }
        }
    }
}

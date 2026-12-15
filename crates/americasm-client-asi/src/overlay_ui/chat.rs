use super::*;
use std::ops::Range;

/// The cached ranges refer to the bounded history. A new message or a changed
/// physical text width invalidates them, moving the camera does not.
#[derive(Default)]
pub(super) struct ChatLayout {
    pub(super) revision: u64,
    pub(super) scroll: usize,
    metrics: Option<TextMetrics>,
    cached_count: usize,
    pending: usize,
    rows: Vec<(usize, Range<usize>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TextMetrics {
    width: i32,
    px: u16,
    weight: u16,
}

impl TextMetrics {
    fn new(canvas: &OverlayCanvas, width: i32, size: u16, weight: u16) -> Self {
        Self {
            // Rounding absolute X coordinates can lose one physical pixel.
            width: (canvas.to_phys(width) - 1).max(1),
            px: canvas.physical_font_size(size),
            weight,
        }
    }

    fn advances(self) -> impl FnMut(char) -> i32 {
        let mut cache = glyph_cache_for_run();
        move |ch| {
            get_or_rasterize_glyph(
                cache.as_deref_mut(),
                OverlayFont::SegoeUi,
                self.px,
                self.weight,
                ch,
            )
            .advance
            .max(1)
        }
    }

    fn rows(self, text: &str, mut emit: impl FnMut(Range<usize>)) {
        let mut advance = self.advances();
        let mut start = 0;
        while start < text.len() {
            let mut width = 0;
            let mut word_break = None;
            let mut end = text.len();
            for (offset, ch) in text[start..].char_indices() {
                let at = start + offset;
                if ch == '\n' {
                    end = at + 1;
                    break;
                }
                width += advance(ch);
                if width > self.width && offset != 0 {
                    end = word_break.unwrap_or(at);
                    break;
                }
                if ch.is_whitespace() {
                    word_break = Some(at + ch.len_utf8());
                }
            }
            if !text[start..end].trim_end().is_empty() {
                emit(start..end);
            }
            start = end;
        }
    }

    fn prompt(self, input: &str) -> String {
        let mut advance = self.advances();
        let mut space = self.width - advance('>') - advance(' ') - advance('_');
        let mut start = input.len();
        for (index, ch) in input.char_indices().rev() {
            let width = advance(ch);
            if width > space {
                break;
            }
            space -= width;
            start = index;
        }
        if start > 0 {
            space -= advance('…');
            for ch in input[start..].chars() {
                if space >= 0 {
                    break;
                }
                start += ch.len_utf8();
                space += advance(ch);
            }
            format!("> …{}_", &input[start..])
        } else {
            format!("> {input}_")
        }
    }
}

impl StandaloneOverlayUi {
    pub(super) fn append_chat_text(&mut self, chars: impl Iterator<Item = char>) {
        if self.chat_select_all {
            self.chat_input.clear();
            self.chat_select_all = false;
        }
        let remaining = MAX_CHAT_INPUT_LEN.saturating_sub(self.chat_input.chars().count());
        for ch in chars.take(remaining) {
            if self.chat_input.len() + ch.len_utf8() > americasm_proto::MAX_STRING_LEN {
                break;
            }
            self.chat_input.push(ch);
        }
    }

    fn chat_chrome_height(&self) -> i32 {
        if self.chat_open { 44 } else { 14 }
    }

    pub(super) fn render_chat_at(
        &mut self,
        canvas: &mut OverlayCanvas,
        x: i32,
        y: i32,
        max_width: i32,
        opacity: f32,
    ) -> i32 {
        if self.streamer_mode.is_enabled() {
            return self.render_chat_redacted_at(canvas, x, y, max_width, opacity);
        }
        let max_avail = (canvas.width as i32 - x - 20).max(0);
        let width = max_width.min(max_avail);
        let room = canvas.height as i32 - y - 64;
        if width < 50 || room < 44 {
            return y;
        }
        let extra = self.chat_chrome_height();
        let metrics = TextMetrics::new(canvas, width - 20, 15, 400);
        let layout = &mut self.chat_layout;
        if layout.metrics != Some(metrics) || layout.pending > 0 {
            let first_new = self.chat_history.len().saturating_sub(layout.pending);
            if layout.metrics != Some(metrics) {
                layout.metrics = Some(metrics);
                layout.rows.clear();
                layout.cached_count = 0;
            } else {
                let removed = layout.cached_count.saturating_sub(first_new);
                layout.cached_count = first_new;
                layout.rows.retain_mut(|(index, _)| {
                    if *index < removed {
                        return false;
                    }
                    *index -= removed;
                    true
                });
            }
            let start = layout.cached_count;
            for (index, line) in self.chat_history.iter().enumerate().skip(start) {
                metrics.rows(line, |range| {
                    layout.rows.push((index, range));
                    if layout.scroll != 0 && index >= first_new {
                        layout.scroll = layout.scroll.saturating_add(1);
                    }
                });
            }
            layout.cached_count = self.chat_history.len();
            layout.pending = 0;
        }
        // A wide message can hide its own sender even with the history open.
        // Keep the entire newest line when it fits, without resizing a scrolled view.
        let room_rows = ((room - extra) / 20).max(0) as usize;
        let usual = if self.chat_open { 12 } else { 6 };
        let latest = if layout.scroll == 0 {
            layout.rows.len()
                - layout
                    .rows
                    .partition_point(|(index, _)| *index + 1 < self.chat_history.len())
        } else {
            0
        };
        let count = room_rows.min(usual.max(latest));
        layout.scroll = layout.scroll.min(layout.rows.len().saturating_sub(count));
        let end = layout.rows.len() - layout.scroll;
        let visible = &layout.rows[end.saturating_sub(count)..end];
        let lines_h = visible.len() as i32 * 20;
        let height = lines_h + extra;
        let surface = apply_hud_opacity(COL_BG_SURFACE, opacity);
        let border = apply_hud_opacity(COL_BORDER, opacity);
        let text_col = apply_hud_opacity(COL_TEXT_PRIMARY, opacity);
        canvas.fill_rect(x, y, width, height, surface);
        canvas.stroke_rect(x, y, width, height, 1, border);
        // A message taller than the viewport gets a sender row and an explicit
        // gap. Keep two rows at the tail so one wheel step reaches the gap.
        // Scrolling always uses the original, contiguous history.
        let show_gap = latest > count && count >= 4;
        for (row, entry) in visible.iter().enumerate() {
            let (index, range) = if show_gap && row == 0 {
                &layout.rows[end - latest]
            } else {
                entry
            };
            let text = if show_gap && row == 1 {
                "…"
            } else {
                self.chat_history[*index][range.clone()].trim_end()
            };
            let ty = y + 6 + row as i32 * 20;
            // A verified badge holder's name (the start of their line) is drawn in gold.
            let gold_len = match self.chat_badges.get(*index).copied().flatten() {
                Some(badge) if range.start == 0 && !(show_gap && row == 1) => {
                    badge.name_len.min(text.len())
                }
                _ => 0,
            };
            if gold_len > 0 && text.is_char_boundary(gold_len) {
                let name = &text[..gold_len];
                canvas.draw_text_clipped(
                    x + 10,
                    ty,
                    width - 20,
                    name,
                    OverlayFont::SegoeUi,
                    15,
                    400,
                    apply_hud_opacity(COL_BADGE_GOLD, opacity),
                );
                let name_w = canvas.text_size(name, OverlayFont::SegoeUi, 15, 400).0;
                if name_w < width - 20 {
                    canvas.draw_text_clipped(
                        x + 10 + name_w,
                        ty,
                        width - 20 - name_w,
                        &text[gold_len..],
                        OverlayFont::SegoeUi,
                        15,
                        400,
                        text_col,
                    );
                }
                continue;
            }
            canvas.draw_text_clipped(
                x + 10,
                ty,
                width - 20,
                text,
                OverlayFont::SegoeUi,
                15,
                400,
                text_col,
            );
        }
        if self.chat_open {
            let iy = y + lines_h + 8;
            canvas.fill_rect(
                x + 8,
                iy,
                width - 16,
                28,
                apply_hud_opacity(COL_BG_ROW_ALT, opacity),
            );
            canvas.stroke_rect(
                x + 8,
                iy,
                width - 16,
                28,
                1,
                apply_hud_opacity(COL_ACCENT_BLUE, opacity),
            );
            let prompt = TextMetrics::new(canvas, width - 28, 15, 400).prompt(&self.chat_input);
            canvas.draw_text_clipped(
                x + 14,
                iy + 6,
                width - 28,
                &prompt,
                OverlayFont::SegoeUi,
                15,
                400,
                text_col,
            );
            if self.chat_input.starts_with('/') {
                let _ = crate::overlay_ui::palette::render_chat_autocomplete_popup(
                    canvas,
                    x + 8,
                    iy + 32,
                    width - 16,
                    &self.chat_input,
                    &self.command_catalog,
                    &self.command_permissions,
                    &self.palette_state.prefs,
                    &self.completion_context,
                );
            }
        }
        y + height
    }

    fn render_chat_redacted_at(
        &mut self,
        canvas: &mut OverlayCanvas,
        x: i32,
        y: i32,
        max_width: i32,
        opacity: f32,
    ) -> i32 {
        use crate::streamer_mode::{PrivateChatPrivacyPolicy, is_private_chat_line};

        let max_avail = (canvas.width as i32 - x - 20).max(0);
        let width = max_width.min(max_avail);
        let room = canvas.height as i32 - y - 64;
        if width < 50 || room < 44 {
            return y;
        }
        let extra = self.chat_chrome_height();
        let metrics = TextMetrics::new(canvas, width - 20, 15, 400);
        let policy = self.streamer_mode.config().private_chat_policy;

        let mut hidden_private = 0usize;
        let mut lines: Vec<String> = Vec::with_capacity(self.chat_history.len() + 1);
        for raw in &self.chat_history {
            if is_private_chat_line(raw) {
                match policy {
                    PrivateChatPrivacyPolicy::Hide => continue,
                    PrivateChatPrivacyPolicy::Minimize => {
                        hidden_private += 1;
                        continue;
                    }
                    PrivateChatPrivacyPolicy::Show => {}
                }
            }
            lines.push(self.streamer_mode.redact_freeform_text(raw).into_owned());
        }
        if hidden_private > 0 {
            lines.push(format!("Private messages hidden ({hidden_private})"));
        }
        if lines.is_empty() && !self.chat_open {
            return y;
        }

        let mut rows: Vec<(usize, Range<usize>)> = Vec::new();
        for (idx, line) in lines.iter().enumerate() {
            metrics.rows(line, |range| rows.push((idx, range)));
        }
        let room_rows = ((room - extra) / 20).max(0) as usize;
        let usual = if self.chat_open { 12 } else { 6 };
        let latest = if self.chat_layout.scroll == 0 && !lines.is_empty() {
            rows.len() - rows.partition_point(|(index, _)| *index + 1 < lines.len())
        } else {
            0
        };
        let count = room_rows.min(usual.max(latest));
        let scroll = self
            .chat_layout
            .scroll
            .min(rows.len().saturating_sub(count));
        let end = rows.len() - scroll;
        let visible = &rows[end.saturating_sub(count)..end];
        let lines_h = visible.len() as i32 * 20;
        let height = lines_h + extra;
        let surface = apply_hud_opacity(COL_BG_SURFACE, opacity);
        let border = apply_hud_opacity(COL_BORDER, opacity);
        let text_col = apply_hud_opacity(COL_TEXT_PRIMARY, opacity);
        canvas.fill_rect(x, y, width, height, surface);
        canvas.stroke_rect(x, y, width, height, 1, border);
        let show_gap = latest > count && count >= 4;
        for (row, entry) in visible.iter().enumerate() {
            let (index, range) = if show_gap && row == 0 {
                &rows[end - latest]
            } else {
                entry
            };
            let text = if show_gap && row == 1 {
                "…"
            } else {
                lines[*index][range.clone()].trim_end()
            };
            canvas.draw_text_clipped(
                x + 10,
                y + 6 + row as i32 * 20,
                width - 20,
                text,
                OverlayFont::SegoeUi,
                15,
                400,
                text_col,
            );
        }
        if self.chat_open {
            let iy = y + lines_h + 8;
            canvas.fill_rect(
                x + 8,
                iy,
                width - 16,
                28,
                apply_hud_opacity(COL_BG_ROW_ALT, opacity),
            );
            canvas.stroke_rect(
                x + 8,
                iy,
                width - 16,
                28,
                1,
                apply_hud_opacity(COL_ACCENT_BLUE, opacity),
            );
            let input_shown = if is_private_chat_line(&self.chat_input)
                && policy != PrivateChatPrivacyPolicy::Show
            {
                "*".repeat(self.chat_input.chars().count().min(32))
            } else {
                self.streamer_mode
                    .redact_freeform_text(&self.chat_input)
                    .into_owned()
            };
            let prompt = TextMetrics::new(canvas, width - 28, 15, 400).prompt(&input_shown);
            canvas.draw_text_clipped(
                x + 14,
                iy + 6,
                width - 28,
                &prompt,
                OverlayFont::SegoeUi,
                15,
                400,
                text_col,
            );
            if self.chat_input.starts_with('/') {
                let _ = crate::overlay_ui::palette::render_chat_autocomplete_popup(
                    canvas,
                    x + 8,
                    iy + 32,
                    width - 16,
                    &self.chat_input,
                    &self.command_catalog,
                    &self.command_permissions,
                    &self.palette_state.prefs,
                    &self.completion_context,
                );
            }
        }
        y + height
    }

    pub(super) fn render_help(&mut self, canvas: &mut OverlayCanvas, chat_below: bool) -> i32 {
        let Some((text, created)) = &self.help_text else {
            return 20;
        };
        if created.elapsed() >= HELP_TEXT_LIFETIME {
            self.help_text = None;
            return 20;
        }
        let width = 460.min(canvas.width as i32 - 40);
        if width < 40 {
            return 20;
        }
        let x = (canvas.width as i32 - width) / 2;
        let mut rows = Vec::new();
        TextMetrics::new(canvas, width - 28, 14, 600).rows(text, |range| rows.push(range));
        // The help box ends at 26 + 14 + 18 * rows. When the two
        // panels share a column, keep the prompt and four history lines.
        let reserved = if chat_below {
            64 + self.chat_chrome_height() + 4 * 20
        } else {
            0
        };
        let limit = ((canvas.height as i32 - reserved - 40) / 18).max(0) as usize;
        if limit == 0 {
            return 20;
        }
        let omitted = rows.len().saturating_sub(limit);
        let rows = &rows[omitted..];
        let height = 14 + rows.len() as i32 * 18;
        canvas.fill_rect(x, 20, width, height, COL_BG_SURFACE);
        canvas.stroke_rect(x, 20, width, height, 1, COL_ACCENT_BLUE);
        for (i, range) in rows.iter().enumerate() {
            canvas.draw_text_clipped(
                x + 14,
                28 + i as i32 * 18,
                width - 28,
                if i == 0 && omitted > 0 && limit > 1 {
                    "…"
                } else {
                    text[range.clone()].trim_end()
                },
                OverlayFont::SegoeUi,
                14,
                600,
                COL_TEXT_PRIMARY,
            );
        }
        26 + height
    }

    pub(super) fn render_toasts(&mut self, canvas: &mut OverlayCanvas, paused: bool, top: i32) {
        let now = Instant::now();
        self.toasts
            .retain(|(n, created)| now.saturating_duration_since(*created) < toast_lifetime(n));
        let width = 420.min(canvas.width as i32 - 40);
        if paused || self.toasts.is_empty() || width < 40 {
            return;
        }
        let metrics = TextMetrics::new(canvas, width - 24, 14, 600);
        let mut bottom = notice_stack_bottom(canvas.width as i32, canvas.height as i32);
        let mut rows = Vec::new();
        for (notice, _) in self.toasts.iter().rev().take(4) {
            let titled = !notice.title.is_empty();
            rows.clear();
            metrics.rows(&notice.body, |range| rows.push(range));
            let title_h = if titled { 19 } else { 0 };
            let body_rows = rows.len().max(1) as i32;
            let height = 12 + title_h + body_rows * 18;
            let y = bottom - height;
            if y < top + 6 {
                break;
            }
            let accent = match notice.kind {
                NoticeKind::Info => COL_ACCENT_BLUE,
                NoticeKind::Success => COL_STATUS_ONLINE,
                NoticeKind::Warning => COL_HEALTH_MID,
                NoticeKind::Error => COL_DANGER,
            };
            canvas.fill_rect(20, y, width, height, COL_BG_SURFACE);
            canvas.fill_rect(20, y, 3, height, accent);
            canvas.stroke_rect(20, y, width, height, 1, COL_BORDER);
            if titled {
                canvas.draw_text_clipped(
                    32,
                    y + 6,
                    width - 24,
                    &notice.title,
                    OverlayFont::SegoeUi,
                    14,
                    700,
                    accent,
                );
            }
            let body_weight = if titled { 400 } else { 600 };
            for (i, range) in rows.iter().enumerate() {
                canvas.draw_text_clipped(
                    32,
                    y + 7 + title_h + i as i32 * 18,
                    width - 24,
                    notice.body[range.clone()].trim_end(),
                    OverlayFont::SegoeUi,
                    14,
                    body_weight,
                    COL_TEXT_PRIMARY,
                );
            }
            bottom = y - 6;
        }
    }
}

impl ChatLayout {
    pub(super) fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.pending = self.pending.saturating_add(1);
    }
}

#[test]
fn prompt_retains_the_longest_suffix_that_fits_with_the_ellipsis() {
    let mut metrics = TextMetrics {
        width: 0,
        px: 15,
        weight: 400,
    };
    let expected = "> …Åx_";
    metrics.width = expected.chars().map(metrics.advances()).sum();
    let input = format!("{}Åx", "W".repeat(90));
    assert_eq!(metrics.prompt(&input), expected);
}

#[test]
fn wrapped_history_and_prompt_use_one_cache_lock_each() {
    let metrics = TextMetrics {
        width: 110,
        px: 15,
        weight: 400,
    };
    let text = "Långa meddelanden med flera ord måste få plats i spelchatten.";
    CACHE_LOCKS.set(0);
    let mut count = 0;
    metrics.rows(text, |_| count += 1);
    assert!(count > 1);
    assert_eq!(CACHE_LOCKS.get(), 1);
    let prompt = metrics.prompt(text);
    assert!(prompt.ends_with("._"));
    assert_eq!(CACHE_LOCKS.get(), 2);
}

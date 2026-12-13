//! Flat Industrial (Design #2) Universal Command Palette renderer & interaction controller.
//!
//! - Zero CSS/canvas gradients, zero neon glows; solid flat fills + crisp `1px` borders.
//! - Responsive centered modal layout across 720p, 1080p, 1440p, 4K, and ultrawide (21:9/32:9).
//! - Full keyboard, mouse (click/double-click/hover/wheel), and controller interaction.
//! - Deterministic fingerprint so idle frames skip redundant redraws.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::command_palette::{
    CommandCatalog, CommandPaletteState, CompletionContext, ControllerNavAction, PaletteAction,
    PaletteFilterTab, PalettePrefs, PermissionSnapshot, SearchMatch, suggest_for_chat_input,
};
use crate::overlay_input::{
    VK_A, VK_BACK, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP, VK_V,
};
use crate::overlay_ui::{HitRect, OverlayCanvas, OverlayFont};

// ---- Design #2 Flat Industrial Catalog exact color tokens (zero gradients, zero glow) ----
const PAL_BG_TOPBAR: [u8; 4] = [23, 26, 33, 255]; // #171A21
const PAL_BG_CANVAS: [u8; 4] = [27, 34, 44, 255]; // #1B222C
const PAL_BG_SURFACE: [u8; 4] = [35, 44, 57, 255]; // #232C39
const PAL_BG_HOVER: [u8; 4] = [42, 53, 69, 255]; // #2A3545
const PAL_BG_INSET: [u8; 4] = [17, 22, 30, 255]; // #11161E
const PAL_BORDER: [u8; 4] = [46, 58, 75, 255]; // #2E3A4B
const PAL_BORDER_SUBTLE: [u8; 4] = [35, 44, 58, 255]; // #232C3A
const PAL_TEXT_PRIMARY: [u8; 4] = [240, 244, 248, 255]; // #F0F4F8
const PAL_TEXT_SECONDARY: [u8; 4] = [154, 176, 196, 255]; // #9AB0C4
const PAL_TEXT_MUTED: [u8; 4] = [107, 126, 145, 255]; // #6B7E91
const PAL_ACCENT_PLAY: [u8; 4] = [76, 122, 23, 255]; // #4C7A17
const PAL_ACCENT_BLUE: [u8; 4] = [76, 163, 232, 255]; // #4CA3E8
const PAL_STATUS_WARN: [u8; 4] = [224, 163, 38, 255]; // #E0A326
const PAL_STATUS_DANGER: [u8; 4] = [217, 68, 68, 255]; // #D94444
const PAL_TAG_BG: [u8; 4] = [22, 28, 36, 255]; // #161C24

const VK_TAB: u32 = 0x09;
const VK_PRIOR: u32 = 0x21; // Page Up
const VK_NEXT: u32 = 0x22; // Page Down
const VK_LEFT: u32 = 0x25;
const VK_RIGHT: u32 = 0x27;
const VK_D: u32 = 0x44;

const ROW_HEIGHT: i32 = 38;
const MAX_VISIBLE_SUGGESTION_CHIPS: usize = 6;

/// Interactive hit target recorded during the last palette frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaletteHitAction {
    Close,
    Tab(PaletteFilterTab),
    SelectRow(usize),
    ToggleFavorite { resource: String, command: String },
    ApplySuggestion(String),
    FillExample(String),
    ExecuteSelected,
}

/// Input event dispatched into [`PaletteOverlayView::handle_input`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaletteOverlayInput {
    KeyDown {
        vk: u32,
        ctrl: bool,
        shift: bool,
    },
    TextChar(char),
    Paste(String),
    MouseMove {
        x: i32,
        y: i32,
    },
    MouseClick {
        x: i32,
        y: i32,
    },
    MouseDoubleClick {
        x: i32,
        y: i32,
    },
    MouseWheel {
        delta: i32,
    },
    Controller(ControllerNavAction),
}

/// Result of handling one input event on the Command Palette overlay.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PaletteInputOutcome {
    pub consumed: bool,
    pub action: Option<PaletteAction>,
    pub closed: bool,
    pub dirty: bool,
}

/// Stateful renderer & hit-test cache for the Universal Command Palette overlay.
#[derive(Clone, Debug, Default)]
pub struct PaletteOverlayView {
    panel_rect: Option<HitRect>,
    hit_rects: Vec<(HitRect, PaletteHitAction)>,
    hover_x: i32,
    hover_y: i32,
    visible_rows: usize,
    last_fingerprint: Option<u64>,
}

impl PaletteOverlayView {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn panel_rect(&self) -> Option<HitRect> {
        self.panel_rect
    }

    pub fn visible_rows(&self) -> usize {
        self.visible_rows.max(1)
    }

    pub fn hit_rects(&self) -> &[(HitRect, PaletteHitAction)] {
        &self.hit_rects
    }

    /// Returns the first rendered favorite-star hit rect, if any row is visible.
    pub fn first_star_rect(&self) -> Option<HitRect> {
        self.hit_rects.iter().find_map(|(r, act)| {
            matches!(act, PaletteHitAction::ToggleFavorite { .. }).then_some(*r)
        })
    }

    /// Returns a deterministic content fingerprint for dirty-frame skipping.
    pub fn compute_fingerprint(
        &self,
        canvas_w: u32,
        canvas_h: u32,
        state: &CommandPaletteState,
        catalog: &CommandCatalog,
        perms: &PermissionSnapshot,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        canvas_w.hash(&mut h);
        canvas_h.hash(&mut h);
        state.is_open().hash(&mut h);
        state.query().hash(&mut h);
        state.select_all_active().hash(&mut h);
        state.filter_tab().hash(&mut h);
        state.selected_idx().hash(&mut h);
        state.scroll_offset().hash(&mut h);
        state.suggestion_idx().hash(&mut h);
        state.last_error().hash(&mut h);
        catalog.revision().hash(&mut h);
        perms.permission_epoch.hash(&mut h);
        state.prefs.favorites().len().hash(&mut h);
        state.prefs.recent().len().hash(&mut h);
        self.hover_x.hash(&mut h);
        self.hover_y.hash(&mut h);
        h.finish()
    }

    /// Renders the palette if dirty or forced, returning `true` when pixels were updated.
    pub fn render_if_dirty(
        &mut self,
        canvas: &mut OverlayCanvas,
        state: &CommandPaletteState,
        catalog: &CommandCatalog,
        perms: &PermissionSnapshot,
        ctx: &CompletionContext,
        force: bool,
    ) -> bool {
        if !state.is_open() {
            let changed = self.last_fingerprint.take().is_some();
            self.panel_rect = None;
            self.hit_rects.clear();
            return changed;
        }
        let fp = self.compute_fingerprint(canvas.width, canvas.height, state, catalog, perms);
        if !force && self.last_fingerprint == Some(fp) {
            return false;
        }
        self.render(canvas, state, catalog, perms, ctx);
        true
    }

    /// Draws the Universal Command Palette modal onto `canvas` and updates interactive hit rects.
    pub fn render(
        &mut self,
        canvas: &mut OverlayCanvas,
        state: &CommandPaletteState,
        catalog: &CommandCatalog,
        perms: &PermissionSnapshot,
        ctx: &CompletionContext,
    ) -> u64 {
        self.hit_rects.clear();
        if !state.is_open() {
            self.panel_rect = None;
            self.last_fingerprint = None;
            return 0;
        }

        let vw = canvas.width as i32;
        let vh = canvas.height as i32;
        if vw < 320 || vh < 240 {
            self.panel_rect = None;
            return 0;
        }

        // Responsive modal box: centered and bounded on 21:9/32:9 ultrawide, compact on 720p.
        let panel_w = (vw - 48).clamp(320, 780);
        let panel_h = (vh - 80).clamp(260, 560);
        let px = (vw - panel_w) / 2;
        let py = ((vh - panel_h) / 3).max(20).min(vh - panel_h - 20);
        let panel = HitRect::new(px, py, panel_w, panel_h);
        self.panel_rect = Some(panel);

        // Panel shell (solid flat fills + crisp 1px border, zero gradients/glows).
        canvas.fill_rect(px, py, panel_w, panel_h, PAL_BG_CANVAS);
        canvas.stroke_rect(px, py, panel_w, panel_h, 1, PAL_BORDER);

        // 1. Topbar (38px): Title, Filter Tabs, Close button.
        let topbar_h = 38;
        canvas.fill_rect(px + 1, py + 1, panel_w - 2, topbar_h, PAL_BG_TOPBAR);
        canvas.fill_rect(px + 1, py + topbar_h, panel_w - 2, 1, PAL_BORDER);
        canvas.draw_text_clipped(
            px + 14,
            py + 10,
            180,
            "Command Palette",
            OverlayFont::SegoeUi,
            15,
            700,
            PAL_TEXT_PRIMARY,
        );

        let mut tab_x = px + 188;
        for tab in PaletteFilterTab::ALL {
            let tab_w = 78;
            let tab_rect = HitRect::new(tab_x, py + 5, tab_w, 28);
            let active = state.filter_tab() == tab;
            let hovered = tab_rect.contains(self.hover_x, self.hover_y);
            let bg = if active {
                PAL_BG_SURFACE
            } else if hovered {
                PAL_BG_HOVER
            } else {
                PAL_BG_TOPBAR
            };
            canvas.fill_rect(tab_rect.x, tab_rect.y, tab_rect.w, tab_rect.h, bg);
            if active {
                canvas.fill_rect(
                    tab_rect.x,
                    tab_rect.y + tab_rect.h - 2,
                    tab_rect.w,
                    2,
                    PAL_ACCENT_BLUE,
                );
            }
            canvas.draw_text_clipped(
                tab_rect.x + 10,
                tab_rect.y + 6,
                tab_rect.w - 14,
                tab.label(),
                OverlayFont::SegoeUi,
                13,
                if active { 700 } else { 500 },
                if active {
                    PAL_TEXT_PRIMARY
                } else {
                    PAL_TEXT_SECONDARY
                },
            );
            self.hit_rects.push((tab_rect, PaletteHitAction::Tab(tab)));
            tab_x += tab_w + 6;
        }

        let close_rect = HitRect::new(px + panel_w - 72, py + 7, 60, 24);
        let close_bg = if close_rect.contains(self.hover_x, self.hover_y) {
            PAL_BG_HOVER
        } else {
            PAL_BG_SURFACE
        };
        canvas.fill_rect(close_rect.x, close_rect.y, close_rect.w, close_rect.h, close_bg);
        canvas.stroke_rect(
            close_rect.x,
            close_rect.y,
            close_rect.w,
            close_rect.h,
            1,
            PAL_BORDER,
        );
        canvas.draw_text_clipped(
            close_rect.x + 12,
            close_rect.y + 4,
            close_rect.w - 16,
            "Close",
            OverlayFont::SegoeUi,
            12,
            600,
            PAL_TEXT_SECONDARY,
        );
        self.hit_rects.push((close_rect, PaletteHitAction::Close));

        // 2. Search input well (42px).
        let search_y = py + topbar_h + 10;
        let search_h = 34;
        let search_x = px + 14;
        let search_w = panel_w - 28;
        canvas.fill_rect(search_x, search_y, search_w, search_h, PAL_BG_INSET);
        canvas.stroke_rect(search_x, search_y, search_w, search_h, 1, PAL_ACCENT_BLUE);

        if state.query().is_empty() {
            canvas.draw_text_clipped(
                search_x + 10,
                search_y + 8,
                search_w - 20,
                "Search commands, @resource, or type /command args...",
                OverlayFont::SegoeUi,
                14,
                400,
                PAL_TEXT_MUTED,
            );
        } else {
            let prompt = format!("{}_", state.query());
            let bg_sel = if state.select_all_active() {
                Some(PAL_BG_HOVER)
            } else {
                None
            };
            if let Some(sel_col) = bg_sel {
                canvas.fill_rect(search_x + 6, search_y + 5, search_w - 12, search_h - 10, sel_col);
            }
            canvas.draw_text_clipped(
                search_x + 10,
                search_y + 8,
                search_w - 20,
                &prompt,
                OverlayFont::Consolas,
                14,
                500,
                PAL_TEXT_PRIMARY,
            );
        }

        // Compute matches and selected detail.
        let results = state.visible_results(catalog, perms);
        let selected_idx = if results.is_empty() {
            0
        } else {
            state.selected_idx().min(results.len() - 1)
        };
        let selected_match = results.get(selected_idx);

        // Optional inline validation/permission error bar.
        let mut body_y = search_y + search_h + 8;
        if let Some(err) = state.last_error() {
            let err_h = 26;
            canvas.fill_rect(px + 14, body_y, panel_w - 28, err_h, PAL_BG_SURFACE);
            canvas.fill_rect(px + 14, body_y, 3, err_h, PAL_STATUS_DANGER);
            canvas.stroke_rect(px + 14, body_y, panel_w - 28, err_h, 1, PAL_STATUS_DANGER);
            canvas.draw_text_clipped(
                px + 24,
                body_y + 5,
                panel_w - 48,
                err,
                OverlayFont::SegoeUi,
                13,
                600,
                PAL_TEXT_PRIMARY,
            );
            body_y += err_h + 6;
        }

        // 3. Footer (30px) + Detail inspector pane (128px) at bottom; Command list fills remaining height.
        let footer_h = 30;
        let detail_h = if panel_h >= 400 { 132 } else { 96 };
        let footer_y = py + panel_h - footer_h;
        let detail_y = footer_y - detail_h;
        let list_h = (detail_y - body_y - 6).max(ROW_HEIGHT);

        let vis_rows = ((list_h / ROW_HEIGHT) as usize).max(1);
        self.visible_rows = vis_rows;

        // Command results list container.
        let list_x = px + 14;
        let list_w = panel_w - 28;
        canvas.fill_rect(list_x, body_y, list_w, list_h, PAL_BG_SURFACE);
        canvas.stroke_rect(list_x, body_y, list_w, list_h, 1, PAL_BORDER);

        if results.is_empty() {
            let empty_msg = match state.filter_tab() {
                PaletteFilterTab::Favorites => "No favorite commands available.",
                PaletteFilterTab::Recent => "No recently used commands available.",
                PaletteFilterTab::All => "No matching commands found.",
            };
            canvas.draw_text_clipped(
                list_x + 14,
                body_y + 12,
                list_w - 28,
                empty_msg,
                OverlayFont::SegoeUi,
                14,
                500,
                PAL_TEXT_MUTED,
            );
        } else {
            let max_scroll = results.len().saturating_sub(vis_rows);
            let scroll = state.scroll_offset().min(max_scroll);
            for (slot, (abs_idx, item)) in results
                .iter()
                .enumerate()
                .skip(scroll)
                .take(vis_rows)
                .enumerate()
            {
                let ry = body_y + (slot as i32) * ROW_HEIGHT;
                let row_rect = HitRect::new(list_x + 1, ry + 1, list_w - 2, ROW_HEIGHT - 1);
                let is_selected = abs_idx == selected_idx;
                let is_hovered = row_rect.contains(self.hover_x, self.hover_y);

                let row_bg = if is_selected {
                    PAL_BG_HOVER
                } else if is_hovered {
                    PAL_BG_CANVAS
                } else if slot % 2 == 1 {
                    PAL_BG_TOPBAR
                } else {
                    PAL_BG_SURFACE
                };
                canvas.fill_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, row_bg);
                if is_selected {
                    canvas.fill_rect(row_rect.x, row_rect.y, 3, row_rect.h, PAL_ACCENT_BLUE);
                }
                canvas.fill_rect(
                    row_rect.x,
                    row_rect.y + row_rect.h - 1,
                    row_rect.w,
                    1,
                    PAL_BORDER_SUBTLE,
                );

                // Favorite toggle button (left side of row).
                let star_rect = HitRect::new(row_rect.x + 8, row_rect.y + 7, 24, 24);
                canvas.fill_rect(star_rect.x, star_rect.y, star_rect.w, star_rect.h, PAL_TAG_BG);
                canvas.stroke_rect(
                    star_rect.x,
                    star_rect.y,
                    star_rect.w,
                    star_rect.h,
                    1,
                    if item.is_favorite {
                        PAL_STATUS_WARN
                    } else {
                        PAL_BORDER
                    },
                );
                canvas.draw_text_clipped(
                    star_rect.x + 7,
                    star_rect.y + 4,
                    14,
                    if item.is_favorite { "*" } else { "+" },
                    OverlayFont::Consolas,
                    14,
                    700,
                    if item.is_favorite {
                        PAL_STATUS_WARN
                    } else {
                        PAL_TEXT_MUTED
                    },
                );
                self.hit_rects.push((
                    star_rect,
                    PaletteHitAction::ToggleFavorite {
                        resource: item.entry.resource.clone(),
                        command: item.entry.name.clone(),
                    },
                ));

                // Command syntax & description.
                let text_x = star_rect.x + star_rect.w + 10;
                let badge_area_w = 190;
                let cmd_w = (row_rect.w - (text_x - row_rect.x) - badge_area_w).max(80);
                let title = if item.has_duplicate_name {
                    format!("/{}:{}", item.entry.resource, item.entry.name)
                } else {
                    format!("/{}", item.entry.name)
                };
                canvas.draw_text_clipped(
                    text_x,
                    row_rect.y + 3,
                    cmd_w,
                    &title,
                    OverlayFont::Consolas,
                    14,
                    700,
                    PAL_TEXT_PRIMARY,
                );
                let desc = if item.entry.description.is_empty() {
                    item.entry.usage.as_str()
                } else {
                    item.entry.description.as_str()
                };
                canvas.draw_text_clipped(
                    text_x,
                    row_rect.y + 20,
                    cmd_w,
                    desc,
                    OverlayFont::SegoeUi,
                    12,
                    400,
                    PAL_TEXT_SECONDARY,
                );

                // Resource & status badges on the right side of the row.
                let mut right_x = row_rect.x + row_rect.w - 8;
                let res_label = format!("[{}]", item.entry.resource);
                let res_w = 112;
                right_x -= res_w;
                canvas.fill_rect(right_x, row_rect.y + 9, res_w, 20, PAL_TAG_BG);
                canvas.stroke_rect(right_x, row_rect.y + 9, res_w, 20, 1, PAL_BORDER);
                canvas.draw_text_clipped(
                    right_x + 6,
                    row_rect.y + 12,
                    res_w - 10,
                    &res_label,
                    OverlayFont::Consolas,
                    11,
                    500,
                    PAL_TEXT_SECONDARY,
                );

                if item.entry.restricted {
                    let adm_w = 54;
                    right_x -= adm_w + 6;
                    canvas.fill_rect(right_x, row_rect.y + 9, adm_w, 20, PAL_TAG_BG);
                    canvas.stroke_rect(right_x, row_rect.y + 9, adm_w, 20, 1, PAL_STATUS_WARN);
                    canvas.draw_text_clipped(
                        right_x + 6,
                        row_rect.y + 12,
                        adm_w - 10,
                        "ADMIN",
                        OverlayFont::SegoeUi,
                        11,
                        700,
                        PAL_STATUS_WARN,
                    );
                } else if item.has_duplicate_name {
                    let dup_w = 60;
                    right_x -= dup_w + 6;
                    canvas.fill_rect(right_x, row_rect.y + 9, dup_w, 20, PAL_TAG_BG);
                    canvas.stroke_rect(right_x, row_rect.y + 9, dup_w, 20, 1, PAL_ACCENT_BLUE);
                    canvas.draw_text_clipped(
                        right_x + 6,
                        row_rect.y + 12,
                        dup_w - 10,
                        "SHARED",
                        OverlayFont::SegoeUi,
                        11,
                        700,
                        PAL_ACCENT_BLUE,
                    );
                }

                // Register row selection rect AFTER star rect? No: hit-testing checks first match,
                // so pushing row rect after star rect guarantees star clicks win!
                self.hit_rects
                    .push((row_rect, PaletteHitAction::SelectRow(abs_idx)));
            }
        }

        // 4. Detail inspector pane (usage, examples, live argument suggestion chips, Run button).
        self.render_detail_pane(
            canvas,
            HitRect::new(px + 14, detail_y, panel_w - 28, detail_h - 6),
            selected_match,
            state,
            catalog,
            perms,
            ctx,
        );

        // 5. Footer bar with keyboard + controller prompts & match count.
        canvas.fill_rect(px + 1, footer_y, panel_w - 2, footer_h - 1, PAL_BG_TOPBAR);
        canvas.fill_rect(px + 1, footer_y, panel_w - 2, 1, PAL_BORDER);
        let footer_hints = format!(
            "{} commands   |   Enter / A Run   |   Tab / Y Complete   |   Ctrl+D / X Favorite   |   Esc / B Close",
            results.len()
        );
        canvas.draw_text_clipped(
            px + 14,
            footer_y + 8,
            panel_w - 28,
            &footer_hints,
            OverlayFont::SegoeUi,
            12,
            500,
            PAL_TEXT_MUTED,
        );

        let fp = self.compute_fingerprint(canvas.width, canvas.height, state, catalog, perms);
        self.last_fingerprint = Some(fp);
        fp
    }

    #[allow(clippy::too_many_arguments)]
    fn render_detail_pane(
        &mut self,
        canvas: &mut OverlayCanvas,
        rect: HitRect,
        selected: Option<&SearchMatch>,
        state: &CommandPaletteState,
        catalog: &CommandCatalog,
        perms: &PermissionSnapshot,
        ctx: &CompletionContext,
    ) {
        canvas.fill_rect(rect.x, rect.y, rect.w, rect.h, PAL_BG_TOPBAR);
        canvas.stroke_rect(rect.x, rect.y, rect.w, rect.h, 1, PAL_BORDER);

        let Some(item) = selected else {
            canvas.draw_text_clipped(
                rect.x + 12,
                rect.y + 12,
                rect.w - 24,
                "Select a command to inspect usage, examples, and argument suggestions.",
                OverlayFont::SegoeUi,
                13,
                400,
                PAL_TEXT_MUTED,
            );
            return;
        };

        // Run CTA button (Design #2 --accent-play #4C7A17 + --text-primary WCAG AA).
        let run_rect = HitRect::new(rect.x + rect.w - 86, rect.y + 10, 74, 26);
        canvas.fill_rect(run_rect.x, run_rect.y, run_rect.w, run_rect.h, PAL_ACCENT_PLAY);
        canvas.stroke_rect(run_rect.x, run_rect.y, run_rect.w, run_rect.h, 1, PAL_BORDER);
        canvas.draw_text_clipped(
            run_rect.x + 22,
            run_rect.y + 5,
            run_rect.w - 24,
            "Run",
            OverlayFont::SegoeUi,
            13,
            700,
            PAL_TEXT_PRIMARY,
        );
        self.hit_rects
            .push((run_rect, PaletteHitAction::ExecuteSelected));

        let header_w = (rect.w - 110).max(80);
        let usage_line = format!(
            "Usage: {}   ({} / {})",
            item.entry.usage,
            item.entry.scope.label(),
            item.entry.category
        );
        canvas.draw_text_clipped(
            rect.x + 12,
            rect.y + 10,
            header_w,
            &usage_line,
            OverlayFont::Consolas,
            13,
            700,
            PAL_TEXT_PRIMARY,
        );

        let desc_line = if item.entry.description.is_empty() {
            "No description provided by resource."
        } else {
            item.entry.description.as_str()
        };
        canvas.draw_text_clipped(
            rect.x + 12,
            rect.y + 30,
            header_w,
            desc_line,
            OverlayFont::SegoeUi,
            13,
            400,
            PAL_TEXT_SECONDARY,
        );

        // Live argument suggestion chips (clickable + Tab-completable).
        let suggestions = state.argument_suggestions(catalog, perms, ctx);
        let chip_y = rect.y + 54;
        if !suggestions.is_empty() {
            canvas.draw_text_clipped(
                rect.x + 12,
                chip_y + 4,
                84,
                "Suggestions:",
                OverlayFont::SegoeUi,
                12,
                600,
                PAL_TEXT_MUTED,
            );
            let mut cx = rect.x + 98;
            let active_sug = state.suggestion_idx().min(suggestions.len().saturating_sub(1));
            for (sug_i, sug) in suggestions.iter().take(MAX_VISIBLE_SUGGESTION_CHIPS).enumerate() {
                let cw = ((sug.label.chars().count() as i32) * 7 + 16).clamp(52, 160);
                if cx + cw > rect.x + rect.w - 10 {
                    break;
                }
                let chip_rect = HitRect::new(cx, chip_y, cw, 22);
                let hovered = chip_rect.contains(self.hover_x, self.hover_y);
                let is_active = sug_i == active_sug;
                canvas.fill_rect(
                    chip_rect.x,
                    chip_rect.y,
                    chip_rect.w,
                    chip_rect.h,
                    if hovered || is_active {
                        PAL_BG_HOVER
                    } else {
                        PAL_BG_SURFACE
                    },
                );
                canvas.stroke_rect(
                    chip_rect.x,
                    chip_rect.y,
                    chip_rect.w,
                    chip_rect.h,
                    1,
                    if is_active { PAL_ACCENT_BLUE } else { PAL_BORDER },
                );
                canvas.draw_text_clipped(
                    chip_rect.x + 7,
                    chip_rect.y + 4,
                    chip_rect.w - 12,
                    &sug.label,
                    OverlayFont::Consolas,
                    12,
                    500,
                    PAL_TEXT_PRIMARY,
                );
                self.hit_rects.push((
                    chip_rect,
                    PaletteHitAction::ApplySuggestion(sug.insert_text.clone()),
                ));
                cx += cw + 6;
            }
        } else if !item.entry.examples.is_empty() {
            canvas.draw_text_clipped(
                rect.x + 12,
                chip_y + 4,
                74,
                "Examples:",
                OverlayFont::SegoeUi,
                12,
                600,
                PAL_TEXT_MUTED,
            );
            let mut cx = rect.x + 88;
            for ex in item.entry.examples.iter().take(3) {
                let cw = ((ex.chars().count() as i32) * 7 + 16).clamp(64, 210);
                if cx + cw > rect.x + rect.w - 10 {
                    break;
                }
                let ex_rect = HitRect::new(cx, chip_y, cw, 22);
                let hovered = ex_rect.contains(self.hover_x, self.hover_y);
                canvas.fill_rect(
                    ex_rect.x,
                    ex_rect.y,
                    ex_rect.w,
                    ex_rect.h,
                    if hovered { PAL_BG_HOVER } else { PAL_BG_SURFACE },
                );
                canvas.stroke_rect(ex_rect.x, ex_rect.y, ex_rect.w, ex_rect.h, 1, PAL_BORDER);
                canvas.draw_text_clipped(
                    ex_rect.x + 7,
                    ex_rect.y + 4,
                    ex_rect.w - 12,
                    ex,
                    OverlayFont::Consolas,
                    12,
                    500,
                    PAL_TEXT_SECONDARY,
                );
                self.hit_rects
                    .push((ex_rect, PaletteHitAction::FillExample(ex.clone())));
                cx += cw + 6;
            }
        }

        // Bottom argument signature line (if detail pane has room).
        if rect.h >= 110 && !item.entry.args.is_empty() {
            let arg_summary: Vec<String> = item
                .entry
                .args
                .iter()
                .map(|a| format!("{}: {}", a.syntax_token(), a.description))
                .collect();
            canvas.draw_text_clipped(
                rect.x + 12,
                rect.y + 84,
                rect.w - 24,
                &arg_summary.join("   |   "),
                OverlayFont::SegoeUi,
                12,
                400,
                PAL_TEXT_MUTED,
            );
        }
    }

    /// Processes keyboard, mouse, or controller input against the Command Palette overlay.
    pub fn handle_input(
        &mut self,
        state: &mut CommandPaletteState,
        catalog: &CommandCatalog,
        perms: &PermissionSnapshot,
        ctx: &CompletionContext,
        input: PaletteOverlayInput,
        now_unix: u64,
    ) -> PaletteInputOutcome {
        if let PaletteOverlayInput::Controller(ControllerNavAction::TogglePalette) = input {
            state.toggle();
            return PaletteInputOutcome {
                consumed: true,
                action: None,
                closed: !state.is_open(),
                dirty: true,
            };
        }

        if !state.is_open() {
            return PaletteInputOutcome::default();
        }

        let results_len = state.visible_results(catalog, perms).len();
        let vis_rows = self.visible_rows();

        match input {
            PaletteOverlayInput::KeyDown { vk, ctrl, shift } => match vk {
                VK_ESCAPE => {
                    state.close();
                    PaletteInputOutcome {
                        consumed: true,
                        action: None,
                        closed: true,
                        dirty: true,
                    }
                }
                VK_UP => {
                    state.move_up(results_len, vis_rows);
                    state.pin_selected_match(catalog, perms);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_DOWN => {
                    state.move_down(results_len, vis_rows);
                    state.pin_selected_match(catalog, perms);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_PRIOR => {
                    for _ in 0..vis_rows {
                        state.move_up(results_len, vis_rows);
                    }
                    state.pin_selected_match(catalog, perms);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_NEXT => {
                    for _ in 0..vis_rows {
                        state.move_down(results_len, vis_rows);
                    }
                    state.pin_selected_match(catalog, perms);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_LEFT => {
                    let changed = state.select_prev_suggestion(catalog, perms, ctx);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: changed,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_RIGHT => {
                    let changed = state.select_next_suggestion(catalog, perms, ctx);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: changed,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_TAB => {
                    let changed = if shift {
                        state.autocomplete_prev(catalog, perms, ctx)
                    } else {
                        state.autocomplete_next(catalog, perms, ctx)
                    };
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: changed,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_BACK => {
                    state.backspace();
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_RETURN => match state.execute_current(catalog, perms, now_unix) {
                    Ok(action) => PaletteInputOutcome {
                        consumed: true,
                        action: Some(action),
                        closed: true,
                        dirty: true,
                    },
                    Err(_) => PaletteInputOutcome {
                        consumed: true,
                        action: None,
                        closed: false,
                        dirty: true,
                    },
                },
                VK_A if ctrl => {
                    state.mark_select_all();
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_D if ctrl => {
                    let changed = state.toggle_selected_favorite(catalog, perms).is_some();
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: changed,
                        ..PaletteInputOutcome::default()
                    }
                }
                VK_V if ctrl => PaletteInputOutcome {
                    consumed: true,
                    ..PaletteInputOutcome::default()
                },
                _ => PaletteInputOutcome {
                    consumed: true,
                    ..PaletteInputOutcome::default()
                },
            },
            PaletteOverlayInput::TextChar(ch) => {
                state.push_char(ch);
                PaletteInputOutcome {
                    consumed: true,
                    dirty: true,
                    ..PaletteInputOutcome::default()
                }
            }
            PaletteOverlayInput::Paste(raw) => {
                state.paste(&raw);
                PaletteInputOutcome {
                    consumed: true,
                    dirty: true,
                    ..PaletteInputOutcome::default()
                }
            }
            PaletteOverlayInput::MouseMove { x, y } => {
                let moved = self.hover_x != x || self.hover_y != y;
                self.hover_x = x;
                self.hover_y = y;
                PaletteInputOutcome {
                    consumed: true,
                    dirty: moved,
                    ..PaletteInputOutcome::default()
                }
            }
            PaletteOverlayInput::MouseWheel { delta } => {
                let step = if delta > 0 {
                    1
                } else if delta < 0 {
                    -1
                } else {
                    0
                };
                state.scroll_wheel(step, results_len, vis_rows);
                PaletteInputOutcome {
                    consumed: true,
                    dirty: step != 0,
                    ..PaletteInputOutcome::default()
                }
            }
            PaletteOverlayInput::MouseClick { x, y } => {
                self.hover_x = x;
                self.hover_y = y;
                if let Some(panel) = self.panel_rect
                    && !panel.contains(x, y)
                {
                    state.close();
                    return PaletteInputOutcome {
                        consumed: true,
                        action: None,
                        closed: true,
                        dirty: true,
                    };
                }
                let hit = self
                    .hit_rects
                    .iter()
                    .find(|(rect, _)| rect.contains(x, y))
                    .map(|(_, action)| action.clone());
                match hit {
                    Some(PaletteHitAction::Close) => {
                        state.close();
                        PaletteInputOutcome {
                            consumed: true,
                            action: None,
                            closed: true,
                            dirty: true,
                        }
                    }
                    Some(PaletteHitAction::Tab(tab)) => {
                        state.set_filter_tab(tab);
                        PaletteInputOutcome {
                            consumed: true,
                            dirty: true,
                            ..PaletteInputOutcome::default()
                        }
                    }
                    Some(PaletteHitAction::ToggleFavorite { resource, command }) => {
                        state.prefs.toggle_favorite(&resource, &command);
                        PaletteInputOutcome {
                            consumed: true,
                            dirty: true,
                            ..PaletteInputOutcome::default()
                        }
                    }
                    Some(PaletteHitAction::SelectRow(idx)) => {
                        state.select_row(idx, results_len, vis_rows);
                        state.pin_selected_match(catalog, perms);
                        PaletteInputOutcome {
                            consumed: true,
                            dirty: true,
                            ..PaletteInputOutcome::default()
                        }
                    }
                    Some(PaletteHitAction::ApplySuggestion(text)) => {
                        state.apply_argument_suggestion(catalog, perms, &text);
                        PaletteInputOutcome {
                            consumed: true,
                            dirty: true,
                            ..PaletteInputOutcome::default()
                        }
                    }
                    Some(PaletteHitAction::FillExample(ex)) => {
                        state.set_query(ex);
                        PaletteInputOutcome {
                            consumed: true,
                            dirty: true,
                            ..PaletteInputOutcome::default()
                        }
                    }
                    Some(PaletteHitAction::ExecuteSelected) => {
                        match state.execute_current(catalog, perms, now_unix) {
                            Ok(action) => PaletteInputOutcome {
                                consumed: true,
                                action: Some(action),
                                closed: true,
                                dirty: true,
                            },
                            Err(_) => PaletteInputOutcome {
                                consumed: true,
                                dirty: true,
                                ..PaletteInputOutcome::default()
                            },
                        }
                    }
                    None => PaletteInputOutcome {
                        consumed: true,
                        ..PaletteInputOutcome::default()
                    },
                }
            }
            PaletteOverlayInput::MouseDoubleClick { x, y } => {
                let hit = self
                    .hit_rects
                    .iter()
                    .find(|(rect, _)| rect.contains(x, y))
                    .map(|(_, action)| action.clone());
                if let Some(PaletteHitAction::SelectRow(idx)) = hit {
                    state.select_row(idx, results_len, vis_rows);
                    state.pin_selected_match(catalog, perms);
                    return match state.execute_current(catalog, perms, now_unix) {
                        Ok(action) => PaletteInputOutcome {
                            consumed: true,
                            action: Some(action),
                            closed: true,
                            dirty: true,
                        },
                        Err(_) => PaletteInputOutcome {
                            consumed: true,
                            dirty: true,
                            ..PaletteInputOutcome::default()
                        },
                    };
                }
                PaletteInputOutcome {
                    consumed: true,
                    ..PaletteInputOutcome::default()
                }
            }
            PaletteOverlayInput::Controller(action) => match action {
                ControllerNavAction::TogglePalette => unreachable!(),
                ControllerNavAction::Close => {
                    state.close();
                    PaletteInputOutcome {
                        consumed: true,
                        closed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                ControllerNavAction::MoveUp => {
                    state.move_up(results_len, vis_rows);
                    state.pin_selected_match(catalog, perms);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                ControllerNavAction::MoveDown => {
                    state.move_down(results_len, vis_rows);
                    state.pin_selected_match(catalog, perms);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                ControllerNavAction::PrevTab => {
                    state.prev_filter_tab();
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                ControllerNavAction::NextTab => {
                    state.next_filter_tab();
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: true,
                        ..PaletteInputOutcome::default()
                    }
                }
                ControllerNavAction::Autocomplete => {
                    let changed = state.autocomplete_next(catalog, perms, ctx);
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: changed,
                        ..PaletteInputOutcome::default()
                    }
                }
                ControllerNavAction::ToggleFavorite => {
                    let changed = state.toggle_selected_favorite(catalog, perms).is_some();
                    PaletteInputOutcome {
                        consumed: true,
                        dirty: changed,
                        ..PaletteInputOutcome::default()
                    }
                }
                ControllerNavAction::Execute => {
                    match state.execute_current(catalog, perms, now_unix) {
                        Ok(act) => PaletteInputOutcome {
                            consumed: true,
                            action: Some(act),
                            closed: true,
                            dirty: true,
                        },
                        Err(_) => PaletteInputOutcome {
                            consumed: true,
                            dirty: true,
                            ..PaletteInputOutcome::default()
                        },
                    }
                }
            },
        }
    }
}

/// Renders a compact Flat Industrial command/argument autocomplete popup anchored to the
/// in-world chat input bar whenever `chat_input` starts with `/`.
///
/// Returns the rendered height in logical pixels (`0` when no suggestions apply).
#[allow(clippy::too_many_arguments)]
pub fn render_chat_autocomplete_popup(
    canvas: &mut OverlayCanvas,
    x: i32,
    y: i32,
    width: i32,
    chat_input: &str,
    catalog: &CommandCatalog,
    perms: &PermissionSnapshot,
    prefs: &PalettePrefs,
    ctx: &CompletionContext,
) -> i32 {
    if width < 140 {
        return 0;
    }
    let suggestions = suggest_for_chat_input(catalog, perms, prefs, ctx, chat_input, 5);
    if suggestions.is_empty() {
        return 0;
    }
    let row_h = 24;
    let total_h = (suggestions.len() as i32) * row_h + 6;
    if y + total_h > canvas.height as i32 - 8 {
        return 0;
    }
    canvas.fill_rect(x, y, width, total_h, PAL_BG_CANVAS);
    canvas.stroke_rect(x, y, width, total_h, 1, PAL_BORDER);
    for (idx, sug) in suggestions.iter().enumerate() {
        let ry = y + 3 + (idx as i32) * row_h;
        if idx == 0 {
            canvas.fill_rect(x + 1, ry, width - 2, row_h, PAL_BG_HOVER);
            canvas.fill_rect(x + 1, ry, 2, row_h, PAL_ACCENT_BLUE);
        } else if idx % 2 == 1 {
            canvas.fill_rect(x + 1, ry, width - 2, row_h, PAL_BG_TOPBAR);
        }
        let left_w = (width / 2).max(80);
        canvas.draw_text_clipped(
            x + 10,
            ry + 4,
            left_w - 14,
            &sug.display,
            OverlayFont::Consolas,
            12,
            600,
            PAL_TEXT_PRIMARY,
        );
        canvas.draw_text_clipped(
            x + left_w,
            ry + 4,
            width - left_w - 10,
            &sug.detail,
            OverlayFont::SegoeUi,
            12,
            400,
            PAL_TEXT_SECONDARY,
        );
    }
    total_h
}

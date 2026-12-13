//! AmericasM 2.0 — Mashup C (Slim Sidebar + Breathing Hero + Calm Patch Notes) visual system.
//!
//! Official AmericasM Design #2 color tokens (`AmericasM-Ops/apps/americasm-masterlist/web/style.css`),
//! WCAG 2.1 contrast helpers, Per-Monitor DPI v2 scaling & work-area clamping, pure-Rust
//! on-demand 60 FPS animation state (0.0% idle CPU), and responsive layout geometry across
//! `980x640` through `4K` / ultrawide (`3440x1440`) windows.
//!
//! Zero unsafe code (`#![forbid(unsafe_code)]`) and zero external dependencies.

#![forbid(unsafe_code)]

/// Win32 `COLORREF` (`0x00BBGGRR`) packed from 8-bit RGB components.
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Linearly interpolates two Win32 `COLORREF` (`0x00BBGGRR`) colors by `t` in `0.0..=1.0`.
pub fn lerp_colorref(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let blend = |shift: u32| -> u8 {
        let ca = ((a >> shift) & 0xFF) as f32;
        let cb = ((b >> shift) & 0xFF) as f32;
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u8
    };
    rgb(blend(0), blend(8), blend(16))
}

/// Smooth cubic ease-out curve (`0.0..=1.0` -> `0.0..=1.0`).
pub fn ease_out_cubic(t: f32) -> f32 {
    let clamped = t.clamp(0.0, 1.0);
    let inv = 1.0 - clamped;
    1.0 - inv * inv * inv
}

/// Top bar / dark footer rail background (`#171A21`).
pub const COL_BG_TOPBAR: u32 = rgb(23, 26, 33);
/// Left sidebar rail background (`#161C24`).
pub const COL_BG_SIDEBAR: u32 = rgb(22, 28, 36);
/// Main catalog canvas (`#1B222C`).
pub const COL_BG_CANVAS: u32 = rgb(27, 34, 44);
/// Elevated surface card (`#232C39`).
pub const COL_BG_SURFACE: u32 = rgb(35, 44, 57);
/// Hovered / active surface card (`#2A3545`).
pub const COL_BG_SURFACE_HOVER: u32 = rgb(42, 53, 69);
/// Inset well for inputs, tables, and code/log panels (`#11161E`).
pub const COL_BG_INSET: u32 = rgb(17, 22, 30);
/// Deep dark gradient scrim color layered over full-bleed Hero cover art (`#0E131B`).
pub const COL_HERO_SCRIM: u32 = rgb(14, 19, 27);

/// Subtle tinted pill surfaces harmonized with Design #2 dark cards.
pub const COL_BG_PILL_PLAY: u32 = rgb(30, 46, 23);
pub const COL_BG_PILL_ACCENT: u32 = rgb(24, 44, 63);
pub const COL_BG_PILL_OK: u32 = rgb(23, 48, 38);
pub const COL_BG_PILL_WARN: u32 = rgb(51, 42, 23);
pub const COL_BG_PILL_DANGER: u32 = rgb(56, 28, 31);

/// Crisp 1px primary card and control border (`#2E3A4B`).
pub const COL_BORDER: u32 = rgb(46, 58, 75);
/// Hairline row divider and subtle inner border (`#232C3A`).
pub const COL_BORDER_SUBTLE: u32 = rgb(35, 44, 58);
/// Highlighted border for focused controls and active cards (`#4CA3E8`).
pub const COL_BORDER_ACTIVE: u32 = rgb(76, 163, 232);

/// Primary crisp text (`#F0F4F8`).
pub const COL_TEXT_PRIMARY: u32 = rgb(240, 244, 248);
/// Secondary body text (`#9AB0C4`).
pub const COL_TEXT_SECONDARY: u32 = rgb(154, 176, 196);
/// Legible muted metadata ink (`#93A8BC` — maintains >= 4.5:1 WCAG AA contrast on hover cards).
pub const COL_TEXT_MUTED: u32 = rgb(147, 168, 188);
/// Subtle Design #2 muted accent (`#6B7E91`) for decorative icons/dividers on dark rails.
pub const COL_TEXT_SUBTLE: u32 = rgb(107, 126, 145);
/// Crisp light ink on solid Play (`#5B8E1C`) and Danger (`#D94444`) CTA buttons (`#F0F4F8`).
pub const COL_TEXT_ON_ACCENT: u32 = rgb(240, 244, 248);

/// Signature AmericasM Design #2 Play CTA green (`#5B8E1C`).
pub const COL_ACCENT_PLAY: u32 = rgb(91, 142, 28);
/// Hovered Play CTA green (`#6BA322`).
pub const COL_ACCENT_PLAY_HOVER: u32 = rgb(107, 163, 34);
/// Pressed Play CTA green (`#4C7817`).
pub const COL_ACCENT_PLAY_PRESS: u32 = rgb(76, 120, 23);
/// Bright lime eyebrow / version highlight (`#ADE264` — >11:1 WCAG AAA contrast on dark scrims).
pub const COL_ACCENT_LIME: u32 = rgb(173, 226, 100);
/// Design #2 Info / active blue (`#4CA3E8`).
pub const COL_ACCENT_BLUE: u32 = rgb(76, 163, 232);
/// Design #2 Danger CTA solid button fill (`#D94444`).
pub const COL_ACCENT_DANGER: u32 = rgb(217, 68, 68);
/// Hovered Danger CTA button fill (`#E55858`).
pub const COL_ACCENT_DANGER_HOVER: u32 = rgb(229, 88, 88);

/// Positive / online / ready emerald (`#38B261`).
pub const COL_STATUS_OK: u32 = rgb(56, 178, 97);
/// Warning / favorite / attention amber (`#E0A326`).
pub const COL_STATUS_WARN: u32 = rgb(224, 163, 38);
/// Legible error text on dark surfaces (`#F68B8B` — >= 4.5:1 WCAG AA on `#2A3545`).
pub const COL_STATUS_DANGER: u32 = rgb(246, 139, 139);

/// Default logical client dimensions for the AmericasM 2.0 launcher window (at 96 DPI).
pub const LAUNCHER_CLIENT_W: i32 = 1200;
pub const LAUNCHER_CLIENT_H: i32 = 760;
/// Minimum resizable logical client dimensions (enforced via `WM_GETMINMAXINFO`, clamped to work area).
pub const LAUNCHER_MIN_CLIENT_W: i32 = 960;
pub const LAUNCHER_MIN_CLIENT_H: i32 = 620;

/// Logical width of the slim Mashup C left navigation sidebar rail (at 96 DPI).
pub const SIDEBAR_W: i32 = 204;
/// Mashup C omits the bulky topbar slab so content opens directly onto the calm slate canvas.
pub const CONTENT_HEADER_H: i32 = 0;
/// Home & Settings omit the bulky bottom action footer (0px -> maximum vertical breathing room).
pub const CONTENT_FOOTER_SLIM_H: i32 = 0;
/// Logical height of the action footer bar on Servers & Direct Connect (at 96 DPI).
pub const CONTENT_FOOTER_H: i32 = 58;
/// Standard outer padding inside the content canvas (at 96 DPI).
pub const CONTENT_PAD: i32 = 22;
/// Standard gap between cards and sections (at 96 DPI).
pub const CARD_GAP: i32 = 14;

/// Scales a logical pixel measurement at 96 DPI to `dpi` with nearest-pixel rounding.
pub const fn scale_px(px: i32, dpi: u32) -> i32 {
    let clamped = if dpi < 96 { 96 } else { dpi };
    (px * clamped as i32 + 48) / 96
}

/// Platform-independent rectangle used by pure-Rust layout calculations and tests.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LayoutRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl LayoutRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }

    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }

    pub const fn is_non_empty(self) -> bool {
        self.right > self.left && self.bottom > self.top
    }

    pub const fn contains_rect(self, inner: Self) -> bool {
        inner.left >= self.left
            && inner.top >= self.top
            && inner.right <= self.right
            && inner.bottom <= self.bottom
    }

    pub const fn intersects(self, other: Self) -> bool {
        self.left < other.right
            && self.right > other.left
            && self.top < other.bottom
            && self.bottom > other.top
    }
}

/// Clamps an outer window size `(outer_w, outer_h)` to fit cleanly inside a monitor work area
/// (`rcWork`, excluding taskbar), centering it cleanly without ever overflowing off-screen.
pub fn clamp_outer_to_work_area(outer_w: i32, outer_h: i32, work: LayoutRect) -> LayoutRect {
    let work_w = work.width().max(320);
    let work_h = work.height().max(240);
    let w = outer_w.clamp(320.min(work_w), work_w);
    let h = outer_h.clamp(240.min(work_h), work_h);
    let x = work.left + (work_w - w) / 2;
    let y = work.top + (work_h - h) / 2;
    LayoutRect::new(x, y, w, h)
}

/// Clamps `WM_GETMINMAXINFO` minimum track size so small displays (e.g. `1280x720` at 150% DPI)
/// never enforce a minimum larger than the monitor's usable work area.
pub fn clamp_min_track_to_work_area(min_w: i32, min_h: i32, work: LayoutRect) -> (i32, i32) {
    let max_w = work.width().max(320);
    let max_h = work.height().max(240);
    (min_w.min(max_w), min_h.min(max_h))
}

/// Pure-Rust on-demand 60 FPS animation state for the AmericasM 2.0 launcher.
///
/// Designed for **0.0% idle CPU**: callers only arm a 16 ms Win32 timer while `is_active()` is
/// true and immediately call `KillTimer` once `step(dt)` returns `false`. Respects Windows'
/// `SPI_GETCLIENTAREAANIMATION` preference (`enabled == false` snaps immediately in 0 frames).
#[derive(Clone, Debug)]
pub struct HubAnimator {
    pub enabled: bool,
    hover_t: f32,
    hover_target: f32,
    nav_indicator_y: f32,
    nav_indicator_target_y: f32,
    nav_indicator_init: bool,
    tab_reveal_px: f32,
    scroll_current_px: f32,
    scroll_target_px: f32,
}

impl HubAnimator {
    /// Duration of hover color lerp (~140 ms ease-out).
    pub const HOVER_DURATION_SECS: f32 = 0.14;
    /// Duration of subtle destination switch reveal (~130 ms ease-out).
    pub const TAB_REVEAL_DURATION_SECS: f32 = 0.13;

    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            hover_t: 0.0,
            hover_target: 0.0,
            nav_indicator_y: 0.0,
            nav_indicator_target_y: 0.0,
            nav_indicator_init: false,
            tab_reveal_px: 0.0,
            scroll_current_px: 0.0,
            scroll_target_px: 0.0,
        }
    }

    /// Triggers a smooth ease-out hover highlight whenever the hovered control changes.
    pub fn on_hover_changed(&mut self, has_hover: bool) {
        self.hover_target = if has_hover { 1.0 } else { 0.0 };
        if !self.enabled {
            self.hover_t = self.hover_target;
        } else if has_hover {
            // Start cleanly from subtle tint so transitions feel silky without jarring flashes.
            self.hover_t = 0.18;
        }
    }

    /// Sets the target Y coordinate of the sliding green active-tab indicator in the sidebar.
    pub fn set_nav_indicator_target(&mut self, target_y: f32) {
        self.nav_indicator_target_y = target_y;
        if !self.nav_indicator_init || !self.enabled {
            self.nav_indicator_y = target_y;
            self.nav_indicator_init = true;
        }
    }

    /// Triggers a subtle vertical settle transition (`start_offset_px -> 0`) on tab switch.
    pub fn trigger_tab_reveal(&mut self, start_offset_px: f32) {
        if self.enabled {
            self.tab_reveal_px = start_offset_px.max(0.0);
        } else {
            self.tab_reveal_px = 0.0;
        }
    }

    /// Updates the smooth scroll target for the Home Patch Notes reader.
    pub fn set_scroll_target(&mut self, target_px: i32, snap: bool) {
        let clamped = target_px.max(0) as f32;
        self.scroll_target_px = clamped;
        if snap || !self.enabled {
            self.scroll_current_px = clamped;
        }
    }

    /// Clamps both current and target scroll offsets when content height or window size changes.
    pub fn clamp_scroll(&mut self, max_scroll_px: i32) {
        let max_f = max_scroll_px.max(0) as f32;
        self.scroll_target_px = self.scroll_target_px.clamp(0.0, max_f);
        self.scroll_current_px = self.scroll_current_px.clamp(0.0, max_f);
    }

    /// Current eased hover progress in `0.0..=1.0`.
    pub fn hover_eased(&self) -> f32 {
        ease_out_cubic(self.hover_t)
    }

    /// Current Y coordinate for the sliding active-tab bar (falls back to `fallback_y` before init).
    pub fn nav_indicator_y(&self, fallback_y: i32) -> i32 {
        if self.nav_indicator_init {
            self.nav_indicator_y.round() as i32
        } else {
            fallback_y
        }
    }

    /// Current subtle vertical reveal offset in pixels (`0` when settled).
    pub fn tab_reveal_offset_px(&self) -> i32 {
        self.tab_reveal_px.round() as i32
    }

    /// Current rendered scroll offset in pixels.
    pub fn scroll_px(&self) -> i32 {
        self.scroll_current_px.round() as i32
    }

    /// Current target scroll offset in pixels.
    pub fn scroll_target_px(&self) -> i32 {
        self.scroll_target_px.round() as i32
    }

    /// True if any animation channel has not yet reached its rest state.
    pub fn is_active(&self) -> bool {
        if !self.enabled {
            return false;
        }
        (self.hover_t - self.hover_target).abs() > 0.005
            || (self.nav_indicator_init
                && (self.nav_indicator_y - self.nav_indicator_target_y).abs() > 0.35)
            || self.tab_reveal_px.abs() > 0.25
            || (self.scroll_current_px - self.scroll_target_px).abs() > 0.45
    }

    /// Advances all animations by `dt_secs` (clamped to `<= 0.05s` to resist stalls).
    /// Returns `true` if another frame is needed, or `false` when fully settled (stop timer!).
    pub fn step(&mut self, dt_secs: f32) -> bool {
        if !self.enabled {
            self.hover_t = self.hover_target;
            self.nav_indicator_y = self.nav_indicator_target_y;
            self.tab_reveal_px = 0.0;
            self.scroll_current_px = self.scroll_target_px;
            return false;
        }
        let dt = dt_secs.clamp(0.001, 0.05);

        // 1. Hover color ramp (~140 ms)
        let hover_step = dt / Self::HOVER_DURATION_SECS;
        if self.hover_t < self.hover_target {
            self.hover_t = (self.hover_t + hover_step).min(self.hover_target);
        } else if self.hover_t > self.hover_target {
            self.hover_t = (self.hover_t - hover_step).max(self.hover_target);
        }

        // 2. Sliding active-tab indicator (critically damped exponential approach)
        if self.nav_indicator_init {
            let diff = self.nav_indicator_target_y - self.nav_indicator_y;
            if diff.abs() <= 0.35 {
                self.nav_indicator_y = self.nav_indicator_target_y;
            } else {
                let alpha = 1.0 - (-dt * 24.0).exp();
                self.nav_indicator_y += diff * alpha;
            }
        }

        // 3. Calm tab reveal settle
        if self.tab_reveal_px.abs() <= 0.25 {
            self.tab_reveal_px = 0.0;
        } else {
            let alpha = 1.0 - (-dt * 22.0).exp();
            self.tab_reveal_px *= 1.0 - alpha;
            if self.tab_reveal_px.abs() <= 0.25 {
                self.tab_reveal_px = 0.0;
            }
        }

        // 4. Smooth Patch Notes wheel scroll easing
        let sdiff = self.scroll_target_px - self.scroll_current_px;
        if sdiff.abs() <= 0.45 {
            self.scroll_current_px = self.scroll_target_px;
        } else {
            let alpha = 1.0 - (-dt * 20.0).exp();
            self.scroll_current_px += sdiff * alpha;
        }

        self.is_active()
    }
}

/// Top-level frame split into the slim left navigation rail and responsive content canvas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LauncherShellLayout {
    pub window: LayoutRect,
    pub sidebar: LayoutRect,
    pub sidebar_brand: LayoutRect,
    pub nav_items: [LayoutRect; 4],
    pub sidebar_footer: LayoutRect,
    pub content_header: LayoutRect,
    pub content_body: LayoutRect,
    pub status_slot: LayoutRect,
    pub content_footer: LayoutRect,
}

/// Layout geometry for the Mashup C **Home** destination (Full-Bleed Breathing Hero + Calm Patch Notes).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HomeLayout {
    pub hero_card: LayoutRect,
    pub hero_artwork: LayoutRect,
    pub hero_pills: LayoutRect,
    pub hero_title: LayoutRect,
    pub hero_subtitle: LayoutRect,
    pub hero_actions: LayoutRect,
    pub news_card: LayoutRect,
    pub news_header: LayoutRect,
    pub news_reader: LayoutRect,
}

/// Layout geometry for the **Direct Connect** destination.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectConnectLayout {
    pub connect_card: LayoutRect,
    pub address_box: LayoutRect,
    pub series_s_toggle: LayoutRect,
    pub connect_cta: LayoutRect,
    pub validation_hint: LayoutRect,
    pub recents_header: LayoutRect,
    pub recents_list: LayoutRect,
}

/// Layout geometry for the **Settings & Repair** destination (including 4-pill Preflight readiness).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SettingsLayout {
    pub preflight_strip: LayoutRect,
    pub preflight_pills: [LayoutRect; 4],
    pub install_card: LayoutRect,
    pub options_card: LayoutRect,
    pub diagnostics_card: LayoutRect,
}

/// Layout geometry for the Mashup C v2 **Server Detail Page**.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServerDetailLayout {
    pub back_bar: LayoutRect,
    pub banner: LayoutRect,
    pub icon: LayoutRect,
    pub hero_row: LayoutRect,
    pub about_col: LayoutRect,
    pub info_col: LayoutRect,
}

/// Computes the shell frame (slim sidebar + content body + status slot + footer)
/// for client dimensions `(w, h)` at `dpi`.
pub fn compute_shell_layout(w: i32, h: i32, dpi: u32) -> LauncherShellLayout {
    compute_shell_layout_with_footer(w, h, dpi, CONTENT_FOOTER_H)
}

/// Computes the shell frame with an explicit logical footer height (`CONTENT_FOOTER_SLIM_H` = 0 on
/// Home/Settings, `CONTENT_FOOTER_H` = 58 on Servers/Direct Connect).
pub fn compute_shell_layout_with_footer(
    w: i32,
    h: i32,
    dpi: u32,
    logical_footer_h: i32,
) -> LauncherShellLayout {
    let s = |px: i32| scale_px(px, dpi);
    let sidebar_w = s(SIDEBAR_W).min((w / 3).max(s(148)).min(w.max(1)));
    let header_h = s(CONTENT_HEADER_H);
    let footer_h = if logical_footer_h > 0 {
        s(logical_footer_h).min((h / 3).max(1))
    } else {
        0
    };
    let pad = s(CONTENT_PAD).min((w - sidebar_w).max(0) / 8);
    let top_pad = s(18).min(h / 8);
    let status_h = s(24).min((h / 8).max(1));

    let window = LayoutRect::new(0, 0, w, h);
    let sidebar = LayoutRect::new(0, 0, sidebar_w, h);
    let sidebar_brand = LayoutRect::new(s(16), s(18), (sidebar_w - s(32)).max(1), s(40));

    let nav_top = sidebar_brand.bottom + s(18);
    let nav_h = s(42);
    let nav_gap = s(6);
    let nav_items = [
        LayoutRect::new(s(12), nav_top, (sidebar_w - s(24)).max(1), nav_h),
        LayoutRect::new(
            s(12),
            nav_top + (nav_h + nav_gap),
            (sidebar_w - s(24)).max(1),
            nav_h,
        ),
        LayoutRect::new(
            s(12),
            nav_top + (nav_h + nav_gap) * 2,
            (sidebar_w - s(24)).max(1),
            nav_h,
        ),
        LayoutRect::new(
            s(12),
            nav_top + (nav_h + nav_gap) * 3,
            (sidebar_w - s(24)).max(1),
            nav_h,
        ),
    ];

    let footer_pill_h = s(42);
    let sidebar_footer = LayoutRect::new(
        s(12),
        (h - footer_pill_h - s(16)).max(nav_items[3].bottom + s(12)),
        (sidebar_w - s(24)).max(1),
        footer_pill_h,
    );

    let content_x = sidebar_w;
    let content_w = (w - sidebar_w).max(1);
    let content_header = LayoutRect::new(content_x, 0, content_w, header_h);
    let footer_top = if footer_h > 0 {
        (h - footer_h).max(header_h + status_h + s(32))
    } else {
        h
    };
    let content_footer = LayoutRect::new(content_x, footer_top, content_w, (h - footer_top).max(0));

    // Cap main content column at a crisp centered 1380px logical max width on wide 1440p/4K/ultrawide
    // monitors so typography keeps editorial readability and the 2000px Hero art is always downsampled.
    let inner_avail_w = (content_w - pad * 2).max(1);
    let max_col_w = s(1380);
    let (col_left, col_w) = if w > s(1440) && inner_avail_w > max_col_w {
        (content_x + (content_w - max_col_w) / 2, max_col_w)
    } else {
        (content_x + pad, inner_avail_w)
    };

    let status_bottom_gap = if footer_h > 0 { s(4) } else { s(8) };
    let status_top = (footer_top - status_h - status_bottom_gap).max(header_h + top_pad);
    let status_slot = LayoutRect::new(
        col_left,
        status_top,
        col_w,
        (footer_top - status_top).min(status_h).max(0),
    );
    let body_top = header_h + top_pad;
    let body_bottom = (status_slot.top - s(6)).max(body_top);
    let content_body = LayoutRect::new(
        col_left,
        body_top,
        col_w,
        (body_bottom - body_top).max(1),
    );

    LauncherShellLayout {
        window,
        sidebar,
        sidebar_brand,
        nav_items,
        sidebar_footer,
        content_header,
        content_body,
        status_slot,
        content_footer,
    }
}

/// Computes the Mashup C **Home** view geometry inside `body`:
/// 1. Full-bleed **Breathing Hero Banner** (cover art + smooth dark left scrim + clean vertical CTA stack).
/// 2. Unified **Calm Patch Notes Card** with header release tabs and full-width scrollable notes.
pub fn compute_home_layout(body: LayoutRect, dpi: u32) -> HomeLayout {
    let s = |px: i32| scale_px(px, dpi);
    let gap = s(16);
    let w = body.width().max(1);
    let h = body.height().max(1);

    // Proportional Mashup C Hero height: ~265-285px at 1280x800, bold cinematic 345-370px when
    // maximized at 1080p/1440p/4K, while keeping generous Patch Notes space on compact 720p screens.
    let desired_hero = ((h * 38) / 100).clamp(s(245), s(370));
    let max_fit = (h - s(160)).max(s(164)).min(h);
    let hero_h = desired_hero.min(max_fit).max(s(164).min(h));
    let hero_card = LayoutRect::new(body.left, body.top, w, hero_h);
    let hero_artwork = LayoutRect::new(
        hero_card.left + 1,
        hero_card.top + 1,
        (hero_card.width() - 2).max(1),
        (hero_card.height() - 2).max(1),
    );

    // Vertically center the clean Hero content stack inside the left ~68% of the Hero banner.
    let pad_x = s(30);
    let text_w = ((w * 72) / 100).clamp(s(280).min(w), (w - pad_x * 2).max(1));
    let text_left = hero_card.left + pad_x;

    let eyebrow_h = s(20);
    let title_h = s(42);
    let sub_h = s(24);
    let actions_h = s(44);
    let g1 = s(4);
    let g2 = s(6);
    let g3 = s(18);
    let stack_h = eyebrow_h + g1 + title_h + g2 + sub_h + g3 + actions_h;
    let stack_top = hero_card.top + ((hero_h - stack_h) / 2).max(s(12));

    let hero_pills = LayoutRect::new(text_left, stack_top, text_w, eyebrow_h);
    let hero_title = LayoutRect::new(text_left, hero_pills.bottom + g1, text_w, title_h);
    let hero_subtitle = LayoutRect::new(text_left, hero_title.bottom + g2, text_w, sub_h);
    let hero_actions = LayoutRect::new(text_left, hero_subtitle.bottom + g3, text_w, actions_h);

    let news_top = (hero_card.bottom + gap).min(body.bottom);
    let news_h = (body.bottom - news_top).max(s(64).min(h));
    let news_card = LayoutRect::new(body.left, news_top, w, news_h);

    let hdr_h = s(48).min(news_h.max(1));
    let news_header = LayoutRect::new(news_card.left, news_card.top, w, hdr_h);
    let news_reader = LayoutRect::new(
        news_card.left,
        news_header.bottom,
        w,
        (news_card.bottom - news_header.bottom).max(1),
    );

    HomeLayout {
        hero_card,
        hero_artwork,
        hero_pills,
        hero_title,
        hero_subtitle,
        hero_actions,
        news_card,
        news_header,
        news_reader,
    }
}

/// Computes the **Direct Connect** view layout inside `body`.
pub fn compute_direct_connect_layout(body: LayoutRect, dpi: u32) -> DirectConnectLayout {
    let s = |px: i32| scale_px(px, dpi);
    let gap = s(CARD_GAP);
    let pad = s(20);
    let w = body.width().max(1);

    let connect_card_h = s(172);
    let connect_card = LayoutRect::new(body.left, body.top, w, connect_card_h);

    let inner_x = connect_card.left + pad;
    let inner_w = (w - pad * 2).max(1);
    let cta_w = s(150);
    let addr_y = connect_card.top + s(58);
    let addr_h = s(40);
    let address_box = LayoutRect::new(
        inner_x,
        addr_y,
        (inner_w - cta_w - s(12)).max(s(120)),
        addr_h,
    );
    let connect_cta = LayoutRect::new(address_box.right + s(12), addr_y, cta_w, addr_h);

    let hint_y = address_box.bottom + s(12);
    let series_w = s(184);
    let validation_hint =
        LayoutRect::new(inner_x, hint_y, (inner_w - series_w - s(12)).max(1), s(34));
    let series_s_toggle = LayoutRect::new(
        connect_card.right - pad - series_w,
        hint_y,
        series_w,
        s(34),
    );

    let recents_header_y = connect_card.bottom + gap + s(2);
    let recents_header = LayoutRect::new(body.left, recents_header_y, w, s(22));
    let recents_top = recents_header.bottom + s(8);
    let recents_list = LayoutRect::new(
        body.left,
        recents_top,
        w,
        (body.bottom - recents_top).max(s(64)),
    );

    DirectConnectLayout {
        connect_card,
        address_box,
        series_s_toggle,
        connect_cta,
        validation_hint,
        recents_header,
        recents_list,
    }
}

/// Computes the **Settings & Repair** view layout inside `body` (4-pill Preflight Strip + 3 cards).
pub fn compute_settings_layout(body: LayoutRect, dpi: u32) -> SettingsLayout {
    let s = |px: i32| scale_px(px, dpi);
    let gap = s(CARD_GAP);
    let w = body.width().max(1);

    let preflight_h = s(56);
    let preflight_strip = LayoutRect::new(body.left, body.top, w, preflight_h);
    let pill_gap = s(10);
    let pill_w = ((w - pill_gap * 3) / 4).max(1);
    let mut preflight_pills = [LayoutRect::default(); 4];
    for (i, slot) in preflight_pills.iter_mut().enumerate() {
        let px = body.left + (i as i32) * (pill_w + pill_gap);
        let right = if i == 3 { body.right } else { px + pill_w };
        *slot = LayoutRect {
            left: px,
            top: preflight_strip.top,
            right,
            bottom: preflight_strip.bottom,
        };
    }

    let install_h = s(152);
    let install_card = LayoutRect::new(body.left, preflight_strip.bottom + gap, w, install_h);

    let options_h = s(112);
    let options_card = LayoutRect::new(body.left, install_card.bottom + gap, w, options_h);

    let diag_top = options_card.bottom + gap;
    let diag_h = (body.bottom - diag_top).max(s(108));
    let diagnostics_card = LayoutRect::new(body.left, diag_top, w, diag_h);

    SettingsLayout {
        preflight_strip,
        preflight_pills,
        install_card,
        options_card,
        diagnostics_card,
    }
}

/// Computes the Mashup C v2 **Server Detail Page** geometry inside `body`:
/// `← Back to Servers` bar -> full-width Server Banner -> overlapping `60x60` Server Icon +
/// Title/Telemetry/Actions row -> calm 2-column `About` & `Server Info` body.
pub fn compute_server_detail_layout(body: LayoutRect, dpi: u32) -> ServerDetailLayout {
    let s = |px: i32| scale_px(px, dpi);
    let w = body.width().max(1);
    let h = body.height().max(1);

    let back_h = s(32).min(h);
    let back_bar = LayoutRect::new(body.left, body.top, w, back_h);

    let banner_top = (back_bar.bottom + s(10)).min(body.bottom);
    let min_banner = s(112).min((body.bottom - banner_top).max(1));
    let max_banner = s(188).min((h * 34 / 100).max(min_banner));
    let banner_h = max_banner.max(min_banner).min((body.bottom - banner_top).max(1));
    let banner = LayoutRect::new(body.left, banner_top, w, banner_h);

    let hero_top = banner.bottom;
    let hero_h = s(78).min((body.bottom - hero_top).max(1));
    let hero_row = LayoutRect::new(body.left, hero_top, w, hero_h);

    let icon_sz = s(60).min(banner_h.max(s(24)));
    let icon_x = body.left + s(20);
    let icon_y = (banner.bottom - icon_sz / 2).max(banner.top + s(4));
    let icon = LayoutRect::new(icon_x, icon_y, icon_sz, icon_sz);

    let body_top = (hero_row.bottom + s(18)).min(body.bottom);
    let col_h = (body.bottom - body_top).max(1);
    let col_gap = s(28);
    let info_w = ((w * 30) / 100)
        .clamp(s(220), s(300))
        .min(((w - col_gap) / 2).max(1));
    let about_w = (w - info_w - col_gap).max(1);

    let about_col = LayoutRect::new(body.left + s(4), body_top, (about_w - s(4)).max(1), col_h);
    let info_col = LayoutRect::new(body.right - info_w, body_top, info_w, col_h);

    ServerDetailLayout {
        back_bar,
        banner,
        icon,
        hero_row,
        about_col,
        info_col,
    }
}

/// Relative sRGB luminance per WCAG 2.1 for a Win32 `COLORREF` (`0x00BBGGRR`).
pub fn relative_luminance(color: u32) -> f64 {
    let channel = |shift: u32| {
        let code = f64::from((color >> shift) & 0xFF) / 255.0;
        if code <= 0.04045 {
            code / 12.92
        } else {
            ((code + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(0) + 0.7152 * channel(8) + 0.0722 * channel(16)
}

/// WCAG 2.1 contrast ratio between two `COLORREF` colors (`1.0..=21.0`).
pub fn contrast_ratio(a: u32, b: u32) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

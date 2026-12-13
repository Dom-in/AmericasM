//! Modern dark visual system, WCAG contrast checks, HiDPI scaling helpers, and pure-Rust
//! layout geometry for the AmericasM 2.0 native Win32 launcher.
//!
//! Zero unsafe code (`#![forbid(unsafe_code)]`) and zero external dependencies so every color
//! token and layout calculation at 96/120/144/192 DPI is deterministically unit-testable.

#![forbid(unsafe_code)]

/// Win32 `COLORREF` (`0x00BBGGRR`) packed from 8-bit RGB components.
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Deepest chrome background for the left sidebar rail and titlebar (`#0A0D12`).
pub const COL_BG_SIDEBAR: u32 = rgb(10, 13, 18);
/// Top bar / footer chrome background (`#0B0F15`).
pub const COL_BG_TOPBAR: u32 = rgb(11, 15, 21);
/// Main charcoal-slate canvas (`#0E1117`).
pub const COL_BG_CANVAS: u32 = rgb(14, 17, 23);
/// Elevated card and panel surface (`#161B22`).
pub const COL_BG_SURFACE: u32 = rgb(22, 27, 34);
/// Hovered or active card surface (`#1F2633`).
pub const COL_BG_SURFACE_HOVER: u32 = rgb(31, 38, 51);
/// Inset well for inputs, server tables, and code/log boxes (`#090C10`).
pub const COL_BG_INSET: u32 = rgb(9, 12, 16);

/// Subtle dark cyan badge/pill background (`#0E2738`).
pub const COL_BG_PILL_ACCENT: u32 = rgb(14, 39, 56);
/// Subtle dark emerald pill background (`#0F2922`).
pub const COL_BG_PILL_OK: u32 = rgb(15, 41, 34);
/// Subtle dark amber pill background (`#2B2110`).
pub const COL_BG_PILL_WARN: u32 = rgb(43, 33, 16);
/// Subtle dark rose pill background (`#2E161A`).
pub const COL_BG_PILL_DANGER: u32 = rgb(46, 22, 26);

/// Crisp 1px primary card and control border (`#262D3A`).
pub const COL_BORDER: u32 = rgb(38, 45, 58);
/// Hairline row divider and subtle inner border (`#1B222D`).
pub const COL_BORDER_SUBTLE: u32 = rgb(27, 34, 45);
/// Highlighted border for active cards and focused controls (`#38BDF8`).
pub const COL_BORDER_ACTIVE: u32 = rgb(56, 189, 248);

/// Primary crisp white-slate ink (`#F0F6FC`).
pub const COL_TEXT_PRIMARY: u32 = rgb(240, 246, 252);
/// Secondary body ink (`#C9D1D9`).
pub const COL_TEXT_SECONDARY: u32 = rgb(201, 209, 217);
/// Muted metadata / labels ink (`#98A6B8`) — maintains >= 4.5:1 contrast on all surfaces.
pub const COL_TEXT_MUTED: u32 = rgb(152, 166, 184);
/// Dark ink used on solid bright accent CTA buttons (`#07111A`).
pub const COL_TEXT_ON_ACCENT: u32 = rgb(7, 17, 26);

/// Primary brand cyan accent (`#38BDF8`).
pub const COL_ACCENT_CYAN: u32 = rgb(56, 189, 248);
/// Hovered primary CTA cyan (`#67CEFA`).
pub const COL_ACCENT_CYAN_HOVER: u32 = rgb(103, 206, 250);
/// Pressed primary CTA cyan (`#1CA9E8`).
pub const COL_ACCENT_CYAN_PRESS: u32 = rgb(28, 169, 232);
/// Secondary brand amber accent (`#F59E0B`).
pub const COL_ACCENT_AMBER: u32 = rgb(245, 158, 11);

/// Positive / online / ready emerald (`#34D399`).
pub const COL_STATUS_OK: u32 = rgb(52, 211, 153);
/// Warning / favorite / attention amber (`#FBBF24`).
pub const COL_STATUS_WARN: u32 = rgb(251, 191, 36);
/// Error / danger coral (`#FF8A80`) — >= 4.5:1 contrast on all dark surfaces.
pub const COL_STATUS_DANGER: u32 = rgb(255, 138, 128);
/// Hovered danger coral (`#FFA49C`).
pub const COL_STATUS_DANGER_HOVER: u32 = rgb(255, 164, 156);

/// Default logical client dimensions for the AmericasM 2.0 launcher window (at 96 DPI).
pub const LAUNCHER_CLIENT_W: i32 = 960;
pub const LAUNCHER_CLIENT_H: i32 = 620;
/// Logical width of the left navigation sidebar rail (at 96 DPI).
pub const SIDEBAR_W: i32 = 196;
/// Logical height of the top bar inside the main content pane (at 96 DPI).
pub const CONTENT_HEADER_H: i32 = 58;
/// Logical height of the bottom action footer bar (at 96 DPI).
pub const CONTENT_FOOTER_H: i32 = 64;
/// Standard outer padding inside the content pane (at 96 DPI).
pub const CONTENT_PAD: i32 = 22;
/// Standard gap between cards and sections (at 96 DPI).
pub const CARD_GAP: i32 = 12;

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

/// Top-level frame split into the fixed left navigation rail and main content canvas.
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

/// Layout geometry for the **Home** destination (Hero card + Preflight strip + Patch Notes feed).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HomeLayout {
    pub hero_card: LayoutRect,
    pub preflight_strip: LayoutRect,
    pub preflight_pills: [LayoutRect; 4],
    pub news_header: LayoutRect,
    pub news_list: LayoutRect,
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

/// Layout geometry for the **Settings & Repair** destination.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SettingsLayout {
    pub install_card: LayoutRect,
    pub options_card: LayoutRect,
    pub diagnostics_card: LayoutRect,
}

/// Computes the shell frame (sidebar rail + header + content body + status slot + footer)
/// for client dimensions `(w, h)` at `dpi`.
pub fn compute_shell_layout(w: i32, h: i32, dpi: u32) -> LauncherShellLayout {
    let s = |px: i32| scale_px(px, dpi);
    let sidebar_w = s(SIDEBAR_W).min((w / 3).max(s(140)));
    let header_h = s(CONTENT_HEADER_H);
    let footer_h = s(CONTENT_FOOTER_H);
    let pad = s(CONTENT_PAD);
    let status_h = s(30);

    let window = LayoutRect::new(0, 0, w, h);
    let sidebar = LayoutRect::new(0, 0, sidebar_w, h);
    let sidebar_brand = LayoutRect::new(s(14), s(16), sidebar_w - s(28), s(46));

    let nav_top = sidebar_brand.bottom + s(18);
    let nav_h = s(40);
    let nav_gap = s(6);
    let nav_items = [
        LayoutRect::new(s(10), nav_top, sidebar_w - s(20), nav_h),
        LayoutRect::new(s(10), nav_top + (nav_h + nav_gap), sidebar_w - s(20), nav_h),
        LayoutRect::new(
            s(10),
            nav_top + (nav_h + nav_gap) * 2,
            sidebar_w - s(20),
            nav_h,
        ),
        LayoutRect::new(
            s(10),
            nav_top + (nav_h + nav_gap) * 3,
            sidebar_w - s(20),
            nav_h,
        ),
    ];

    let footer_card_h = s(64);
    let sidebar_footer = LayoutRect::new(
        s(12),
        (h - footer_card_h - s(14)).max(nav_items[3].bottom + s(12)),
        sidebar_w - s(24),
        footer_card_h,
    );

    let content_x = sidebar_w;
    let content_w = (w - sidebar_w).max(1);
    let content_header = LayoutRect::new(content_x, 0, content_w, header_h);
    let footer_top = (h - footer_h).max(header_h + status_h + s(40));
    let content_footer = LayoutRect::new(content_x, footer_top, content_w, h - footer_top);
    let status_slot = LayoutRect::new(
        content_x + pad,
        (footer_top - status_h - s(6)).max(header_h + s(8)),
        (content_w - pad * 2).max(1),
        status_h,
    );
    let content_body = LayoutRect::new(
        content_x + pad,
        header_h + s(12),
        (content_w - pad * 2).max(1),
        (status_slot.top - (header_h + s(12)) - s(8)).max(1),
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

/// Computes the **Home** view card layout inside `body`.
pub fn compute_home_layout(body: LayoutRect, dpi: u32) -> HomeLayout {
    let s = |px: i32| scale_px(px, dpi);
    let gap = s(CARD_GAP);
    let w = body.width().max(1);

    let hero_h = s(126).min((body.height() * 32) / 100).max(s(96));
    let hero_card = LayoutRect::new(body.left, body.top, w, hero_h);

    let preflight_h = s(54);
    let preflight_top = hero_card.bottom + gap;
    let preflight_strip = LayoutRect::new(body.left, preflight_top, w, preflight_h);

    let pill_gap = s(8);
    let pill_w = ((w - pill_gap * 3) / 4).max(1);
    let mut preflight_pills = [LayoutRect::default(); 4];
    for (i, slot) in preflight_pills.iter_mut().enumerate() {
        let px = body.left + (i as i32) * (pill_w + pill_gap);
        let right = if i == 3 { body.right } else { px + pill_w };
        *slot = LayoutRect {
            left: px,
            top: preflight_top,
            right,
            bottom: preflight_top + preflight_h,
        };
    }

    let news_header_top = preflight_strip.bottom + gap;
    let news_header_h = s(24);
    let news_header = LayoutRect::new(body.left, news_header_top, w, news_header_h);

    let feed_top = news_header.bottom + s(6);
    let feed_h = (body.bottom - feed_top).max(s(80));
    let list_w = ((w * 35) / 100)
        .clamp(s(190), s(250))
        .min(((w - gap) / 2).max(1));
    let news_list = LayoutRect::new(body.left, feed_top, list_w, feed_h);
    let reader_x = news_list.right + gap;
    let news_reader = LayoutRect::new(reader_x, feed_top, (body.right - reader_x).max(1), feed_h);

    HomeLayout {
        hero_card,
        preflight_strip,
        preflight_pills,
        news_header,
        news_list,
        news_reader,
    }
}

/// Computes the **Direct Connect** view layout inside `body`.
pub fn compute_direct_connect_layout(body: LayoutRect, dpi: u32) -> DirectConnectLayout {
    let s = |px: i32| scale_px(px, dpi);
    let gap = s(CARD_GAP);
    let pad = s(18);
    let w = body.width().max(1);

    let connect_card_h = s(174);
    let connect_card = LayoutRect::new(body.left, body.top, w, connect_card_h);

    let inner_x = connect_card.left + pad;
    let inner_w = (w - pad * 2).max(1);
    let cta_w = s(148);
    let addr_y = connect_card.top + s(54);
    let addr_h = s(38);
    let address_box = LayoutRect::new(inner_x, addr_y, (inner_w - cta_w - s(10)).max(s(120)), addr_h);
    let connect_cta = LayoutRect::new(address_box.right + s(10), addr_y, cta_w, addr_h);

    let hint_y = address_box.bottom + s(10);
    let series_w = s(170);
    let validation_hint = LayoutRect::new(inner_x, hint_y, (inner_w - series_w - s(12)).max(1), s(34));
    let series_s_toggle = LayoutRect::new(
        connect_card.right - pad - series_w,
        hint_y,
        series_w,
        s(34),
    );

    let recents_header_y = connect_card.bottom + gap + s(2);
    let recents_header = LayoutRect::new(body.left, recents_header_y, w, s(22));
    let recents_top = recents_header.bottom + s(6);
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

/// Computes the **Settings & Repair** view layout inside `body`.
pub fn compute_settings_layout(body: LayoutRect, dpi: u32) -> SettingsLayout {
    let s = |px: i32| scale_px(px, dpi);
    let gap = s(CARD_GAP);
    let w = body.width().max(1);

    let install_h = s(146);
    let install_card = LayoutRect::new(body.left, body.top, w, install_h);

    let options_h = s(112);
    let options_card = LayoutRect::new(body.left, install_card.bottom + gap, w, options_h);

    let diag_top = options_card.bottom + gap;
    let diag_h = (body.bottom - diag_top).max(s(90));
    let diagnostics_card = LayoutRect::new(body.left, diag_top, w, diag_h);

    SettingsLayout {
        install_card,
        options_card,
        diagnostics_card,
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

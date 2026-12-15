//! F07 Streamer Mode overlay controls, status indicator pill, explicit third-party disclaimer
//! banner, privacy policy drawer, and non-destructive display helpers across every core screen.
//!
//! Design #2 Flat Industrial compliance: solid fills (`#171A21`, `#161C24`, `#232C39`, `#2A3545`),
//! crisp `1px` `#2E3A4B` borders, flat `#E0A326` amber warning accent, ZERO gradients, ZERO glow
//! halos, and pre-allocated scratch buffers for zero per-frame steady-state heap allocations.

use std::borrow::Cow;
use std::fmt::Write as _;

use super::*;
use crate::streamer_mode::PrivateChatPrivacyPolicy;

/// Interactive hit actions emitted by Streamer Mode UI widgets.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum StreamerHitAction {
    ToggleEnabled,
    TogglePanel,
    ToggleHideServerAddresses,
    ToggleHidePersonalIds,
    ToggleAnonymizeNames,
    CyclePrivateChatPolicy,
    ToggleSuppressSensitiveNotifications,
    ToggleHideUnclassifiedNui,
    ToggleMuteCarRadio,
    AcknowledgeDisclaimer,
}

/// Persistent UI state and reusable scratch buffers for F07 Streamer Mode overlay controls.
pub struct StreamerModeUiState {
    pub panel_open: bool,
    pub acknowledged_third_party_revision: Option<u64>,
    scratch_pill_buf: String,
    scratch_banner_buf: String,
    scratch_row_buf: String,
}

impl Default for StreamerModeUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamerModeUiState {
    pub fn new() -> Self {
        Self {
            panel_open: false,
            acknowledged_third_party_revision: None,
            scratch_pill_buf: String::with_capacity(48),
            scratch_banner_buf: String::with_capacity(192),
            scratch_row_buf: String::with_capacity(96),
        }
    }
}

impl StandaloneOverlayUi {
    /// Toggles Streamer Mode on or off with instant non-destructive restoration.
    pub fn toggle_streamer_mode(&mut self) -> bool {
        let enabled = self.streamer_mode.toggle();
        if !enabled {
            self.streamer_ui.panel_open = false;
        }
        enabled
    }

    /// Explicitly enables or disables Streamer Mode with instant restoration when disabled.
    pub fn set_streamer_mode_enabled(&mut self, enabled: bool) {
        self.streamer_mode.set_enabled(enabled);
        if !enabled {
            self.streamer_ui.panel_open = false;
        }
    }

    /// Handles the configured Streamer Mode toggle keybind across all overlay screens.
    pub fn on_streamer_mode_key(&mut self, vk: u32) -> bool {
        if vk != 0 && vk == self.streamer_mode.config().toggle_vk {
            self.toggle_streamer_mode();
            true
        } else {
            false
        }
    }

    /// Single-owner Streamer Mode toggle dispatcher honoring either an explicit `KeybindRegistry`
    /// override (`bound_vk`) or the local `StreamerModeConfig::toggle_vk` while never hijacking
    /// printable characters while a text input field is focused.
    pub fn on_streamer_mode_key_with_bound(
        &mut self,
        vk: u32,
        bound_vk: u32,
        text_input_focused: bool,
    ) -> bool {
        let local_vk = self.streamer_mode.config().toggle_vk;
        let effective_vk = if bound_vk != 0
            && bound_vk != crate::streamer_mode::DEFAULT_STREAMER_MODE_VK
        {
            bound_vk
        } else if local_vk != 0 {
            local_vk
        } else {
            bound_vk
        };
        if vk == 0 || vk != effective_vk {
            return false;
        }
        // Do not hijack printable letter/digit keys while the user is typing in a text input.
        if text_input_focused && (0x30..=0x5A).contains(&vk) {
            return false;
        }
        self.toggle_streamer_mode();
        true
    }

    /// Executes a [`StreamerHitAction`] from a mouse click.
    pub(super) fn handle_streamer_hit_action(&mut self, action: StreamerHitAction) {
        match action {
            StreamerHitAction::ToggleEnabled => {
                self.toggle_streamer_mode();
            }
            StreamerHitAction::TogglePanel => {
                self.streamer_ui.panel_open = !self.streamer_ui.panel_open;
            }
            StreamerHitAction::ToggleHideServerAddresses => {
                let next = !self.streamer_mode.config().hide_server_addresses;
                self.streamer_mode.set_hide_server_addresses(next);
            }
            StreamerHitAction::ToggleHidePersonalIds => {
                let next = !self.streamer_mode.config().hide_personal_identifiers;
                self.streamer_mode.set_hide_personal_identifiers(next);
            }
            StreamerHitAction::ToggleAnonymizeNames => {
                let next = !self.streamer_mode.config().anonymize_player_names;
                self.streamer_mode.set_anonymize_player_names(next);
            }
            StreamerHitAction::CyclePrivateChatPolicy => {
                let next = self.streamer_mode.config().private_chat_policy.next();
                self.streamer_mode.set_private_chat_policy(next);
            }
            StreamerHitAction::ToggleSuppressSensitiveNotifications => {
                let next = !self.streamer_mode.config().suppress_sensitive_notifications;
                self.streamer_mode.set_suppress_sensitive_notifications(next);
            }
            StreamerHitAction::ToggleHideUnclassifiedNui => {
                let next = !self.streamer_mode.config().hide_unclassified_nui;
                self.streamer_mode.set_hide_unclassified_nui(next);
            }
            StreamerHitAction::ToggleMuteCarRadio => {
                let next = !self.streamer_mode.config().mute_car_radio;
                self.streamer_mode.set_mute_car_radio(next);
            }
            StreamerHitAction::AcknowledgeDisclaimer => {
                self.streamer_ui.acknowledged_third_party_revision =
                    Some(self.streamer_mode.third_party_revision());
            }
        }
    }

    /// Hashes Streamer Mode state into `StandaloneOverlayUi`'s dirty-flag fingerprint across every
    /// screen so toggling Streamer Mode immediately triggers a re-rasterization.
    pub(super) fn hash_streamer_state(&self, h: &mut FnvHasher64) {
        h.u64(self.streamer_mode.revision());
        h.bool(self.streamer_mode.is_enabled());
        h.bool(self.streamer_ui.panel_open);
        h.u64(self.streamer_ui.acknowledged_third_party_revision.unwrap_or(u64::MAX));
        if self.streamer_ui.panel_open || self.streamer_mode.is_enabled() {
            h.opt_hit_action(self.hovered_hit_action());
        }
    }

    // ---- Non-destructive display helpers for every core overlay screen ----

    pub(super) fn display_server_endpoint<'a>(&self, endpoint: &'a str) -> Cow<'a, str> {
        self.streamer_mode.redact_server_endpoint(endpoint)
    }

    pub(super) fn display_server_name<'a>(&self, name: &'a str, endpoint: &str) -> Cow<'a, str> {
        self.streamer_mode.redact_server_name(name, endpoint)
    }

    pub(super) fn display_direct_connect(&self, raw: &str) -> String {
        self.streamer_mode.redact_direct_connect_input(raw)
    }

    pub(super) fn display_player_name<'a>(&self, name: &'a str) -> Cow<'a, str> {
        self.streamer_mode.display_player_name(name)
    }

    pub(super) fn display_local_name<'a>(&self, name: &'a str) -> Cow<'a, str> {
        self.streamer_mode.display_local_name(name)
    }

    pub(super) fn display_personal_id<'a>(&self, id: &'a str) -> Cow<'a, str> {
        self.streamer_mode.redact_personal_id(id)
    }

    pub(super) fn display_redacted_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.streamer_mode.redact_freeform_text(text)
    }

    pub(super) fn should_suppress_sensitive_notifications(&self) -> bool {
        self.streamer_mode.should_suppress_sensitive_notifications()
    }

    /// Renders the Streamer Mode status indicator pill (when active), explicit disclaimer banner for
    /// unsupported third-party UI, and optional interactive privacy settings panel.
    pub(super) fn render_streamer_mode_overlay(&mut self, canvas: &mut OverlayCanvas) {
        let w = canvas.width as i32;
        let h = canvas.height as i32;
        if w < 320 || h < 240 {
            return;
        }
        let enabled = self.streamer_mode.is_enabled();
        if !enabled && !self.streamer_ui.panel_open {
            return;
        }

        // 1. Compact Flat Industrial Status Indicator Pill (top-center, clear of nav & inbox pill).
        if enabled && self.streamer_mode.config().show_indicator_pill {
            let key = &self.streamer_mode.config().toggle_key;
            let buf = &mut self.streamer_ui.scratch_pill_buf;
            buf.clear();
            let _ = write!(buf, "STREAMER MODE [{key}]");
            let (tw, th) = OverlayCanvas::measure_text(buf, OverlayFont::Consolas, 12, 700);
            let pill_w = (tw + 32).clamp(160, 260);
            let pill_h = 26;
            let px = ((w - pill_w) / 2).max(20);
            let py = match self.screen {
                OverlayScreen::StartupBrowser => 64,
                OverlayScreen::Loading | OverlayScreen::InWorld => 16,
            };

            let rect = HitRect::new(px, py, pill_w, pill_h);
            let hovered = rect.contains(self.cursor_x, self.cursor_y);
            canvas.fill_rect(
                px,
                py,
                pill_w,
                pill_h,
                if hovered { COL_BG_HOVER } else { COL_BG_APP },
            );
            canvas.stroke_rect(px, py, pill_w, pill_h, 1, COL_HEALTH_MID);
            canvas.fill_rect(px + 9, py + 9, 8, 8, COL_HEALTH_MID);
            canvas.draw_text_clipped(
                px + 23,
                py + (pill_h - th) / 2,
                pill_w - 28,
                buf,
                OverlayFont::Consolas,
                12,
                700,
                COL_TEXT_PRIMARY,
            );
            self.hit_rects.push((
                rect,
                HitAction::Streamer(StreamerHitAction::TogglePanel),
            ));
        }

        // 2. Explicit Third-Party UI Disclaimer Banner (shown whenever unsupported third-party UI
        //    is loaded under Streamer Mode until explicitly acknowledged for the current set).
        let unacked_third_party = enabled
            && self.streamer_mode.config().show_third_party_disclaimer
            && self.streamer_mode.has_unsupported_third_party_ui()
            && self.streamer_ui.acknowledged_third_party_revision
                != Some(self.streamer_mode.third_party_revision());

        if unacked_third_party {
            self.streamer_mode
                .format_third_party_disclaimer_into(&mut self.streamer_ui.scratch_banner_buf);
            let bw = 640.min((w - 40).max(280));
            let bh = 34;
            let bx = ((w - bw) / 2).max(20);
            let by = match self.screen {
                OverlayScreen::StartupBrowser => 96,
                OverlayScreen::Loading | OverlayScreen::InWorld => 48,
            };

            canvas.fill_rect(bx, by, bw, bh, COL_BG_APP);
            canvas.fill_rect(bx, by, 4, bh, COL_HEALTH_MID);
            canvas.stroke_rect(bx, by, bw, bh, 1, COL_BORDER);
            canvas.draw_text_clipped(
                bx + 12,
                by + 9,
                (bw - 118).max(80),
                &self.streamer_ui.scratch_banner_buf,
                OverlayFont::SegoeUi,
                12,
                600,
                COL_TEXT_PRIMARY,
            );

            let ack_rect = HitRect::new(bx + bw - 98, by + 5, 90, 24);
            let ack_hov = ack_rect.contains(self.cursor_x, self.cursor_y);
            canvas.fill_rect(
                ack_rect.x,
                ack_rect.y,
                ack_rect.w,
                ack_rect.h,
                if ack_hov { COL_BG_HOVER } else { COL_BG_ROW_ALT },
            );
            canvas.stroke_rect(
                ack_rect.x,
                ack_rect.y,
                ack_rect.w,
                ack_rect.h,
                1,
                if ack_hov { COL_ACCENT_BLUE } else { COL_BORDER },
            );
            let (aw, ah) = OverlayCanvas::measure_text("Acknowledge", OverlayFont::SegoeUi, 11, 600);
            canvas.draw_text_clipped(
                ack_rect.x + ((ack_rect.w - aw) / 2).max(2),
                ack_rect.y + (ack_rect.h - ah) / 2,
                ack_rect.w - 4,
                "Acknowledge",
                OverlayFont::SegoeUi,
                11,
                600,
                COL_TEXT_PRIMARY,
            );
            self.hit_rects.push((
                ack_rect,
                HitAction::Streamer(StreamerHitAction::AcknowledgeDisclaimer),
            ));
        }

        // 3. Interactive Streamer Mode Privacy Settings Drawer.
        if self.streamer_ui.panel_open {
            self.render_streamer_settings_panel(canvas);
        }
    }

    fn render_streamer_settings_panel(&mut self, canvas: &mut OverlayCanvas) {
        let w = canvas.width as i32;
        let h = canvas.height as i32;
        let pw = 360.min((w - 40).max(260));
        let ph = 372;
        let px = ((w - pw) / 2).max(20);
        let py = 92.min((h - ph - 16).max(16));

        canvas.fill_rect(px, py, pw, ph, COL_BG_APP);
        canvas.fill_rect(px, py, pw, 38, COL_BG_SIDEBAR);
        canvas.stroke_rect(px, py, pw, ph, 1, COL_BORDER);
        canvas.fill_rect(px, py + 38, pw, 1, COL_BORDER);

        self.streamer_ui.scratch_row_buf.clear();
        let _ = write!(
            self.streamer_ui.scratch_row_buf,
            "STREAMER MODE [{}]",
            self.streamer_mode.config().toggle_key
        );
        canvas.draw_text_clipped(
            px + 12,
            py + 10,
            pw - 110,
            &self.streamer_ui.scratch_row_buf,
            OverlayFont::SegoeUi,
            14,
            700,
            COL_TEXT_PRIMARY,
        );

        let master_rect = HitRect::new(px + pw - 96, py + 6, 84, 26);
        let enabled = self.streamer_mode.is_enabled();
        let master_bg = if enabled {
            COL_ACCENT_GREEN
        } else {
            COL_BG_ROW_ALT
        };
        canvas.fill_rect(
            master_rect.x,
            master_rect.y,
            master_rect.w,
            master_rect.h,
            master_bg,
        );
        canvas.stroke_rect(
            master_rect.x,
            master_rect.y,
            master_rect.w,
            master_rect.h,
            1,
            COL_BORDER,
        );
        let master_lbl = if enabled { "ENABLED" } else { "DISABLED" };
        let (mw, mh) = OverlayCanvas::measure_text(master_lbl, OverlayFont::SegoeUi, 11, 700);
        canvas.draw_text_clipped(
            master_rect.x + ((master_rect.w - mw) / 2).max(2),
            master_rect.y + (master_rect.h - mh) / 2,
            master_rect.w - 4,
            master_lbl,
            OverlayFont::SegoeUi,
            11,
            700,
            COL_TEXT_CRISP,
        );
        self.hit_rects.push((
            master_rect,
            HitAction::Streamer(StreamerHitAction::ToggleEnabled),
        ));

        let cfg = self.streamer_mode.config().clone();
        let rows: [(&str, &str, bool, StreamerHitAction); 7] = [
            (
                "Hide Server IPs & Invites",
                if cfg.hide_server_addresses { "ON" } else { "OFF" },
                cfg.hide_server_addresses,
                StreamerHitAction::ToggleHideServerAddresses,
            ),
            (
                "Hide Personal Identifiers",
                if cfg.hide_personal_identifiers { "ON" } else { "OFF" },
                cfg.hide_personal_identifiers,
                StreamerHitAction::ToggleHidePersonalIds,
            ),
            (
                "Anonymize Player Names",
                if cfg.anonymize_player_names { "ON" } else { "OFF" },
                cfg.anonymize_player_names,
                StreamerHitAction::ToggleAnonymizeNames,
            ),
            (
                "Private Chat Policy",
                cfg.private_chat_policy.label(),
                cfg.private_chat_policy != PrivateChatPrivacyPolicy::Show,
                StreamerHitAction::CyclePrivateChatPolicy,
            ),
            (
                "Suppress Sensitive Notices",
                if cfg.suppress_sensitive_notifications {
                    "ON"
                } else {
                    "OFF"
                },
                cfg.suppress_sensitive_notifications,
                StreamerHitAction::ToggleSuppressSensitiveNotifications,
            ),
            (
                "Hide Unclassified NUI",
                if cfg.hide_unclassified_nui {
                    "ON"
                } else {
                    "OFF"
                },
                cfg.hide_unclassified_nui,
                StreamerHitAction::ToggleHideUnclassifiedNui,
            ),
            (
                "Mute Car Radio (DMCA)",
                if cfg.mute_car_radio { "ON" } else { "OFF" },
                cfg.mute_car_radio,
                StreamerHitAction::ToggleMuteCarRadio,
            ),
        ];

        for (idx, (label, value, active, action)) in rows.into_iter().enumerate() {
            let ry = py + 48 + (idx as i32) * 38;
            let row_rect = HitRect::new(px + 10, ry, pw - 20, 32);
            let hovered = row_rect.contains(self.cursor_x, self.cursor_y);
            canvas.fill_rect(
                row_rect.x,
                row_rect.y,
                row_rect.w,
                row_rect.h,
                if hovered { COL_BG_HOVER } else { COL_BG_SURFACE },
            );
            canvas.stroke_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 1, COL_BORDER);
            canvas.draw_text_clipped(
                row_rect.x + 10,
                row_rect.y + 8,
                row_rect.w - 96,
                label,
                OverlayFont::SegoeUi,
                13,
                500,
                COL_TEXT_PRIMARY,
            );
            let val_col = if active {
                COL_STATUS_ONLINE
            } else {
                COL_TEXT_MUTED
            };
            let (vw, _) = OverlayCanvas::measure_text(value, OverlayFont::Consolas, 12, 700);
            canvas.draw_text_clipped(
                row_rect.x + row_rect.w - vw - 10,
                row_rect.y + 8,
                vw + 4,
                value,
                OverlayFont::Consolas,
                12,
                700,
                val_col,
            );
            self.hit_rects.push((row_rect, HitAction::Streamer(action)));
        }

        // Footer summary: registered sensitive UI count + disclaimer reminder.
        let fy = py + ph - 52;
        canvas.fill_rect(px + 1, fy, pw - 2, 51, COL_BG_SIDEBAR);
        canvas.fill_rect(px, fy, pw, 1, COL_BORDER);
        self.streamer_ui.scratch_row_buf.clear();
        let _ = write!(
            self.streamer_ui.scratch_row_buf,
            "Protected Resource UI: {}  |  Disabling restores all UI immediately",
            self.streamer_mode.sensitive_ui_count()
        );
        canvas.draw_text_clipped(
            px + 10,
            fy + 8,
            pw - 20,
            &self.streamer_ui.scratch_row_buf,
            OverlayFont::Consolas,
            11,
            500,
            COL_TEXT_MUTED,
        );
        canvas.draw_text_clipped(
            px + 10,
            fy + 26,
            pw - 20,
            "Third-party UI without Streamer API may still expose data.",
            OverlayFont::SegoeUi,
            11,
            500,
            COL_HEALTH_MID,
        );
    }
}

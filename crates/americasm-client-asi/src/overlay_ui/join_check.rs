//! Join check popup over the server browser: before the game joins a server it asks the server
//! whether it takes joins, showing You > AmericasM > Server. A server that answers is joined at
//! once; a problem stays on screen with what the player can do, the details, and Close / Join
//! anyway / Reconnect.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use americasm_browser::{
    ProblemText, SERVER_ANSWER_TIMEOUT, ServerAnswer, ServerProblem, check_server, full_text,
};

use super::browser_shell::{
    NavIcon, draw_icon, draw_text_box, server_title, text_box_height, wrapped_line_step,
};
use super::*;

const FONT: OverlayFont = OverlayFont::Outfit;
/// The shortest time the join popup shows each step.
const JOIN_STEP_MIN: Duration = Duration::from_millis(550);

/// The game the AmericasM menu window starts for a join (the menu window only): it boots, and
/// builds its shaders on a first start, before it joins.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GameBoot {
    pub ready: bool,
    /// Shaders built and to build, while the game builds them.
    pub shaders: Option<(u64, u64)>,
}

impl GameBoot {
    fn booting(boot: Option<&Self>) -> Option<&Self> {
        boot.filter(|b| !b.ready)
    }
}

/// A running or finished join check.
pub struct JoinCheckPopup {
    pub endpoint: String,
    pub server_name: String,
    pub profile: ServerProfile,
    pub started: Instant,
    result: Option<mpsc::Receiver<Result<ServerAnswer, ServerProblem>>>,
    cancel: Arc<AtomicBool>,
    /// The check found a problem: the popup stays up with it.
    pub problem: Option<ProblemText>,
    pub details_open: bool,
}

impl JoinCheckPopup {
    pub fn checking(&self) -> bool {
        self.problem.is_none()
    }
}

impl Drop for JoinCheckPopup {
    fn drop(&mut self) {
        // A popup that is closed or replaced stops its check.
        self.cancel.store(true, Ordering::Release);
    }
}

impl StandaloneOverlayUi {
    /// Opens the popup and asks the server in the background. The game joins once it answers.
    pub fn start_join_check(
        &mut self,
        endpoint: String,
        server_name: String,
        profile: ServerProfile,
    ) -> Option<OverlayCommand> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let ask = endpoint.clone();
        let stop = Arc::clone(&cancel);
        let spawned = std::thread::Builder::new()
            .name("cta-join-check".to_owned())
            .spawn(move || {
                let _ = tx.send(check_server(&ask, SERVER_ANSWER_TIMEOUT, &stop));
            });
        if spawned.is_err() {
            // No thread for the check: join the way the browser always did.
            return Some(self.join_checked_server(endpoint, server_name, profile));
        }
        self.disconnect_card = None;
        self.server_drawer_open = false;
        self.join_check = Some(JoinCheckPopup {
            endpoint,
            server_name,
            profile,
            started: Instant::now(),
            result: Some(rx),
            cancel,
            problem: None,
            details_open: false,
        });
        None
    }

    /// The popup for an address only (a start that joins on its own): the name and profile come
    /// from the server list when it has the server.
    pub fn start_join_check_for_address(&mut self, address: &str) -> Option<OverlayCommand> {
        let endpoint = normalize_server_endpoint(address);
        let (name, profile) = self
            .servers
            .iter()
            .find(|s| normalize_server_endpoint(&s.endpoint).eq_ignore_ascii_case(&endpoint))
            .map_or_else(
                || (endpoint.clone(), ServerProfile::default()),
                |s| (s.name.clone(), s.profile),
            );
        self.start_join_check(endpoint, name, profile)
    }

    /// Starts the game's join: the loading screen and the connect command.
    fn join_checked_server(
        &mut self,
        endpoint: String,
        server_name: String,
        profile: ServerProfile,
    ) -> OverlayCommand {
        self.join_check = None;
        self.record_recent_server(&endpoint, &server_name, profile);
        self.begin_loading(&endpoint, &server_name);
        OverlayCommand::Connect {
            endpoint,
            server_name,
        }
    }

    /// Picks up the check's answer. Called every frame; returns the join once the server
    /// answered.
    pub fn poll_join_check(&mut self) -> Option<OverlayCommand> {
        let popup = self.join_check.as_mut()?;
        let answer = match popup.result.as_ref()?.try_recv() {
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(ServerProblem::Cancelled),
        };
        popup.result = None;
        match answer {
            Ok(a) if a.is_full() => {
                popup.problem = a.status.as_ref().map(full_text);
                None
            }
            Ok(_) => {
                let popup = self.join_check.take()?;
                let (endpoint, name, profile) =
                    (popup.endpoint.clone(), popup.server_name.clone(), popup.profile);
                Some(self.join_checked_server(endpoint, name, profile))
            }
            Err(problem) => {
                popup.problem = Some(problem.text());
                None
            }
        }
    }

    /// Clicks and keys on the popup.
    pub(super) fn join_check_action(&mut self, action: HitAction) -> Option<OverlayCommand> {
        match action {
            HitAction::JoinCheckClose => {
                self.join_check = None;
                None
            }
            HitAction::JoinCheckRetry => {
                let popup = self.join_check.take()?;
                let (endpoint, name, profile) =
                    (popup.endpoint.clone(), popup.server_name.clone(), popup.profile);
                drop(popup);
                self.start_join_check(endpoint, name, profile)
            }
            HitAction::JoinCheckJoinAnyway => {
                let popup = self.join_check.take()?;
                if !popup.problem.as_ref().is_some_and(|p| p.join_anyway) {
                    self.join_check = Some(popup);
                    return None;
                }
                let (endpoint, name, profile) =
                    (popup.endpoint.clone(), popup.server_name.clone(), popup.profile);
                Some(self.join_checked_server(endpoint, name, profile))
            }
            HitAction::JoinCheckToggleDetails => {
                if let Some(p) = self.join_check.as_mut() {
                    p.details_open = !p.details_open;
                }
                None
            }
            _ => None,
        }
    }

    /// Resolve, Connect and Auth show in the join popup over the browser; the full loading
    /// screen (the server's own, if it has one) takes over from the resources on.
    pub(super) fn joining_in_popup(&self) -> bool {
        self.screen == OverlayScreen::Loading
            && self.shown_join_stage().step_index() < LoadingStage::SyncingResources.step_index()
    }

    /// The step the popup shows: never ahead of the join, at most one step a moment behind it.
    fn shown_join_stage(&self) -> LoadingStage {
        match self.join_pace {
            Some((shown, _)) if shown.step_index() < self.loading_stage.step_index() => shown,
            _ => self.loading_stage,
        }
    }

    /// Moves the popup one step on once the shown step had its moment. Failed resources show
    /// at once.
    pub(super) fn advance_join_pace(&mut self) {
        if self.screen != OverlayScreen::Loading || !self.loading_failures.is_empty() {
            self.join_pace = None;
            return;
        }
        let Some((shown, since)) = self.join_pace else {
            return;
        };
        if shown.step_index() < self.loading_stage.step_index() && since.elapsed() >= JOIN_STEP_MIN {
            let next = LoadingStage::ALL[usize::from(shown.step_index())];
            self.join_pace = Some((next, Instant::now()));
        }
    }

    /// Done and total for the resources step: files while downloading, else resources.
    fn joining_counts(&self) -> Option<(usize, usize)> {
        let (done, total) = match &self.loading_download {
            Some(d) if d.files_total > 0 => (d.files_done.min(d.files_total), d.files_total),
            _ if self.loading_resource_total > 0 => (
                self.loading_resource_synced.min(self.loading_resource_total),
                self.loading_resource_total,
            ),
            _ => return None,
        };
        // The join went past the resources while the popup still shows them: all are in.
        if self.loading_stage.step_index() > LoadingStage::SyncingResources.step_index() {
            return Some((total, total));
        }
        Some((done, total))
    }

    /// How full the popup's bar is, in percent: the steps before the resources take the first
    /// 30, the resources the rest by the same count the popup shows.
    fn joining_bar_pct(&self) -> u32 {
        if let Some(boot) = GameBoot::booting(self.game_boot.as_ref()) {
            // The game's start fills the first quarter.
            return match boot.shaders {
                Some((done, total)) => (done * 25 / total.max(1)) as u32,
                None => 2,
            };
        }
        match self.shown_join_stage() {
            LoadingStage::Resolving => 6,
            LoadingStage::Connecting => 16,
            LoadingStage::Authenticating => 26,
            _ => match self.joining_counts() {
                Some((done, total)) => 30 + (done * 70 / total.max(1)) as u32,
                None => 30,
            },
        }
    }

    /// The line under the steps: what the join does now.
    fn joining_status(&self) -> String {
        if let Some(boot) = GameBoot::booting(self.game_boot.as_ref()) {
            return match boot.shaders {
                Some((done, total)) => format!("Building shaders {done}/{total}"),
                None => "Starting the game...".to_owned(),
            };
        }
        match self.shown_join_stage() {
            LoadingStage::Resolving => "Finding the server...".to_owned(),
            LoadingStage::Connecting => "Connecting to the server...".to_owned(),
            LoadingStage::Authenticating => "Signing in...".to_owned(),
            _ => match &self.loading_download {
                Some(d)
                    if d.files_total > 0
                        && self.loading_stage == LoadingStage::SyncingResources =>
                {
                    let (done, total) = self.joining_counts().unwrap_or((0, d.files_total));
                    let mut line = format!("Downloading resources {done}/{total}");
                    if d.bytes_total > 0 {
                        line.push_str(&format!(
                            ", {:.1}/{:.1} MB",
                            d.bytes_done as f64 / 1_048_576.0,
                            d.bytes_total as f64 / 1_048_576.0
                        ));
                    }
                    line
                }
                _ => match self.joining_counts() {
                    Some((done, total)) => format!("Checking resources {done}/{total}"),
                    None => "Checking resources...".to_owned(),
                },
            },
        }
    }

    /// The join popup while the game joins: the steps up to the resources, a bar, and Cancel.
    fn render_joining_modal(&mut self, canvas: &mut OverlayCanvas, w: i32, h: i32) {
        let name = server_title(
            &self.display_server_name(&self.loading_server_name, &self.loading_endpoint),
        )
        .to_owned();
        let endpoint = self.display_server_endpoint(&self.loading_endpoint).into_owned();
        let stage_ms = self
            .join_pace
            .map(|(_, t)| t)
            .or(self.loading_stage_since)
            .or(self.loading_started_at)
            .map_or(0, |t| t.elapsed().as_millis());
        let dot_tick = stage_ms / 400;
        let failing = !self.loading_failures.is_empty();
        let accent = if failing { COL_DANGER } else { COL_ACCENT_BRAND };

        canvas.blend_rect_phys(
            0,
            0,
            canvas.phys_width as i32,
            canvas.phys_height as i32,
            [0x0B, 0x0F, 0x15, 0xC4],
        );
        let cw = 600.min(w - 40).max(360);
        let inner = cw - 48;
        let shown = self.loading_failures.len().min(3) as i32;
        let body_h = if failing { 16 + 26 + shown * 20 + 22 } else { 16 + 22 + 8 + 18 + 16 };
        let ch = 76 + 112 + body_h + 70;
        let cx = (w - cw) / 2;
        let cy = ((h - ch) / 2).max(10);

        canvas.round_rect_sheen(
            cx,
            cy,
            cw,
            ch,
            3,
            COL_BG_SURFACE,
            COL_BG_SIDEBAR,
            Some(COL_BORDER),
            Some(COL_TOP_HIGHLIGHT),
        );
        canvas.fill_rect(cx + 20, cy + 1, cw - 40, 3, accent);
        let badge = 40;
        canvas.round_rect(
            cx + 24,
            cy + 20,
            badge,
            badge,
            8,
            Some(COL_PILL_ACTIVE_BG),
            Some(COL_ACCENT_BRAND),
        );
        draw_icon(canvas, NavIcon::Servers, cx + 24 + 9, cy + 20 + 9, 22, COL_BRAND_BRIGHT);
        let text_x = cx + 24 + badge + 14;
        draw_text_box(
            canvas,
            text_x,
            cy + 20,
            cx + cw - 24 - text_x,
            22,
            &name,
            FONT,
            17,
            700,
            COL_TEXT_CRISP,
        );
        canvas.draw_text_styled(text_x, cy + 44, &endpoint, FONT, 12, 500, COL_TEXT_SECONDARY);

        // Steps: Resolve > Connect > Auth > Resources.
        let cur = self.shown_join_stage().step_index();
        let secs = (stage_ms / 1000) as u64;
        let step = |s: LoadingStage, label: &'static str| -> (&'static str, String, StepState) {
            let idx = s.step_index();
            if idx < cur {
                (label, "Done".to_owned(), StepState::Done)
            } else if idx > cur {
                (label, String::new(), StepState::Waiting)
            } else if failing {
                (label, "Failed".to_owned(), StepState::Failed)
            } else {
                (label, format!("{secs} s"), StepState::Working)
            }
        };
        let mut steps = vec![
            step(LoadingStage::Resolving, "Resolve"),
            step(LoadingStage::Connecting, "Connect"),
            step(LoadingStage::Authenticating, "Auth"),
        ];
        // The menu window starts a fresh game first: its step comes before the join's.
        if let Some(boot) = &self.game_boot {
            let game = if boot.ready {
                ("Game", "Ready".to_owned(), StepState::Done)
            } else {
                for s in &mut steps {
                    *s = (s.0, String::new(), StepState::Waiting);
                }
                let line = boot
                    .shaders
                    .map_or_else(|| "Starting".to_owned(), |(d, t)| format!("{d}/{t}"));
                ("Game", line, StepState::Working)
            };
            steps.insert(0, game);
        }
        draw_step_row(canvas, cx + 24, inner, cy + 76 + 8, &steps, accent, dot_tick);

        self.hit_rects.clear();
        let mut y = cy + 76 + 112;
        canvas.fill_rect(cx + 24, y, inner, 1, COL_BORDER);
        y += 16;
        if failing {
            let n = self.loading_failures.len();
            let title = if n == 1 {
                "1 resource did not load".to_owned()
            } else {
                format!("{n} resources did not load")
            };
            canvas.draw_text_styled(cx + 24, y, &title, FONT, 17, 700, accent);
            y += 26;
            for (res, why) in self.loading_failures.iter().take(3) {
                canvas.fill_circle((cx + 28) as f32, (y + 9) as f32, 2.2, COL_TEXT_SECONDARY);
                canvas.draw_text_clipped(
                    cx + 42,
                    y,
                    inner - 18,
                    &format!("{res}: {why}"),
                    FONT,
                    13,
                    400,
                    COL_TEXT_SECONDARY,
                );
                y += 20;
            }
            canvas.draw_text_clipped(cx + 24, y + 2, inner, RETRY_EXPLANATION, FONT, 12, 400, COL_TEXT_MUTED);
        } else {
            let status = self.joining_status();
            canvas.draw_text_clipped(cx + 24, y, inner, &status, FONT, 14, 600, COL_TEXT_CRISP);
            y += 22 + 8;
            let pct = self.joining_bar_pct().min(100);
            canvas.round_rect(cx + 24, y, inner, 6, 3, Some(COL_BG_INSET), None);
            let fill = (inner as u32 * pct / 100) as i32;
            if fill > 0 {
                canvas.round_rect(cx + 24, y, fill.max(6), 6, 3, Some(COL_ACCENT_BRAND), None);
            }
            y += 6 + 8;
            if let Some(d) = &self.loading_download
                && self.loading_stage == LoadingStage::SyncingResources
                && !d.current.is_empty()
            {
                canvas.draw_text_clipped(cx + 24, y, inner, &d.current, FONT, 12, 400, COL_TEXT_MUTED);
            }
        }

        let by = cy + ch - 56;
        let right = cx + cw - 24;
        if failing {
            let retry = HitRect::new(right - 130, by, 130, 38);
            let anyway = HitRect::new(right - 130 - 10 - 140, by, 140, 38);
            let cancel = HitRect::new(right - 130 - 10 - 140 - 10 - 110, by, 110, 38);
            self.action_button(canvas, retry, "Retry", true, HitAction::ClickRetryResources);
            self.ghost_button(canvas, anyway, "Join anyway", HitAction::ClickJoinAnyway);
            self.ghost_button(canvas, cancel, "Cancel", HitAction::ClickCancelLoading);
        } else {
            let cancel = HitRect::new(right - 120, by, 120, 38);
            self.ghost_button(canvas, cancel, "Cancel", HitAction::ClickCancelLoading);
        }
    }

    /// Hashes what the popup shows, for the frame cache.
    pub(super) fn join_check_fingerprint(&self, h: &mut FnvHasher64) {
        if self.joining_in_popup() {
            // The waiting dots move every 400 ms; the rest is in the loading fingerprint.
            h.bool(true);
            h.u8(self.shown_join_stage().step_index());
            if let Some(boot) = &self.game_boot {
                h.bool(boot.ready);
                if let Some((done, total)) = boot.shaders {
                    h.u64(done);
                    h.u64(total);
                }
            }
            if let Some((done, total)) = self.joining_counts() {
                h.usize(done);
                h.usize(total);
            }
            let since = self.loading_stage_since.or(self.loading_started_at);
            h.u64(since.map_or(0, |t| (t.elapsed().as_millis() / 400) as u64));
            return;
        }
        let Some(p) = &self.join_check else {
            h.bool(false);
            return;
        };
        h.bool(true);
        h.str(&p.endpoint);
        h.str(&p.server_name);
        h.bool(p.details_open);
        match &p.problem {
            Some(t) => {
                h.bool(true);
                h.str(t.title);
                h.str(&t.details);
            }
            None => {
                h.bool(false);
                // The waiting dots move every 400 ms and the line counts the seconds.
                h.u64((p.started.elapsed().as_millis() / 400) as u64);
            }
        }
    }

    /// The popup over the darkened browser. Takes every click while it is open.
    pub(super) fn render_join_check_modal(&mut self, canvas: &mut OverlayCanvas, w: i32, h: i32) {
        if self.joining_in_popup() {
            self.render_joining_modal(canvas, w, h);
            return;
        }
        let Some(popup) = self.join_check.as_ref() else {
            return;
        };
        let name = server_title(&self.display_server_name(&popup.server_name, &popup.endpoint))
            .to_owned();
        let endpoint = self.display_server_endpoint(&popup.endpoint).into_owned();
        let problem = popup.problem.clone();
        let details_open = popup.details_open;
        let waited = popup.started.elapsed().as_secs();
        let dot_tick = popup.started.elapsed().as_millis() / 400;

        canvas.blend_rect_phys(
            0,
            0,
            canvas.phys_width as i32,
            canvas.phys_height as i32,
            [0x0B, 0x0F, 0x15, 0xC4],
        );

        let cw = 600.min(w - 40).max(360);
        let inner = cw - 48;
        // Height: header 76, steps 112, then the problem block, then the buttons.
        let mut problem_h = 0;
        let mut advice_h = Vec::new();
        let mut details_h = 0;
        if let Some(p) = &problem {
            problem_h += 16 + 26 + 24;
            for line in p.advice {
                let lh = text_box_height(canvas, FONT, line, inner - 18, wrapped_line_step(13), 13, 400);
                advice_h.push(lh);
                problem_h += lh + 4;
            }
            problem_h += 30;
            if details_open {
                let details = self.display_redacted_text(&p.details).into_owned();
                details_h =
                    text_box_height(canvas, FONT, &details, inner - 24, wrapped_line_step(12), 12, 400)
                        + 20;
                problem_h += details_h + 8;
            }
        }
        let ch = 76 + 112 + problem_h + 70;
        let cx = (w - cw) / 2;
        let cy = ((h - ch) / 2).max(10);
        let accent = match &problem {
            Some(p) if p.join_anyway => COL_STATUS_WARN,
            Some(_) => COL_DANGER,
            None => COL_ACCENT_BRAND,
        };

        canvas.round_rect_sheen(
            cx,
            cy,
            cw,
            ch,
            3,
            COL_BG_SURFACE,
            COL_BG_SIDEBAR,
            Some(COL_BORDER),
            Some(COL_TOP_HIGHLIGHT),
        );
        canvas.fill_rect(cx + 20, cy + 1, cw - 40, 3, accent);

        // Header: server badge, name, address.
        let badge = 40;
        canvas.round_rect(
            cx + 24,
            cy + 20,
            badge,
            badge,
            8,
            Some(COL_PILL_ACTIVE_BG),
            Some(COL_ACCENT_BRAND),
        );
        draw_icon(canvas, NavIcon::Servers, cx + 24 + 9, cy + 20 + 9, 22, COL_BRAND_BRIGHT);
        let text_x = cx + 24 + badge + 14;
        draw_text_box(
            canvas,
            text_x,
            cy + 20,
            cx + cw - 24 - text_x,
            22,
            &name,
            FONT,
            17,
            700,
            COL_TEXT_CRISP,
        );
        canvas.draw_text_styled(text_x, cy + 44, &endpoint, FONT, 12, 500, COL_TEXT_SECONDARY);

        // Steps: You > AmericasM > Server.
        let steps_y = cy + 76 + 8;
        let server_state = match &problem {
            None => StepState::Working,
            Some(_) => StepState::Failed,
        };
        let server_line = match &problem {
            None => format!("Waiting for an answer... {waited} s"),
            Some(p) if p.title == "The server is full" => "Full".to_owned(),
            Some(_) => "No go".to_owned(),
        };
        let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
        let steps = [
            ("You", "Ready to play".to_owned(), StepState::Done),
            ("AmericasM", version, StepState::Done),
            ("Server", server_line, server_state),
        ];
        draw_step_row(canvas, cx + 24, inner, steps_y, &steps, accent, dot_tick);

        // Only the popup's own buttons take clicks.
        self.hit_rects.clear();
        let mut y = cy + 76 + 112;
        if let Some(p) = &problem {
            canvas.fill_rect(cx + 24, y, inner, 1, COL_BORDER);
            y += 16;
            canvas.draw_text_styled(cx + 24, y, p.title, FONT, 17, 700, accent);
            y += 26;
            canvas.draw_text_styled(cx + 24, y, "What can you do?", FONT, 13, 700, COL_TEXT_PRIMARY);
            y += 24;
            for (line, lh) in p.advice.iter().zip(&advice_h) {
                canvas.fill_circle((cx + 28) as f32, (y + 9) as f32, 2.2, COL_TEXT_SECONDARY);
                draw_text_box(canvas, cx + 42, y, inner - 18, *lh, line, FONT, 13, 400, COL_TEXT_SECONDARY);
                y += lh + 4;
            }
            y += 6;
            let toggle = if details_open {
                "Hide error details"
            } else {
                "Show error details"
            };
            let (tw, th) = OverlayCanvas::measure_text(toggle, FONT, 12, 600);
            let hover = self.hover_mix(HitAction::JoinCheckToggleDetails);
            canvas.draw_text_styled(
                cx + 24,
                y,
                toggle,
                FONT,
                12,
                600,
                mix_rgba(COL_ACCENT_BLUE, COL_TEXT_CRISP, hover),
            );
            self.hit_rects.push((
                HitRect::new(cx + 20, y - 4, tw + 8, th + 8),
                HitAction::JoinCheckToggleDetails,
            ));
            y += 24;
            if details_open {
                let details = self.display_redacted_text(&p.details).into_owned();
                canvas.round_rect(cx + 24, y, inner, details_h, 6, Some(COL_BG_INSET), Some(COL_BORDER));
                draw_text_box(
                    canvas,
                    cx + 36,
                    y + 10,
                    inner - 24,
                    details_h - 20,
                    &details,
                    FONT,
                    12,
                    400,
                    COL_TEXT_SECONDARY,
                );
            }
        }

        let by = cy + ch - 56;
        let mut right = cx + cw - 24;
        let mut place = |label: &str, width: i32| {
            let r = HitRect::new(right - width, by, width, 38);
            right -= width + 10;
            let _ = label;
            r
        };
        if let Some(p) = &problem {
            let reconnect = place("Reconnect", 150);
            let anyway = p.join_anyway.then(|| place("Join anyway", 140));
            let close = place("Close", 110);
            self.action_button(canvas, reconnect, "Reconnect", true, HitAction::JoinCheckRetry);
            if let Some(r) = anyway {
                self.ghost_button(canvas, r, "Join anyway", HitAction::JoinCheckJoinAnyway);
            }
            self.ghost_button(canvas, close, "Close", HitAction::JoinCheckClose);
        } else {
            let cancel = place("Cancel", 120);
            self.ghost_button(canvas, cancel, "Cancel", HitAction::JoinCheckClose);
        }
    }
}

impl StandaloneOverlayUi {
    /// Hands the open check an answer, as its worker thread would, and polls it. For tests.
    #[doc(hidden)]
    pub fn answer_join_check(
        &mut self,
        answer: Result<ServerAnswer, ServerProblem>,
    ) -> Option<OverlayCommand> {
        let popup = self.join_check.as_mut()?;
        popup.cancel.store(true, Ordering::Release);
        let (tx, rx) = mpsc::channel();
        tx.send(answer).expect("send the answer");
        popup.result = Some(rx);
        self.poll_join_check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use americasm_browser::ServerPingResult;

    fn ui_checking(endpoint: &str) -> StandaloneOverlayUi {
        let mut ui = StandaloneOverlayUi::new("https://masterlist.example/servers");
        let cmd = ui.start_join_check(endpoint.to_owned(), "Bay".to_owned(), ServerProfile::default());
        assert_eq!(cmd, None, "the check runs first");
        assert!(ui.join_check.as_ref().is_some_and(JoinCheckPopup::checking));
        ui
    }

    fn status(players: u16) -> ServerPingResult {
        ServerPingResult {
            addr: "127.0.0.1:30120".parse().unwrap(),
            name: "Bay".to_owned(),
            profile: ServerProfile::default(),
            players,
            max_players: 32,
            rtt_ms: 9,
        }
    }

    fn connect(endpoint: &str) -> Option<OverlayCommand> {
        Some(OverlayCommand::Connect {
            endpoint: endpoint.to_owned(),
            server_name: "Bay".to_owned(),
        })
    }

    #[test]
    fn an_answering_server_is_joined_at_once_with_the_loading_screen() {
        let mut ui = ui_checking("127.0.0.1:30120");
        assert_eq!(ui.poll_join_check(), None, "no answer yet");
        let cmd = ui.answer_join_check(Ok(ServerAnswer {
            rtt_ms: 9,
            status: Some(status(3)),
        }));
        assert_eq!(cmd, connect("127.0.0.1:30120"));
        assert!(ui.join_check.is_none());
        assert_eq!(ui.screen, OverlayScreen::Loading);
        assert_eq!(ui.browser_store.recent_history(1)[0].endpoint, "127.0.0.1:30120");
    }

    #[test]
    fn a_problem_stays_on_screen_and_join_anyway_only_where_it_can_work() {
        let mut ui = ui_checking("127.0.0.1:30120");
        assert_eq!(ui.answer_join_check(Err(ServerProblem::Version { theirs: 9 })), None);
        let popup = ui.join_check.as_ref().expect("popup stays");
        assert_eq!(popup.problem.as_ref().unwrap().title, "The server runs a different version");
        // Another version can't be joined anyway.
        assert_eq!(ui.join_check_action(HitAction::JoinCheckJoinAnyway), None);
        assert!(ui.join_check.is_some());
        assert_eq!(ui.screen, OverlayScreen::StartupBrowser);

        let mut ui = ui_checking("127.0.0.1:30120");
        assert_eq!(ui.answer_join_check(Ok(ServerAnswer { rtt_ms: 9, status: Some(status(32)) })), None);
        assert_eq!(ui.join_check.as_ref().unwrap().problem.as_ref().unwrap().title, "The server is full");
        assert_eq!(ui.join_check_action(HitAction::JoinCheckJoinAnyway), connect("127.0.0.1:30120"));
    }

    #[test]
    fn enter_asks_again_escape_closes_and_a_lost_worker_counts_as_stopped() {
        let mut ui = ui_checking("127.0.0.1:30120");
        assert_eq!(ui.answer_join_check(Err(ServerProblem::NoAnswer { refused: false })), None);
        assert!(!ui.join_check.as_ref().unwrap().checking());
        assert_eq!(ui.on_enter(), None);
        assert!(ui.join_check.as_ref().unwrap().checking(), "Enter runs the check again");
        assert_eq!(ui.on_enter(), None, "Enter waits while the check runs");
        assert_eq!(ui.on_escape(), None);
        assert!(ui.join_check.is_none());
        assert_eq!(ui.screen, OverlayScreen::StartupBrowser);

        let mut ui = ui_checking("127.0.0.1:30120");
        let popup = ui.join_check.as_mut().unwrap();
        popup.result = Some(mpsc::channel().1);
        assert_eq!(ui.poll_join_check(), None);
        assert_eq!(ui.join_check.as_ref().unwrap().problem.as_ref().unwrap().title, "The join check stopped");
    }

    #[test]
    fn the_popup_takes_every_click_and_shows_its_own_buttons() {
        let mut ui = StandaloneOverlayUi::new("https://masterlist.example/servers");
        let mut canvas = OverlayCanvas::new(1920, 1080);
        let hud = InWorldHudSnapshot::default();
        ui.render(&mut canvas, &hud);
        let fp_before = ui.compute_ui_fingerprint(1920, 1080, &hud);
        let _ = ui.start_join_check("127.0.0.1:30120".to_owned(), "Bay".to_owned(), ServerProfile::default());
        assert_ne!(fp_before, ui.compute_ui_fingerprint(1920, 1080, &hud));
        ui.render(&mut canvas, &hud);
        let actions: Vec<HitAction> = ui.hit_rects.iter().map(|&(_, a)| a).collect();
        assert_eq!(actions, vec![HitAction::JoinCheckClose]);

        let _ = ui.answer_join_check(Err(ServerProblem::NoAnswer { refused: false }));
        ui.render(&mut canvas, &hud);
        let actions: Vec<HitAction> = ui.hit_rects.iter().map(|&(_, a)| a).collect();
        for a in [
            HitAction::JoinCheckToggleDetails,
            HitAction::JoinCheckRetry,
            HitAction::JoinCheckJoinAnyway,
            HitAction::JoinCheckClose,
        ] {
            assert!(actions.contains(&a), "{a:?} missing from {actions:?}");
        }
        let fp_closed = ui.compute_ui_fingerprint(1920, 1080, &hud);
        let _ = ui.join_check_action(HitAction::JoinCheckToggleDetails);
        assert!(ui.join_check.as_ref().unwrap().details_open);
        assert_ne!(fp_closed, ui.compute_ui_fingerprint(1920, 1080, &hud));
        ui.render(&mut canvas, &hud);
    }

    #[test]
    fn the_join_stays_in_the_popup_until_the_world_loads() {
        let mut ui = ui_checking("127.0.0.1:30120");
        let _ = ui.answer_join_check(Ok(ServerAnswer { rtt_ms: 5, status: None }));
        let mut canvas = OverlayCanvas::new(1920, 1080);
        let hud = InWorldHudSnapshot::default();
        for stage in [
            LoadingStage::Resolving,
            LoadingStage::Connecting,
            LoadingStage::Authenticating,
        ] {
            ui.set_loading_stage(stage);
            ui.join_pace = None;
            assert!(ui.joining_in_popup(), "{stage:?}");
            ui.render(&mut canvas, &hud);
            let actions: Vec<HitAction> = ui.hit_rects.iter().map(|&(_, a)| a).collect();
            assert_eq!(actions, vec![HitAction::ClickCancelLoading], "{stage:?}");
        }
        ui.set_loading_resource_progress(3, 29);
        assert_eq!(ui.joining_status(), "Checking resources 3/29");
        // While files download, the step, the line and the bar all count files.
        ui.set_loading_download(Some(crate::join_gate::LoadingDownload {
            files_done: 40,
            files_total: 150,
            bytes_done: 9 << 20,
            bytes_total: 10 << 20,
            ..Default::default()
        }));
        assert_eq!(ui.joining_counts(), Some((40, 150)));
        assert!(ui.joining_status().starts_with("Downloading resources 40/150"));
        assert_eq!(ui.joining_bar_pct(), 30 + 40 * 70 / 150);
        ui.set_loading_download(None);
        let before = ui.compute_ui_fingerprint(1920, 1080, &hud);
        ui.set_loading_resource_progress(4, 29);
        assert_ne!(before, ui.compute_ui_fingerprint(1920, 1080, &hud));

        ui.set_loading_failures(vec![("cars".to_owned(), "timed out".to_owned())]);
        ui.render(&mut canvas, &hud);
        let actions: Vec<HitAction> = ui.hit_rects.iter().map(|&(_, a)| a).collect();
        for a in [
            HitAction::ClickRetryResources,
            HitAction::ClickJoinAnyway,
            HitAction::ClickCancelLoading,
        ] {
            assert!(actions.contains(&a), "{a:?} missing from {actions:?}");
        }

        ui.set_loading_failures(vec![]);
        ui.set_loading_stage(LoadingStage::SyncingResources);
        ui.join_pace = None;
        assert!(!ui.joining_in_popup(), "the resources load on the full loading screen");
        ui.render(&mut canvas, &hud);
        assert_eq!(ui.screen, OverlayScreen::Loading);
    }

    #[test]
    fn a_fast_join_still_shows_each_step_for_a_moment() {
        let mut ui = ui_checking("127.0.0.1:30120");
        let _ = ui.answer_join_check(Ok(ServerAnswer { rtt_ms: 5, status: None }));
        ui.set_loading_stage(LoadingStage::LoadingWorld);
        assert!(ui.joining_in_popup(), "the popup has not shown the steps yet");
        assert_eq!(ui.shown_join_stage(), LoadingStage::Resolving);
        ui.advance_join_pace();
        assert_eq!(ui.shown_join_stage(), LoadingStage::Resolving, "a step stays a moment");
        let mut shown = vec![ui.shown_join_stage()];
        for _ in 0..3 {
            let (stage, _) = ui.join_pace.unwrap();
            ui.join_pace = Some((stage, Instant::now() - JOIN_STEP_MIN));
            ui.advance_join_pace();
            shown.push(ui.shown_join_stage());
        }
        assert_eq!(
            shown,
            vec![
                LoadingStage::Resolving,
                LoadingStage::Connecting,
                LoadingStage::Authenticating,
                LoadingStage::SyncingResources,
            ]
        );
        assert!(!ui.joining_in_popup());
        // Resources already past show as all in, not 0 of them.
        ui.join_pace = Some((LoadingStage::SyncingResources, Instant::now()));
        ui.set_loading_resource_progress(0, 150);
        assert_eq!(ui.joining_counts(), Some((150, 150)));
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StepState {
    Done,
    Working,
    Failed,
    /// Not reached yet.
    Waiting,
}

/// A row of step circles joined by lines, each with its name and a line under it.
fn draw_step_row(
    canvas: &mut OverlayCanvas,
    x0: i32,
    inner: i32,
    steps_y: i32,
    steps: &[(&str, String, StepState)],
    accent: [u8; 4],
    dot_tick: u128,
) {
    let n = steps.len().max(1) as i32;
    let col_w = inner / n;
    let r = 20.0f32;
    let centers: Vec<i32> = (0..n).map(|i| x0 + col_w * i + col_w / 2).collect();
    let cyc = steps_y + 22;
    for i in 0..steps.len().saturating_sub(1) {
        let lit = steps[i + 1].2 != StepState::Waiting;
        canvas.fill_rect(
            centers[i] + r as i32 + 6,
            cyc - 1,
            centers[i + 1] - centers[i] - 2 * (r as i32 + 6),
            2,
            if lit { COL_ACCENT_BRAND } else { COL_BORDER },
        );
    }
    for (i, (label, line, state)) in steps.iter().enumerate() {
        let x = centers[i];
        let (ring, fill) = match state {
            StepState::Done => (COL_ACCENT_BRAND, COL_PILL_ACTIVE_BG),
            StepState::Working => (COL_ACCENT_BRAND, COL_BG_INSET),
            StepState::Failed => (accent, COL_BG_INSET),
            StepState::Waiting => (COL_BORDER, COL_BG_INSET),
        };
        canvas.fill_circle(x as f32, cyc as f32, r, fill);
        canvas.stroke_circle(x as f32, cyc as f32, r, 2.0, ring);
        match state {
            StepState::Done => draw_icon(canvas, NavIcon::Check, x - 10, cyc - 10, 20, COL_BRAND_BRIGHT),
            StepState::Failed => draw_icon(canvas, NavIcon::Close, x - 9, cyc - 9, 18, accent),
            StepState::Working => {
                // Three dots that fill one by one while waiting.
                let lit = (dot_tick % 3) as i32;
                for d in 0..3 {
                    let col = if d <= lit { COL_BRAND_BRIGHT } else { COL_BORDER };
                    canvas.fill_circle((x - 8 + d * 8) as f32, cyc as f32, 2.6, col);
                }
            }
            StepState::Waiting => {}
        }
        let label_col = if *state == StepState::Waiting {
            COL_TEXT_SECONDARY
        } else {
            COL_TEXT_CRISP
        };
        let (lw, _) = OverlayCanvas::measure_text(label, FONT, 14, 700);
        canvas.draw_text_styled(x - lw / 2, cyc + 28, label, FONT, 14, 700, label_col);
        let line_col = match state {
            StepState::Failed => accent,
            _ => COL_TEXT_SECONDARY,
        };
        let (tw, _) = OverlayCanvas::measure_text(line, FONT, 12, 400);
        let tw = tw.min(col_w - 8);
        draw_text_box(canvas, x - tw / 2, cyc + 48, col_w - 8, 18, line, FONT, 12, 400, line_col);
    }
}


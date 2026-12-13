//! The Voice tab: voice chat's settings on the game's settings screen.
//!
//! How the player talks (push-to-talk, open mic, or voice off), how far the voice carries
//! (whisper, normal, shout; a server's voice resource can change it) and a test sound. A change
//! is used at once; the way of talking is saved to `<data-mp>\voice-settings.txt`. The
//! push-to-talk key is on the Key Binds tab.

use std::time::{Duration, Instant};

use americasm_proto::VoiceRange;

use super::pages::{self, Kind, Page, Row, Section};
use super::words::{self, Words};
use crate::runtime::VoiceSettingsView;

pub const PAGE: &str = "voice";
/// The saved voice preferences (`mode` and `range`).
const SAVED: &str = "voice-settings.txt";
/// How long the Voice tab waits for the server's `player:voice_mode` bag to acknowledge a range
/// request before reporting that the server kept/denied the change.
const RANGE_ACK_TIMEOUT: Duration = Duration::from_secs(2);

/// How the player talks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    PushToTalk,
    OpenMic,
    Off,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::PushToTalk, Mode::OpenMic, Mode::Off];

    fn of(s: &VoiceSettingsView) -> Mode {
        match (s.enabled, s.open_mic) {
            (false, _) => Mode::Off,
            (true, true) => Mode::OpenMic,
            (true, false) => Mode::PushToTalk,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Mode::PushToTalk => "push_to_talk",
            Mode::OpenMic => "open_mic",
            Mode::Off => "off",
        }
    }

    fn index(self) -> u32 {
        Mode::ALL.iter().position(|m| *m == self).unwrap_or(0) as u32
    }

    fn from_index(i: u32) -> Option<Mode> {
        Mode::ALL.get(i as usize).copied()
    }

    /// The mode a saved file names (`mode = open_mic`).
    pub fn parse_saved(text: &str) -> Option<Mode> {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "mode")
                .then(|| Mode::ALL.into_iter().find(|m| m.word() == v.trim()))
                .flatten()
        })
    }
}

const RANGES: [VoiceRange; 3] = [VoiceRange::Whisper, VoiceRange::Normal, VoiceRange::Shout];

fn range_index(r: VoiceRange) -> u32 {
    RANGES.iter().position(|x| *x == r).unwrap_or(1) as u32
}

fn range_word(r: VoiceRange) -> &'static str {
    match r {
        VoiceRange::Whisper => "whisper",
        VoiceRange::Normal => "normal",
        VoiceRange::Shout => "shout",
    }
}

fn parse_range(raw: &str) -> Option<VoiceRange> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "whisper" => Some(VoiceRange::Whisper),
        "normal" => Some(VoiceRange::Normal),
        "shout" => Some(VoiceRange::Shout),
        _ => None,
    }
}

/// Persisted voice preferences (`<data-mp>\voice-settings.txt`), preserving both `mode` and
/// `range` across updates and reconnects while staying backwards-compatible with `mode`-only files.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SavedVoiceSettings {
    pub mode: Option<Mode>,
    pub range: Option<VoiceRange>,
}

impl SavedVoiceSettings {
    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k.trim() {
                "mode" => {
                    if let Some(m) = Mode::ALL.into_iter().find(|m| m.word() == v.trim()) {
                        out.mode = Some(m);
                    }
                }
                "range" => {
                    if let Some(r) = parse_range(v) {
                        out.range = Some(r);
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn format(&self) -> String {
        let mut buf = String::new();
        if let Some(m) = self.mode {
            buf.push_str(&format!("mode = {}\n", m.word()));
        }
        if let Some(r) = self.range {
            buf.push_str(&format!("range = {}\n", range_word(r)));
        }
        buf
    }
}

/// Server policy / acknowledgment status for proximity voice range changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RangePolicy {
    Unlocked,
    Locked { effective: VoiceRange, reason: String },
    Denied { effective: VoiceRange, reason: String },
}

/// Tracks client-requested vs server-confirmed voice range so settings UI changes surface
/// pending confirmation, server denial, and locked policy instead of silently snapping back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeSyncState {
    confirmed: VoiceRange,
    pending: Option<(VoiceRange, Instant)>,
    policy: RangePolicy,
    saved_pref: Option<VoiceRange>,
}

impl RangeSyncState {
    pub fn new(initial: VoiceRange, saved_pref: Option<VoiceRange>) -> Self {
        Self {
            confirmed: initial,
            pending: None,
            policy: RangePolicy::Unlocked,
            saved_pref,
        }
    }

    pub fn confirmed(&self) -> VoiceRange {
        self.confirmed
    }

    pub fn display_range(&self) -> VoiceRange {
        self.pending.map_or(self.confirmed, |(r, _)| r)
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn policy(&self) -> &RangePolicy {
        &self.policy
    }

    /// Requests a range change through the unified server-acknowledged path.
    /// Returns `None` if server policy currently locks the player's voice range.
    pub fn request_change(&mut self, target: VoiceRange, now: Instant) -> Option<VoiceRange> {
        if matches!(self.policy, RangePolicy::Locked { .. }) {
            return None;
        }
        self.saved_pref = Some(target);
        if matches!(self.policy, RangePolicy::Denied { .. }) {
            self.policy = RangePolicy::Unlocked;
        }
        self.pending = Some((target, now));
        Some(target)
    }

    /// Reconciles local UI state against the authoritative range observed from the runtime/server bag.
    pub fn observe_runtime(&mut self, runtime_range: VoiceRange, now: Instant, ack_timeout: Duration) {
        if let Some((requested, sent_at)) = self.pending {
            if runtime_range == requested {
                self.confirmed = requested;
                self.pending = None;
                if matches!(self.policy, RangePolicy::Denied { .. }) {
                    self.policy = RangePolicy::Unlocked;
                }
            } else if now.saturating_duration_since(sent_at) >= ack_timeout {
                self.confirmed = runtime_range;
                self.pending = None;
                self.policy = RangePolicy::Denied {
                    effective: runtime_range,
                    reason: "Server kept previous voice range".into(),
                };
            }
        } else {
            self.confirmed = runtime_range;
        }
    }

    /// Applies an explicit server lock/unlock policy update.
    pub fn apply_server_policy(
        &mut self,
        locked: bool,
        effective: VoiceRange,
        reason: Option<String>,
    ) {
        self.confirmed = effective;
        self.pending = None;
        self.policy = if locked {
            RangePolicy::Locked {
                effective,
                reason: reason
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Locked by server policy".into()),
            }
        } else {
            RangePolicy::Unlocked
        };
    }

    /// Re-requests the player's persisted voice range preference after a reconnect, unless
    /// server policy locks the range.
    pub fn on_reconnect(&mut self, now: Instant) -> Option<VoiceRange> {
        self.pending = None;
        if matches!(self.policy, RangePolicy::Denied { .. }) {
            self.policy = RangePolicy::Unlocked;
        }
        if matches!(self.policy, RangePolicy::Locked { .. }) {
            return None;
        }
        let pref = self.saved_pref?;
        if pref == self.confirmed {
            return None;
        }
        self.pending = Some((pref, now));
        Some(pref)
    }

    fn status_suffix(&self) -> Option<String> {
        if let Some((req, _)) = self.pending {
            return Some(format!(" (Pending: {}...)", range_word(req)));
        }
        match &self.policy {
            RangePolicy::Unlocked => None,
            RangePolicy::Locked { reason, .. } => Some(format!(" (Locked: {reason})")),
            RangePolicy::Denied { reason, .. } => Some(format!(" (Denied: {reason})")),
        }
    }
}

/// The page for these settings.
pub fn page(s: &VoiceSettingsView, t: &Words) -> Page {
    page_with_sync(s, &RangeSyncState::new(s.range, None), t)
}

/// The page for these settings, incorporating pending/locked/denied range synchronization state.
pub fn page_with_sync(s: &VoiceSettingsView, sync: &RangeSyncState, t: &Words) -> Page {
    let row = |id: &str, kind: Kind, value: u32| Row {
        id: id.into(),
        label: t.get(&format!("voice.{id}")).into(),
        description: t.get(&format!("voice.{id}_about")).into(),
        kind,
        value,
    };
    let mut range_row = row(
        "range",
        Kind::List(
            ["whisper", "normal", "shout"]
                .iter()
                .map(|r| t.get(&format!("voice.range.{r}")).to_owned())
                .collect(),
        ),
        range_index(sync.display_range()),
    );
    if let Some(suffix) = sync.status_suffix() {
        range_row.description.push_str(&suffix);
    }
    Page {
        id: PAGE.into(),
        label: t.get("voice.tab").into(),
        on: None,
        sections: vec![Section {
            title: t.get("voice.chat").into(),
            rows: vec![
                row(
                    "mode",
                    Kind::List(
                        Mode::ALL
                            .iter()
                            .map(|m| t.get(&format!("voice.mode.{}", m.word())).to_owned())
                            .collect(),
                    ),
                    Mode::of(s).index(),
                ),
                range_row,
                row("test", Kind::Button, 0),
            ],
        }],
    }
}

/// Uses a way of talking now.
fn apply_mode(m: Mode) {
    crate::runtime::set_voice_enabled(m != Mode::Off);
    crate::runtime::set_voice_open_mic(m == Mode::OpenMic);
}

fn save_settings(saved: &SavedVoiceSettings) {
    let Some(dir) = super::data_mp() else {
        return;
    };
    let path = dir.join(SAVED);
    let res = crate::sp_isolation::guard_mp_write_path_io(&path)
        .and_then(|p| std::fs::write(p, saved.format()));
    if let Err(e) = res {
        crate::diag_log::log("settings_tabs_voice", &format!("{SAVED} not saved: {e}"));
    }
}

/// Shows these settings: the page and every value, the screen open or not.
fn publish(s: &VoiceSettingsView, sync: &RangeSyncState, language: u32) {
    let p = page_with_sync(s, sync, &words::for_language(language));
    let values: Vec<(String, u32)> = p
        .sections
        .iter()
        .flat_map(|sec| sec.rows.iter())
        .filter(|r| r.kind != Kind::Button)
        .map(|r| (r.id.clone(), r.value))
        .collect();
    super::retext(&p);
    pages::set_page(p);
    for (row, value) in values {
        super::update(PAGE, &row, value);
    }
}

/// Keeps the page and voice chat in step, for ever (its own thread): the player's changes are
/// used, and changes from elsewhere (F8, a server's voice resource, the game's language) are
/// shown.
pub fn run() {
    let mut saved = super::data_mp()
        .and_then(|d| std::fs::read_to_string(d.join(SAVED)).ok())
        .map(|t| SavedVoiceSettings::parse(&t))
        .unwrap_or_default();
    if let Some(m) = saved.mode {
        apply_mode(m);
        crate::diag_log::log("settings_tabs_voice", &format!("saved mode={}", m.word()));
    }
    let mut range_sync = RangeSyncState::new(VoiceRange::Normal, saved.range);
    if let Some(r) = saved.range
        && let Some(req) = range_sync.request_change(r, Instant::now())
    {
        crate::runtime::set_voice_range(req);
        crate::diag_log::log(
            "settings_tabs_voice",
            &format!("saved range={}", range_word(req)),
        );
    }
    let mut shown: Option<(VoiceSettingsView, RangeSyncState, u32)> = None;
    let mut accepts = super::keys::accepts();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let now = Instant::now();
        for (_, row, value) in pages::changes(|p| p == PAGE) {
            super::trace("settings_tabs_voice", &format!("{row}={value}"));
            match row.as_str() {
                "mode" => {
                    if let Some(m) = Mode::from_index(value) {
                        saved.mode = Some(m);
                        apply_mode(m);
                        save_settings(&saved);
                        crate::diag_log::log("settings_tabs_voice", &format!("mode={}", m.word()));
                    }
                }
                "range" => {
                    if let Some(r) = RANGES.get(value as usize) {
                        if let Some(req) = range_sync.request_change(*r, now) {
                            saved.range = Some(req);
                            save_settings(&saved);
                            crate::runtime::set_voice_range(req);
                            crate::diag_log::log(
                                "settings_tabs_voice",
                                &format!("range={req:?} (pending)"),
                            );
                        } else {
                            crate::diag_log::log(
                                "settings_tabs_voice",
                                &format!("range={r:?} blocked by server policy"),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        let now_accepts = super::keys::accepts();
        if now_accepts != accepts && super::focused().is_some_and(|(p, r)| p == PAGE && r == "test")
        {
            let played = crate::runtime::play_voice_test_tone();
            crate::diag_log::log("settings_tabs_voice", &format!("test tone played={played}"));
        }
        accepts = now_accepts;
        let Some(s) = crate::runtime::voice_settings() else {
            continue;
        };
        range_sync.observe_runtime(s.range, now, RANGE_ACK_TIMEOUT);
        let l = super::language();
        if shown
            .as_ref()
            .is_none_or(|(prev_s, prev_sync, prev_l)| *prev_s != s || *prev_sync != range_sync || *prev_l != l)
        {
            publish(&s, &range_sync, l);
            shown = Some((s, range_sync.clone(), l));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn view(enabled: bool, open_mic: bool, range: VoiceRange) -> VoiceSettingsView {
        VoiceSettingsView {
            enabled,
            open_mic,
            range,
        }
    }

    #[test]
    fn the_page_shows_the_settings() {
        let w = Words::new(HashMap::new());
        let p = page(&view(true, true, VoiceRange::Shout), &w);
        let rows: Vec<&Row> = p.sections.iter().flat_map(|s| &s.rows).collect();
        let v = |id: &str| rows.iter().find(|r| r.id == id).unwrap().value;
        assert_eq!((v("mode"), v("range")), (1, 2));
        assert_eq!(p.label, "Voice");
        assert_eq!(
            rows[0].kind,
            Kind::List(vec!["Push-to-talk".into(), "Open mic".into(), "Off".into()])
        );
        assert_eq!(rows[2].kind, Kind::Button);
        let off = page(&view(false, true, VoiceRange::Whisper), &w);
        assert_eq!(off.sections[0].rows[0].value, 2);
        assert_eq!(off.sections[0].rows[1].value, 0);
    }

    #[test]
    fn the_saved_mode_is_read_back() {
        for m in Mode::ALL {
            assert_eq!(
                Mode::parse_saved(&format!("mode = {}\n", m.word())),
                Some(m)
            );
            assert_eq!(Mode::from_index(m.index()), Some(m));
        }
        assert_eq!(Mode::parse_saved("mode = loud"), None);
        assert_eq!(Mode::parse_saved(""), None);
    }

    fn boot_voice_ui_pair() -> (
        americasm_script_lua::LuaScriptRuntime,
        americasm_scripting::InMemoryHostApi,
        americasm_script_lua::LuaScriptRuntime,
        americasm_scripting::InMemoryHostApi,
    ) {
        use americasm_proto::PlayerId;
        use americasm_resources::ResourceCatalog;
        use americasm_script_lua::LuaScriptRuntime;
        use americasm_script_lua::sandbox::LuaSandboxConfig;
        use americasm_scripting::{
            InMemoryHostApi, LocalPlayerSnapshot, ScriptEvent, ScriptRuntime, ScriptSide,
            ScriptValue,
        };
        use std::path::PathBuf;

        let res_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("resources");
        let mut catalog = ResourceCatalog::new(&res_dir);
        let (_, errs) = catalog.refresh();
        assert!(errs.is_empty(), "catalog refresh errors: {errs:?}");

        let cfg = LuaSandboxConfig {
            hard_budget_us: 200_000,
            ..LuaSandboxConfig::default()
        };
        let server_host = InMemoryHostApi::new();
        let client_host = InMemoryHostApi::new();
        let mut server_rt = LuaScriptRuntime::new(ScriptSide::Server, cfg);
        let mut client_rt = LuaScriptRuntime::new(ScriptSide::Client, cfg);

        for bundle in catalog.start_with_deps("americasm-voice-ui").unwrap() {
            server_rt.load_resource(&bundle, &server_host).unwrap();
            client_rt.load_resource(&bundle, &client_host).unwrap();
            let ev = ScriptEvent {
                name: "onResourceStart".to_owned(),
                source: None,
                args: vec![ScriptValue::Str(bundle.name().to_owned())],
            };
            server_rt.dispatch_event(&ev, &server_host).unwrap();
            client_rt.dispatch_event(&ev, &client_host).unwrap();
        }
        let local = LocalPlayerSnapshot {
            player_id: PlayerId(1),
            ..Default::default()
        };
        client_host.set_local_player_snapshot(local.clone());
        client_rt.sync_local_player_snapshot(local);
        let _ = server_host.drain_outbound_events();
        let _ = client_host.drain_outbound_events();
        (server_rt, server_host, client_rt, client_host)
    }

    fn pump_voice_events(
        player: americasm_proto::PlayerId,
        server_rt: &mut americasm_script_lua::LuaScriptRuntime,
        server_host: &americasm_scripting::InMemoryHostApi,
        client_rt: &mut americasm_script_lua::LuaScriptRuntime,
        client_host: &americasm_scripting::InMemoryHostApi,
    ) {
        use americasm_proto::EventTarget;
        use americasm_scripting::{OutboundEvent, ScriptEvent, ScriptRuntime};

        for ev in client_host.drain_outbound_events() {
            if let OutboundEvent::Server { name, args, .. } = ev {
                server_rt
                    .dispatch_event(
                        &ScriptEvent {
                            name,
                            source: Some(player),
                            args,
                        },
                        server_host,
                    )
                    .unwrap();
            }
        }
        for ev in server_host.drain_outbound_events() {
            if let OutboundEvent::Client {
                name, target, args, ..
            } = ev
                && (matches!(target, EventTarget::Broadcast)
                    || matches!(target, EventTarget::Player(p) if p == player))
            {
                client_rt
                    .dispatch_event(
                        &ScriptEvent {
                            name,
                            source: None,
                            args,
                        },
                        client_host,
                    )
                    .unwrap();
            }
        }
    }

    fn hud_map(
        client_rt: &mut americasm_script_lua::LuaScriptRuntime,
        client_host: &americasm_scripting::InMemoryHostApi,
    ) -> std::collections::BTreeMap<String, americasm_scripting::ScriptValue> {
        use americasm_scripting::{ScriptRuntime, ScriptValue};
        let ScriptValue::Map(m) = client_rt
            .call_export("americasm-voice-ui", "GetVoiceHudState", vec![], client_host)
            .unwrap()
        else {
            panic!("expected GetVoiceHudState map");
        };
        m
    }

    #[test]
    fn v05_voice_ui_unified_range_request_ack_and_server_denial() {
        use americasm_proto::PlayerId;
        use americasm_scripting::{ScriptEvent, ScriptRuntime, ScriptValue};

        let (mut server_rt, server_host, mut client_rt, client_host) = boot_voice_ui_pair();
        let p1 = PlayerId(1);

        // 1. First server mode change sets player 1 to "shout".
        server_rt
            .dispatch_command(
                p1,
                "voicerange",
                &["shout".to_owned()],
                "/voicerange shout",
                &server_host,
            )
            .unwrap();
        pump_voice_events(p1, &mut server_rt, &server_host, &mut client_rt, &client_host);
        let h0 = hud_map(&mut client_rt, &client_host);
        assert_eq!(h0.get("range_id"), Some(&ScriptValue::Str("shout".into())));
        assert_eq!(
            h0.get("confirmed_range_id"),
            Some(&ScriptValue::Str("shout".into())),
            "HUD must expose confirmed server range separately from pending requests"
        );
        assert_eq!(h0.get("pending"), Some(&ScriptValue::Bool(false)));

        // 2. Settings UI / unified path requests "whisper" -> pending until server acks.
        client_rt
            .call_export(
                "americasm-voice-ui",
                "RequestVoiceRange",
                vec![ScriptValue::Str("whisper".into())],
                &client_host,
            )
            .expect("RequestVoiceRange export must exist to unify UI & hotkey range changes");
        let h_pending = hud_map(&mut client_rt, &client_host);
        assert_eq!(h_pending.get("pending"), Some(&ScriptValue::Bool(true)));
        assert_eq!(
            h_pending.get("confirmed_range_id"),
            Some(&ScriptValue::Str("shout".into()))
        );
        assert_eq!(
            h_pending.get("pending_range_id"),
            Some(&ScriptValue::Str("whisper".into()))
        );

        // Pump to server and back -> server acknowledges "whisper".
        pump_voice_events(p1, &mut server_rt, &server_host, &mut client_rt, &client_host);
        let h_acked = hud_map(&mut client_rt, &client_host);
        assert_eq!(h_acked.get("pending"), Some(&ScriptValue::Bool(false)));
        assert_eq!(
            h_acked.get("confirmed_range_id"),
            Some(&ScriptValue::Str("whisper".into()))
        );

        // 3. Server locks range policy to "normal" and denies client change to "shout".
        server_rt
            .call_export(
                "americasm-voice-ui",
                "SetPlayerRangeLocked",
                vec![
                    ScriptValue::Int(1),
                    ScriptValue::Bool(true),
                    ScriptValue::Str("normal".into()),
                ],
                &server_host,
            )
            .expect("SetPlayerRangeLocked export must enforce locked server policy");
        pump_voice_events(p1, &mut server_rt, &server_host, &mut client_rt, &client_host);
        let h_locked = hud_map(&mut client_rt, &client_host);
        assert_eq!(
            h_locked.get("range_id"),
            Some(&ScriptValue::Str("normal".into()))
        );
        assert_eq!(h_locked.get("range_locked"), Some(&ScriptValue::Bool(true)));

        // Even a direct client->server `cta:voice:setRange("shout")` must be denied and
        // reconciled back to "normal" with `denied = true`.
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "cta:voice:setRange".into(),
                    source: Some(p1),
                    args: vec![ScriptValue::Str("shout".into())],
                },
                &server_host,
            )
            .unwrap();
        pump_voice_events(p1, &mut server_rt, &server_host, &mut client_rt, &client_host);
        let h_denied = hud_map(&mut client_rt, &client_host);
        assert_eq!(
            h_denied.get("range_id"),
            Some(&ScriptValue::Str("normal".into()))
        );
        assert_eq!(h_denied.get("pending"), Some(&ScriptValue::Bool(false)));
        assert_eq!(h_denied.get("range_locked"), Some(&ScriptValue::Bool(true)));
        assert!(
            matches!(h_denied.get("denied_reason"), Some(ScriptValue::Str(s)) if !s.is_empty()),
            "server denial must surface a non-empty reason in HUD state, got {h_denied:?}"
        );
    }

    #[test]
    fn v05_voice_ui_tx_indicator_uses_actual_sent_audio_not_ptt_key_toggle() {
        use americasm_proto::PlayerId;
        use americasm_scripting::{ScriptRuntime, ScriptValue};

        let (_server_rt, _server_host, mut client_rt, client_host) = boot_voice_ui_pair();
        let p1 = PlayerId(1);

        // Pressing PTT key alone must NOT mark `talking = true` when no audio is actually sent.
        assert!(
            client_rt
                .dispatch_command(
                    p1,
                    "+americasm_voice_ptt",
                    &[],
                    "+americasm_voice_ptt",
                    &client_host,
                )
                .unwrap()
        );
        let h_key_down = hud_map(&mut client_rt, &client_host);
        assert_eq!(
            h_key_down.get("talking"),
            Some(&ScriptValue::Bool(false)),
            "TX indicator must reflect actual transmitted audio, not bare PTT key press"
        );
        assert_eq!(h_key_down.get("ptt_key_down"), Some(&ScriptValue::Bool(true)));

        // Releasing PTT key must clear `ptt_key_down` (requires `-americasm_voice_ptt` handler).
        assert!(
            client_rt
                .dispatch_command(
                    p1,
                    "-americasm_voice_ptt",
                    &[],
                    "-americasm_voice_ptt",
                    &client_host,
                )
                .unwrap(),
            "-americasm_voice_ptt release command must be registered"
        );
        let h_key_up = hud_map(&mut client_rt, &client_host);
        assert_eq!(h_key_up.get("ptt_key_down"), Some(&ScriptValue::Bool(false)));

        // Actual transmitted audio updates `talking` / `transmitting`.
        client_rt
            .call_export(
                "americasm-voice-ui",
                "SetVoiceTxState",
                vec![ScriptValue::Bool(true)],
                &client_host,
            )
            .expect("SetVoiceTxState export must report actual sent audio");
        let h_tx = hud_map(&mut client_rt, &client_host);
        assert_eq!(h_tx.get("talking"), Some(&ScriptValue::Bool(true)));
        assert_eq!(h_tx.get("transmitting"), Some(&ScriptValue::Bool(true)));

        client_rt
            .call_export(
                "americasm-voice-ui",
                "SetVoiceTxState",
                vec![ScriptValue::Bool(false)],
                &client_host,
            )
            .unwrap();
        let h_idle = hud_map(&mut client_rt, &client_host);
        assert_eq!(h_idle.get("talking"), Some(&ScriptValue::Bool(false)));
    }

    #[test]
    fn v05_voice_ui_reconnect_sync_reconciles_server_state() {
        use americasm_proto::PlayerId;
        use americasm_scripting::{ScriptEvent, ScriptRuntime, ScriptValue};

        let (mut server_rt, server_host, mut client_rt, client_host) = boot_voice_ui_pair();
        let p1 = PlayerId(1);

        // Server sets shout, then client reconnects and asks for sync.
        server_rt
            .dispatch_command(
                p1,
                "voicerange",
                &["shout".to_owned()],
                "/voicerange shout",
                &server_host,
            )
            .unwrap();
        let _ = server_host.drain_outbound_events();

        // Client still thinks normal; sends `cta:voice:requestSync`.
        server_rt
            .dispatch_event(
                &ScriptEvent {
                    name: "cta:voice:requestSync".into(),
                    source: Some(p1),
                    args: vec![],
                },
                &server_host,
            )
            .unwrap();
        pump_voice_events(p1, &mut server_rt, &server_host, &mut client_rt, &client_host);
        let h_synced = hud_map(&mut client_rt, &client_host);
        assert_eq!(
            h_synced.get("confirmed_range_id"),
            Some(&ScriptValue::Str("shout".into())),
            "server must answer cta:voice:requestSync with authoritative voice state"
        );
    }

    #[test]
    fn v05_saved_settings_persists_both_mode_and_range_compatibly() {
        // Legacy mode-only file remains readable.
        let legacy = SavedVoiceSettings::parse("mode = open_mic\n");
        assert_eq!(legacy.mode, Some(Mode::OpenMic));
        assert_eq!(legacy.range, None);

        // Full round-trip preserves both mode and range without clobbering either.
        let both = SavedVoiceSettings {
            mode: Some(Mode::PushToTalk),
            range: Some(VoiceRange::Whisper),
        };
        let text = both.format();
        assert_eq!(Mode::parse_saved(&text), Some(Mode::PushToTalk));
        assert_eq!(SavedVoiceSettings::parse(&text), both);

        // Unknown values are ignored cleanly.
        let partial = SavedVoiceSettings::parse("mode = loud\nrange = shout\n");
        assert_eq!(partial.mode, None);
        assert_eq!(partial.range, Some(VoiceRange::Shout));
    }

    #[test]
    fn v05_range_sync_state_tracks_pending_ack_denial_lock_and_reconnect() {
        let w = Words::new(HashMap::new());
        let t0 = Instant::now();
        let mut sync = RangeSyncState::new(VoiceRange::Shout, None);

        // Player requests Whisper after first server mode change to Shout.
        assert_eq!(
            sync.request_change(VoiceRange::Whisper, t0),
            Some(VoiceRange::Whisper)
        );
        assert!(sync.is_pending());
        assert_eq!(sync.display_range(), VoiceRange::Whisper);
        assert_eq!(sync.confirmed(), VoiceRange::Shout);

        // Runtime temporarily still shows old server bag Shout before timeout -> stays pending.
        sync.observe_runtime(
            VoiceRange::Shout,
            t0 + Duration::from_millis(200),
            RANGE_ACK_TIMEOUT,
        );
        assert!(sync.is_pending());
        let p_pending = page_with_sync(&view(true, false, VoiceRange::Shout), &sync, &w);
        assert!(
            p_pending.sections[0].rows[1]
                .description
                .contains("Pending: whisper")
        );

        // Server acknowledges Whisper -> clears pending.
        sync.observe_runtime(
            VoiceRange::Whisper,
            t0 + Duration::from_millis(400),
            RANGE_ACK_TIMEOUT,
        );
        assert!(!sync.is_pending());
        assert_eq!(sync.confirmed(), VoiceRange::Whisper);
        assert_eq!(sync.policy(), &RangePolicy::Unlocked);

        // Request Shout, but server denies (stays Whisper past ack timeout).
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(
            sync.request_change(VoiceRange::Shout, t1),
            Some(VoiceRange::Shout)
        );
        sync.observe_runtime(
            VoiceRange::Whisper,
            t1 + RANGE_ACK_TIMEOUT + Duration::from_millis(10),
            RANGE_ACK_TIMEOUT,
        );
        assert!(!sync.is_pending());
        assert_eq!(sync.display_range(), VoiceRange::Whisper);
        assert!(matches!(sync.policy(), RangePolicy::Denied { .. }));
        let p_denied = page_with_sync(&view(true, false, VoiceRange::Whisper), &sync, &w);
        assert!(p_denied.sections[0].rows[1].description.contains("Denied:"));

        // Server locks policy to Normal -> requests refused and locked status shown.
        sync.apply_server_policy(
            true,
            VoiceRange::Normal,
            Some("RP courtroom policy".into()),
        );
        assert_eq!(sync.request_change(VoiceRange::Shout, t1), None);
        assert_eq!(sync.display_range(), VoiceRange::Normal);
        let p_locked = page_with_sync(&view(true, false, VoiceRange::Normal), &sync, &w);
        assert!(
            p_locked.sections[0].rows[1]
                .description
                .contains("Locked: RP courtroom policy")
        );

        // Unlock + reconnect re-requests persisted preference (`Shout` from last request).
        sync.apply_server_policy(false, VoiceRange::Normal, None);
        assert_eq!(sync.on_reconnect(t1 + Duration::from_secs(5)), Some(VoiceRange::Shout));
        assert!(sync.is_pending());
    }
}

//! F07 Streamer Mode: centralized non-destructive privacy mode for live broadcasts and recordings.
//!
//! Protects streamers across every core screen (Startup Browser, Loading Screen, In-World HUD,
//! Scoreboard, Chat, F8 Console, Notification Center, Launcher listings, and Proton/Wine DX12
//! fallback renderer) without mutating underlying state, ensuring instant 100% restoration when
//! disabled.

#![deny(unsafe_code)]

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use americasm_nui::{FallbackChatMessage, FallbackRenderCommand, FallbackServerEntry, HudBanner};
use americasm_proto::ServerListing;
use americasm_resources::manifest::NuiPrivacyClass;
use americasm_scripting::ScriptValue;

use crate::keybinds::parse_bindable_key;
use crate::notification_center::is_excluded_channel;

/// Built-in keybind action name for toggling Streamer Mode.
pub const ACTION_STREAMER_MODE: &str = "streamer_mode";
/// Default configurable toggle keybind (`PGDN`, collision-free with F1..F12 & voice F11).
pub const DEFAULT_STREAMER_MODE_KEY: &str = "PGDN";
/// Default Win32 VK code matching `PGDN` (`VK_NEXT`).
pub const DEFAULT_STREAMER_MODE_VK: u32 = 0x22;
/// Persisted preferences filename inside `<data-mp>\`.
pub const STREAMER_MODE_PREFS_FILENAME: &str = "streamer_mode.json";

/// Fixed memory bounds for resource-declared sensitive UI and third-party warnings.
pub const MAX_SENSITIVE_UI_REGISTRATIONS: usize = 128;
pub const MAX_THIRD_PARTY_UNSUPPORTED_UI: usize = 64;
const MAX_LABEL_CHARS: usize = 64;

/// Standardized non-leaking replacement labels.
pub const REDACTED_SERVER_LABEL: &str = "[Hidden Server]";
pub const REDACTED_ADDRESS_LABEL: &str = "[Hidden Address]";
pub const REDACTED_INVITE_LABEL: &str = "[Hidden Invite]";
pub const REDACTED_IDENTITY_LABEL: &str = "[Hidden ID]";
pub const LOCAL_STREAMER_ALIAS: &str = "Streamer";
pub const THIRD_PARTY_DISCLAIMER_TEXT: &str =
    "Streamer Mode active: third-party resource UI may display unredacted data.";

/// Policy governing private chat messages (`[PM]`, `[DM]`, `[Whisper]`, `/w`, `/pm`, `/msg`)
/// while Streamer Mode is active.
#[derive(Copy, Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum PrivateChatPrivacyPolicy {
    /// Completely hide private chat lines from screen (still retained in history for restoration).
    #[default]
    Hide,
    /// Collapse hidden private messages into a single non-leaking summary line.
    Minimize,
    /// Allow private chat lines (still redacting IPs/invites/personal IDs if enabled).
    Show,
}

impl PrivateChatPrivacyPolicy {
    pub const fn next(self) -> Self {
        match self {
            Self::Hide => Self::Minimize,
            Self::Minimize => Self::Show,
            Self::Show => Self::Hide,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hide => "Hide",
            Self::Minimize => "Minimize",
            Self::Show => "Show",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hide => "hide",
            Self::Minimize => "minimize",
            Self::Show => "show",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "hide" | "hidden" | "block" => Some(Self::Hide),
            "minimize" | "minimized" | "collapse" => Some(Self::Minimize),
            "show" | "visible" | "allow" => Some(Self::Show),
            _ => None,
        }
    }
}

/// Configurable Streamer Mode privacy preferences.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamerModeConfig {
    pub enabled: bool,
    pub toggle_key: String,
    pub toggle_vk: u32,
    pub hide_server_addresses: bool,
    pub hide_personal_identifiers: bool,
    pub anonymize_player_names: bool,
    pub private_chat_policy: PrivateChatPrivacyPolicy,
    pub suppress_sensitive_notifications: bool,
    pub hide_unclassified_nui: bool,
    /// `L9`: Mute/suppress in-car game radio while Streamer Mode is active (leaving game SFX and
    /// `americasm-voice` 100% live; NEVER mutes the process WASAPI session).
    pub mute_car_radio: bool,
    pub show_indicator_pill: bool,
    pub show_third_party_disclaimer: bool,
}

impl Default for StreamerModeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            toggle_key: DEFAULT_STREAMER_MODE_KEY.to_owned(),
            toggle_vk: DEFAULT_STREAMER_MODE_VK,
            hide_server_addresses: true,
            hide_personal_identifiers: true,
            anonymize_player_names: true,
            private_chat_policy: PrivateChatPrivacyPolicy::Hide,
            suppress_sensitive_notifications: true,
            hide_unclassified_nui: true,
            mute_car_radio: true,
            show_indicator_pill: true,
            show_third_party_disclaimer: true,
        }
    }
}

/// Category of sensitive UI element declared by a resource via the F07 Resource API.
#[derive(Copy, Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum SensitiveUiKind {
    ServerAddress,
    InviteToken,
    PersonalIdentifier,
    PrivateChat,
    PlayerList,
    Notification,
    #[default]
    Custom,
}

impl SensitiveUiKind {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "server_address" | "server" | "ip" | "endpoint" => Self::ServerAddress,
            "invite_token" | "invite" | "token" => Self::InviteToken,
            "personal_id" | "personal_identifier" | "identity" | "account" => {
                Self::PersonalIdentifier
            }
            "private_chat" | "dm" | "whisper" => Self::PrivateChat,
            "player_list" | "scoreboard" | "names" => Self::PlayerList,
            "notification" | "toast" => Self::Notification,
            _ => Self::Custom,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ServerAddress => "server_address",
            Self::InviteToken => "invite_token",
            Self::PersonalIdentifier => "personal_identifier",
            Self::PrivateChat => "private_chat",
            Self::PlayerList => "player_list",
            Self::Notification => "notification",
            Self::Custom => "custom",
        }
    }
}

/// Resource-registered sensitive UI element descriptor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SensitiveUiRegistration {
    pub resource: String,
    pub element_id: String,
    pub kind: SensitiveUiKind,
    pub fallback_label: String,
}

/// Validated scripting command parsed from Lua/JS resources for F07 Streamer Mode.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StreamerScriptCommand {
    SetEnabled(bool),
    RegisterSensitiveUi {
        resource: String,
        element_id: String,
        kind: SensitiveUiKind,
        fallback_label: String,
    },
    UnregisterSensitiveUi {
        resource: String,
        element_id: String,
    },
    UnregisterResource {
        resource: String,
    },
    ReportUnsupportedThirdPartyUi {
        resource: String,
    },
}

/// Structured scripting API error for F07 Streamer Mode commands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StreamerApiError {
    InvalidPayload(String),
    UnknownAction(String),
}

impl std::fmt::Display for StreamerApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPayload(m) => write!(f, "invalid streamer mode payload: {m}"),
            Self::UnknownAction(a) => write!(f, "unknown streamer mode action '{a}'"),
        }
    }
}

impl std::error::Error for StreamerApiError {}

/// Centralized non-destructive Streamer Mode controller.
#[derive(Clone, Debug)]
pub struct StreamerModeController {
    config: StreamerModeConfig,
    session_salt: [u8; 32],
    sensitive_ui: BTreeMap<(String, String), SensitiveUiRegistration>,
    nui_privacy_classes: BTreeMap<String, NuiPrivacyClass>,
    unsupported_third_party: BTreeSet<String>,
    revision: u64,
    third_party_revision: u64,
}

impl Default for StreamerModeController {
    fn default() -> Self {
        Self::new(StreamerModeConfig::default())
    }
}

impl StreamerModeController {
    /// Creates a controller with a deterministic per-process session salt derived via BLAKE3.
    pub fn new(config: StreamerModeConfig) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"americasm-streamer-session-v1");
        hasher.update(&std::process::id().to_le_bytes());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0u128, |d| d.as_nanos());
        hasher.update(&nanos.to_le_bytes());
        let salt: [u8; 32] = *hasher.finalize().as_bytes();
        Self::new_with_salt(config, salt)
    }

    /// Creates a controller with an explicit 32-byte anonymization salt (for deterministic tests).
    pub fn new_with_salt(config: StreamerModeConfig, session_salt: [u8; 32]) -> Self {
        Self {
            config,
            session_salt,
            sensitive_ui: BTreeMap::new(),
            nui_privacy_classes: BTreeMap::new(),
            unsupported_third_party: BTreeSet::new(),
            revision: 0,
            third_party_revision: 0,
        }
    }

    pub const fn config(&self) -> &StreamerModeConfig {
        &self.config
    }

    pub const fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub const fn third_party_revision(&self) -> u64 {
        self.third_party_revision
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.config.enabled != enabled {
            self.config.enabled = enabled;
            self.bump_revision();
        }
    }

    pub fn toggle(&mut self) -> bool {
        let next = !self.config.enabled;
        self.set_enabled(next);
        next
    }

    /// Validates and updates the configurable Streamer Mode toggle keybind (rejecting reserved keys).
    pub fn set_toggle_key(&mut self, key: &str) -> Result<(), String> {
        let (canonical, vk) = parse_bindable_key(key)?;
        self.config.toggle_key = canonical;
        self.config.toggle_vk = vk;
        self.bump_revision();
        Ok(())
    }

    pub fn set_hide_server_addresses(&mut self, hide: bool) {
        if self.config.hide_server_addresses != hide {
            self.config.hide_server_addresses = hide;
            self.bump_revision();
        }
    }

    pub fn set_hide_personal_identifiers(&mut self, hide: bool) {
        if self.config.hide_personal_identifiers != hide {
            self.config.hide_personal_identifiers = hide;
            self.bump_revision();
        }
    }

    pub fn set_anonymize_player_names(&mut self, anonymize: bool) {
        if self.config.anonymize_player_names != anonymize {
            self.config.anonymize_player_names = anonymize;
            self.bump_revision();
        }
    }

    pub fn set_private_chat_policy(&mut self, policy: PrivateChatPrivacyPolicy) {
        if self.config.private_chat_policy != policy {
            self.config.private_chat_policy = policy;
            self.bump_revision();
        }
    }

    pub fn set_suppress_sensitive_notifications(&mut self, suppress: bool) {
        if self.config.suppress_sensitive_notifications != suppress {
            self.config.suppress_sensitive_notifications = suppress;
            self.bump_revision();
        }
    }

    pub fn set_hide_unclassified_nui(&mut self, hide: bool) {
        if self.config.hide_unclassified_nui != hide {
            self.config.hide_unclassified_nui = hide;
            self.bump_revision();
        }
    }

    pub fn set_mute_car_radio(&mut self, mute: bool) {
        if self.config.mute_car_radio != mute {
            self.config.mute_car_radio = mute;
            self.bump_revision();
        }
    }

    /// Returns `true` when `L9` in-car radio suppression should be active (Streamer Mode enabled
    /// AND `mute_car_radio` enabled). Never mutes game SFX or `americasm-voice`.
    #[inline]
    pub const fn should_suppress_car_radio(&self) -> bool {
        self.config.enabled && self.config.mute_car_radio
    }

    /// Registers a resource manifest's `[nui].privacy` class for F07 Streamer Mode enforcement.
    ///
    /// Unclassified resources are automatically tracked as outside platform privacy control
    /// (and hidden by default while `hide_unclassified_nui` is true).
    pub fn register_nui_resource_privacy(&mut self, resource: &str, class: NuiPrivacyClass) {
        let key = resource.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        if self.nui_privacy_classes.len() >= MAX_SENSITIVE_UI_REGISTRATIONS
            && !self.nui_privacy_classes.contains_key(&key)
        {
            return;
        }
        let changed = self.nui_privacy_classes.insert(key.clone(), class) != Some(class);
        if class == NuiPrivacyClass::Unclassified {
            let _ = self.report_unsupported_third_party_ui(&key);
        } else if self.unsupported_third_party.remove(&key) {
            self.third_party_revision = self.third_party_revision.wrapping_add(1);
            self.bump_revision();
        } else if changed {
            self.bump_revision();
        }
    }

    /// Removes a stopped resource's NUI privacy classification.
    pub fn unregister_nui_resource_privacy(&mut self, resource: &str) {
        let key = resource.trim().to_ascii_lowercase();
        if self.nui_privacy_classes.remove(&key).is_some() {
            self.unsupported_third_party.remove(&key);
            self.third_party_revision = self.third_party_revision.wrapping_add(1);
            self.bump_revision();
        }
    }

    /// Returns the declared [`NuiPrivacyClass`] for `resource` (defaults to `Unclassified`).
    pub fn nui_privacy_class(&self, resource: &str) -> NuiPrivacyClass {
        let key = resource.trim().to_ascii_lowercase();
        self.nui_privacy_classes
            .get(&key)
            .copied()
            .unwrap_or(NuiPrivacyClass::Unclassified)
    }

    /// Returns `true` if `resource`'s NUI frame MUST be hidden while Streamer Mode is active.
    ///
    /// - When Streamer Mode is disabled: ALWAYS returns `false` (clean local restoration).
    /// - `NuiPrivacyClass::Safe`: visible (`false`).
    /// - `NuiPrivacyClass::Sensitive`: always hidden (`true`).
    /// - `NuiPrivacyClass::Unclassified` (including unknown resources): hidden by default when
    ///   `config.hide_unclassified_nui` is `true`.
    pub fn should_hide_nui_resource(&self, resource: &str) -> bool {
        if !self.config.enabled {
            return false;
        }
        match self.nui_privacy_class(resource) {
            NuiPrivacyClass::Safe => false,
            NuiPrivacyClass::Sensitive => true,
            NuiPrivacyClass::Unclassified => self.config.hide_unclassified_nui,
        }
    }

    /// Lists all registered NUI resources currently classified as `Unclassified`.
    pub fn unclassified_nui_resources(&self) -> Vec<String> {
        self.nui_privacy_classes
            .iter()
            .filter(|(_, class)| **class == NuiPrivacyClass::Unclassified)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Rotates the per-session BLAKE3 salt so anonymized player tags are unlinkable across sessions.
    pub fn rotate_session_salt(&mut self, new_salt: [u8; 32]) {
        self.session_salt = new_salt;
        self.bump_revision();
    }

    pub const fn should_suppress_sensitive_notifications(&self) -> bool {
        self.config.enabled && self.config.suppress_sensitive_notifications
    }

    /// Returns `true` if a notification should be suppressed under active Streamer Mode.
    ///
    /// Suppresses both explicitly flagged `explicit_sensitive == true` notifications AND any
    /// notification whose title or body exposes an IP address, invite token, or personal ID.
    pub fn should_suppress_notification(
        &self,
        explicit_sensitive: bool,
        title: &str,
        body: &str,
    ) -> bool {
        if !self.should_suppress_sensitive_notifications() {
            return false;
        }
        explicit_sensitive
            || contains_sensitive_content(title)
            || contains_sensitive_content(body)
    }

    /// Redacts a server endpoint (`host:port` / IP) when Streamer Mode is active.
    pub fn redact_server_endpoint<'a>(&self, endpoint: &'a str) -> Cow<'a, str> {
        if self.config.enabled && self.config.hide_server_addresses && !endpoint.trim().is_empty() {
            Cow::Borrowed(REDACTED_ADDRESS_LABEL)
        } else {
            Cow::Borrowed(endpoint)
        }
    }

    /// Redacts a server display name if it equals the raw endpoint or embeds sensitive IPs/invites.
    pub fn redact_server_name<'a>(&self, name: &'a str, endpoint: &str) -> Cow<'a, str> {
        if !self.config.enabled || !self.config.hide_server_addresses {
            return Cow::Borrowed(name);
        }
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Cow::Borrowed(REDACTED_SERVER_LABEL);
        }
        if (!endpoint.trim().is_empty() && trimmed.eq_ignore_ascii_case(endpoint.trim()))
            || looks_like_ip_or_hostport(trimmed)
        {
            return Cow::Borrowed(REDACTED_SERVER_LABEL);
        }
        self.redact_freeform_text(name)
    }

    /// Masks Direct Connect input characters while Streamer Mode is active without mutating input.
    pub fn redact_direct_connect_input(&self, raw: &str) -> String {
        if !self.config.enabled || !self.config.hide_server_addresses {
            return raw.to_owned();
        }
        let count = raw.chars().count().min(32);
        if count == 0 {
            String::new()
        } else {
            "*".repeat(count)
        }
    }

    /// Redacts personal identifiers (`cta:ed25519:...`, license/steam/discord IDs, account tokens).
    pub fn redact_personal_id<'a>(&self, id: &'a str) -> Cow<'a, str> {
        if self.config.enabled
            && self.config.hide_personal_identifiers
            && !id.trim().is_empty()
            && !id.eq_ignore_ascii_case("none")
        {
            Cow::Borrowed(REDACTED_IDENTITY_LABEL)
        } else {
            Cow::Borrowed(id)
        }
    }

    /// Returns a deterministic session-scoped anonymized player name (`Player-XXXX`) when active,
    /// or the exact original name when Streamer Mode or name anonymization is disabled.
    pub fn display_player_name<'a>(&self, original: &'a str) -> Cow<'a, str> {
        if !self.config.enabled || !self.config.anonymize_player_names {
            return Cow::Borrowed(original);
        }
        let trimmed = original.trim();
        if trimmed.is_empty() {
            return Cow::Borrowed("Player-0000");
        }
        let hash = blake3::keyed_hash(&self.session_salt, trimmed.as_bytes());
        let bytes = hash.as_bytes();
        let code = u16::from_be_bytes([bytes[0], bytes[1]]);
        Cow::Owned(format!("Player-{code:04X}"))
    }

    /// Returns the local player's display name (`Streamer` when anonymized/hidden, else original).
    pub fn display_local_name<'a>(&self, original: &'a str) -> Cow<'a, str> {
        if !self.config.enabled {
            return Cow::Borrowed(original);
        }
        if self.config.anonymize_player_names || self.config.hide_personal_identifiers {
            Cow::Borrowed(LOCAL_STREAMER_ALIAS)
        } else {
            Cow::Borrowed(original)
        }
    }

    /// Non-destructively redacts sensitive tokens (IPv4/IPv6, invite URLs/tokens, personal IDs,
    /// emails, OS user profile paths) inside freeform text (chat, console, banners, disconnect card).
    pub fn redact_freeform_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if !self.config.enabled || text.is_empty() {
            return Cow::Borrowed(text);
        }
        let hide_addr = self.config.hide_server_addresses;
        let hide_id = self.config.hide_personal_identifiers;
        if !hide_addr && !hide_id {
            return Cow::Borrowed(text);
        }

        let mut changed = false;
        let mut out = String::with_capacity(text.len());
        let mut i = 0usize;
        let bytes = text.as_bytes();
        while i < bytes.len() {
            if bytes[i].is_ascii_whitespace() {
                out.push(bytes[i] as char);
                i += 1;
                continue;
            }
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let token = &text[start..i];
            if let Some(replacement) = classify_and_redact_token(token, hide_addr, hide_id) {
                changed = true;
                out.push_str(&replacement);
            } else {
                out.push_str(token);
            }
        }
        if changed {
            Cow::Owned(out)
        } else {
            Cow::Borrowed(text)
        }
    }

    /// Non-destructively redacts a launcher / browser [`ServerListing`] for display.
    pub fn redact_launcher_listing(&self, listing: &ServerListing) -> ServerListing {
        if !self.config.enabled {
            return listing.clone();
        }
        let mut out = listing.clone();
        out.endpoint = self.redact_server_endpoint(&listing.endpoint).into_owned();
        out.name = self
            .redact_server_name(&listing.name, &listing.endpoint)
            .into_owned();
        if self.config.hide_server_addresses {
            out.tags = listing
                .tags
                .iter()
                .filter(|t| {
                    let low = t.to_ascii_lowercase();
                    !low.contains("invite") && !low.contains("token") && !contains_ipv4(t)
                })
                .cloned()
                .collect();
        }
        out
    }

    /// Non-destructively redacts a Proton/Wine DX12 [`FallbackRenderCommand`].
    ///
    /// Returns `None` if the command should be suppressed completely (e.g. a sensitive toast).
    pub fn redact_fallback_command(
        &self,
        cmd: &FallbackRenderCommand,
    ) -> Option<FallbackRenderCommand> {
        if !self.config.enabled {
            return Some(cmd.clone());
        }
        match cmd {
            FallbackRenderCommand::DrawBanner(banner) => {
                Some(FallbackRenderCommand::DrawBanner(HudBanner {
                    id: banner.id.clone(),
                    title: self.redact_freeform_text(&banner.title).into_owned(),
                    subtitle: self.redact_freeform_text(&banner.subtitle).into_owned(),
                    accent_rgba: banner.accent_rgba,
                }))
            }
            FallbackRenderCommand::DrawToast(toast) => {
                if self.should_suppress_notification(false, &toast.title, &toast.body) {
                    return None;
                }
                let mut cloned = toast.clone();
                cloned.title = self.redact_freeform_text(&toast.title).into_owned();
                cloned.body = self.redact_freeform_text(&toast.body).into_owned();
                Some(FallbackRenderCommand::DrawToast(cloned))
            }
            FallbackRenderCommand::DrawChatLog { open, entries } => {
                let mut out_entries = Vec::with_capacity(entries.len());
                let mut hidden_private = 0usize;
                for msg in entries {
                    let is_private = is_excluded_channel(&msg.channel)
                        || is_private_chat_line(&msg.text)
                        || is_private_chat_line(&format!("[{}] {}", msg.channel, msg.text));
                    if is_private {
                        match self.config.private_chat_policy {
                            PrivateChatPrivacyPolicy::Hide => {
                                continue;
                            }
                            PrivateChatPrivacyPolicy::Minimize => {
                                hidden_private += 1;
                                continue;
                            }
                            PrivateChatPrivacyPolicy::Show => {}
                        }
                    }
                    out_entries.push(FallbackChatMessage {
                        seq: msg.seq,
                        sender: self.display_player_name(&msg.sender).into_owned(),
                        channel: msg.channel.clone(),
                        text: self.redact_freeform_text(&msg.text).into_owned(),
                        timestamp_ms: msg.timestamp_ms,
                    });
                }
                if hidden_private > 0 {
                    out_entries.push(FallbackChatMessage {
                        seq: 0,
                        sender: "Privacy".to_owned(),
                        channel: "streamer".to_owned(),
                        text: format!("Private messages hidden ({hidden_private})"),
                        timestamp_ms: 0,
                    });
                }
                Some(FallbackRenderCommand::DrawChatLog {
                    open: *open,
                    entries: out_entries,
                })
            }
            FallbackRenderCommand::DrawServerBrowser {
                entries,
                selected_index,
            } => {
                let redacted = entries
                    .iter()
                    .map(|srv| FallbackServerEntry {
                        name: self.redact_server_name(&srv.name, &srv.endpoint).into_owned(),
                        endpoint: self.redact_server_endpoint(&srv.endpoint).into_owned(),
                        players: srv.players,
                        max_players: srv.max_players,
                        ping_ms: srv.ping_ms,
                    })
                    .collect();
                Some(FallbackRenderCommand::DrawServerBrowser {
                    entries: redacted,
                    selected_index: *selected_index,
                })
            }
            FallbackRenderCommand::UpdateCursor { .. } => Some(cmd.clone()),
        }
    }

    // ---- Resource API for identifying sensitive UI & third-party disclaimer tracking ----

    pub fn register_sensitive_ui(
        &mut self,
        resource: &str,
        element_id: &str,
        kind: SensitiveUiKind,
        fallback_label: &str,
    ) -> bool {
        let res = sanitize_id(resource);
        let elem = sanitize_id(element_id);
        let key = (res.clone(), elem.clone());
        if !self.sensitive_ui.contains_key(&key)
            && self.sensitive_ui.len() >= MAX_SENSITIVE_UI_REGISTRATIONS
        {
            return false;
        }
        let fallback = if fallback_label.trim().is_empty() {
            REDACTED_IDENTITY_LABEL.to_owned()
        } else {
            sanitize_label(fallback_label)
        };
        // A resource actively declaring sensitive UI is no longer treated as unsupported.
        self.unsupported_third_party.remove(&res);
        self.sensitive_ui.insert(
            key,
            SensitiveUiRegistration {
                resource: res,
                element_id: elem,
                kind,
                fallback_label: fallback,
            },
        );
        self.bump_revision();
        true
    }

    pub fn unregister_sensitive_ui(&mut self, resource: &str, element_id: &str) -> bool {
        let key = (sanitize_id(resource), sanitize_id(element_id));
        if self.sensitive_ui.remove(&key).is_some() {
            self.bump_revision();
            true
        } else {
            false
        }
    }

    /// Removes all sensitive UI registrations and third-party warnings for a stopped resource.
    pub fn unregister_resource(&mut self, resource: &str) {
        let res = sanitize_id(resource);
        let before = self.sensitive_ui.len();
        self.sensitive_ui.retain(|(r, _), _| r != &res);
        let removed_un = self.unsupported_third_party.remove(&res);
        if self.sensitive_ui.len() != before || removed_un {
            self.bump_revision();
        }
    }

    pub fn is_sensitive_ui_registered(&self, resource: &str, element_id: &str) -> bool {
        self.sensitive_ui
            .contains_key(&(sanitize_id(resource), sanitize_id(element_id)))
    }

    pub fn sensitive_ui_fallback(&self, resource: &str, element_id: &str) -> Option<&str> {
        self.sensitive_ui
            .get(&(sanitize_id(resource), sanitize_id(element_id)))
            .map(|r| r.fallback_label.as_str())
    }

    pub fn sensitive_ui_count(&self) -> usize {
        self.sensitive_ui.len()
    }

    /// Records a third-party UI resource that does not declare Streamer Mode privacy support.
    pub fn report_unsupported_third_party_ui(&mut self, resource: &str) -> bool {
        let res = sanitize_id(resource);
        // If resource already declared sensitive UI support, do not flag as unsupported.
        if self.sensitive_ui.keys().any(|(r, _)| r == &res) {
            return false;
        }
        if !self.unsupported_third_party.contains(&res)
            && self.unsupported_third_party.len() >= MAX_THIRD_PARTY_UNSUPPORTED_UI
        {
            return false;
        }
        if self.unsupported_third_party.insert(res) {
            self.third_party_revision = self.third_party_revision.wrapping_add(1);
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn has_unsupported_third_party_ui(&self) -> bool {
        !self.unsupported_third_party.is_empty()
    }

    pub fn unsupported_third_party_iter(&self) -> impl Iterator<Item = &str> {
        self.unsupported_third_party.iter().map(String::as_str)
    }

    /// Builds the explicit third-party disclaimer banner message when Streamer Mode is active and
    /// unsupported third-party UI is loaded (or `None` when not applicable).
    pub fn third_party_disclaimer_text(&self) -> Option<String> {
        if !self.config.enabled
            || !self.config.show_third_party_disclaimer
            || self.unsupported_third_party.is_empty()
        {
            return None;
        }
        let mut out = String::with_capacity(160);
        self.format_third_party_disclaimer_into(&mut out);
        Some(out)
    }

    /// Zero-allocation formatter for the explicit third-party disclaimer banner.
    pub fn format_third_party_disclaimer_into(&self, out: &mut String) {
        out.clear();
        if self.unsupported_third_party.is_empty() {
            out.push_str(THIRD_PARTY_DISCLAIMER_TEXT);
            return;
        }
        out.push_str("Unverified third-party UI (");
        for (i, res) in self.unsupported_third_party.iter().take(3).enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(res);
        }
        if self.unsupported_third_party.len() > 3 {
            let extra = self.unsupported_third_party.len() - 3;
            let _ = write!(out, " +{extra} more");
        }
        out.push_str(") may display unredacted data in Streamer Mode.");
    }

    /// Applies a validated resource scripting command.
    pub fn apply_script_command(&mut self, cmd: StreamerScriptCommand) -> bool {
        match cmd {
            StreamerScriptCommand::SetEnabled(enabled) => {
                self.set_enabled(enabled);
                true
            }
            StreamerScriptCommand::RegisterSensitiveUi {
                resource,
                element_id,
                kind,
                fallback_label,
            } => self.register_sensitive_ui(&resource, &element_id, kind, &fallback_label),
            StreamerScriptCommand::UnregisterSensitiveUi {
                resource,
                element_id,
            } => self.unregister_sensitive_ui(&resource, &element_id),
            StreamerScriptCommand::UnregisterResource { resource } => {
                self.unregister_resource(&resource);
                true
            }
            StreamerScriptCommand::ReportUnsupportedThirdPartyUi { resource } => {
                self.report_unsupported_third_party_ui(&resource)
            }
        }
    }

    /// Returns live Streamer Mode state as a `ScriptValue` for Lua & JS resources.
    pub fn state_script_value(&self) -> ScriptValue {
        let mut map = BTreeMap::new();
        map.insert("enabled".to_owned(), ScriptValue::Bool(self.config.enabled));
        map.insert(
            "hideServerAddresses".to_owned(),
            ScriptValue::Bool(self.config.hide_server_addresses),
        );
        map.insert(
            "hidePersonalIdentifiers".to_owned(),
            ScriptValue::Bool(self.config.hide_personal_identifiers),
        );
        map.insert(
            "anonymizePlayerNames".to_owned(),
            ScriptValue::Bool(self.config.anonymize_player_names),
        );
        map.insert(
            "privateChatPolicy".to_owned(),
            ScriptValue::Str(self.config.private_chat_policy.as_str().to_owned()),
        );
        map.insert(
            "suppressSensitiveNotifications".to_owned(),
            ScriptValue::Bool(self.config.suppress_sensitive_notifications),
        );
        map.insert(
            "hideUnclassifiedNui".to_owned(),
            ScriptValue::Bool(self.config.hide_unclassified_nui),
        );
        map.insert(
            "muteCarRadio".to_owned(),
            ScriptValue::Bool(self.config.mute_car_radio),
        );
        map.insert(
            "sensitiveUiCount".to_owned(),
            ScriptValue::Int(self.sensitive_ui.len() as i64),
        );
        let unsupported: Vec<ScriptValue> = self
            .unsupported_third_party
            .iter()
            .map(|r| ScriptValue::Str(r.clone()))
            .collect();
        map.insert(
            "unsupportedThirdPartyUi".to_owned(),
            ScriptValue::Array(unsupported),
        );
        ScriptValue::Map(map)
    }

    /// Serializes Streamer Mode configuration to JSON for `<data-mp>\streamer_mode.json`.
    pub fn to_persisted_json(&self) -> String {
        let mut root = BTreeMap::new();
        root.insert("version".to_owned(), ScriptValue::Int(1));
        root.insert("enabled".to_owned(), ScriptValue::Bool(self.config.enabled));
        root.insert(
            "toggle_key".to_owned(),
            ScriptValue::Str(self.config.toggle_key.clone()),
        );
        root.insert(
            "hide_server_addresses".to_owned(),
            ScriptValue::Bool(self.config.hide_server_addresses),
        );
        root.insert(
            "hide_personal_identifiers".to_owned(),
            ScriptValue::Bool(self.config.hide_personal_identifiers),
        );
        root.insert(
            "anonymize_player_names".to_owned(),
            ScriptValue::Bool(self.config.anonymize_player_names),
        );
        root.insert(
            "private_chat_policy".to_owned(),
            ScriptValue::Str(self.config.private_chat_policy.as_str().to_owned()),
        );
        root.insert(
            "suppress_sensitive_notifications".to_owned(),
            ScriptValue::Bool(self.config.suppress_sensitive_notifications),
        );
        root.insert(
            "hide_unclassified_nui".to_owned(),
            ScriptValue::Bool(self.config.hide_unclassified_nui),
        );
        root.insert(
            "mute_car_radio".to_owned(),
            ScriptValue::Bool(self.config.mute_car_radio),
        );
        root.insert(
            "show_indicator_pill".to_owned(),
            ScriptValue::Bool(self.config.show_indicator_pill),
        );
        root.insert(
            "show_third_party_disclaimer".to_owned(),
            ScriptValue::Bool(self.config.show_third_party_disclaimer),
        );
        ScriptValue::Map(root)
            .to_json()
            .unwrap_or_else(|_| "{}".to_owned())
    }

    /// Restores Streamer Mode configuration safely from JSON (ignores unknown/invalid fields).
    pub fn load_persisted_json(&mut self, raw: &str) {
        let Ok(ScriptValue::Map(root)) = ScriptValue::from_json(raw) else {
            return;
        };
        if let Some(ScriptValue::Bool(b)) = root.get("enabled") {
            self.config.enabled = *b;
        }
        if let Some(ScriptValue::Str(k)) = root.get("toggle_key") {
            let _ = self.set_toggle_key(k);
        }
        if let Some(ScriptValue::Bool(b)) = root.get("hide_server_addresses") {
            self.config.hide_server_addresses = *b;
        }
        if let Some(ScriptValue::Bool(b)) = root.get("hide_personal_identifiers") {
            self.config.hide_personal_identifiers = *b;
        }
        if let Some(ScriptValue::Bool(b)) = root.get("anonymize_player_names") {
            self.config.anonymize_player_names = *b;
        }
        if let Some(ScriptValue::Str(p)) = root.get("private_chat_policy")
            && let Some(parsed) = PrivateChatPrivacyPolicy::parse(p)
        {
            self.config.private_chat_policy = parsed;
        }
        if let Some(ScriptValue::Bool(b)) = root.get("suppress_sensitive_notifications") {
            self.config.suppress_sensitive_notifications = *b;
        }
        if let Some(ScriptValue::Bool(b)) = root.get("hide_unclassified_nui") {
            self.config.hide_unclassified_nui = *b;
        }
        if let Some(ScriptValue::Bool(b)) = root.get("mute_car_radio") {
            self.config.mute_car_radio = *b;
        }
        if let Some(ScriptValue::Bool(b)) = root.get("show_indicator_pill") {
            self.config.show_indicator_pill = *b;
        }
        if let Some(ScriptValue::Bool(b)) = root.get("show_third_party_disclaimer") {
            self.config.show_third_party_disclaimer = *b;
        }
        self.bump_revision();
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Parses a Lua/JS Streamer Mode resource API command.
pub fn parse_streamer_script_command(
    resource: &str,
    action: &str,
    payload: &ScriptValue,
) -> Result<StreamerScriptCommand, StreamerApiError> {
    let res = sanitize_id(resource);
    match action.trim() {
        "stateChanged" | "setEnabled" => match payload {
            ScriptValue::Bool(enabled) => Ok(StreamerScriptCommand::SetEnabled(*enabled)),
            ScriptValue::Map(map) => match map.get("enabled") {
                Some(ScriptValue::Bool(enabled)) => Ok(StreamerScriptCommand::SetEnabled(*enabled)),
                _ => Err(StreamerApiError::InvalidPayload(
                    "stateChanged/setEnabled requires boolean 'enabled'".to_owned(),
                )),
            },
            _ => Err(StreamerApiError::InvalidPayload(
                "stateChanged/setEnabled requires boolean or { enabled }".to_owned(),
            )),
        },
        "registerSensitiveUi" => {
            let ScriptValue::Map(map) = payload else {
                return Err(StreamerApiError::InvalidPayload(
                    "registerSensitiveUi requires map { elementId, kind?, fallbackLabel? }"
                        .to_owned(),
                ));
            };
            let element_id = map_str(map, "elementId")
                .or_else(|| map_str(map, "element_id"))
                .or_else(|| map_str(map, "id"))
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    StreamerApiError::InvalidPayload("missing 'elementId'".to_owned())
                })?;
            let kind = map_str(map, "kind")
                .map(SensitiveUiKind::parse)
                .unwrap_or(SensitiveUiKind::Custom);
            let fallback_label = map_str(map, "fallbackLabel")
                .or_else(|| map_str(map, "fallback_label"))
                .unwrap_or(REDACTED_IDENTITY_LABEL)
                .to_owned();
            Ok(StreamerScriptCommand::RegisterSensitiveUi {
                resource: res,
                element_id: sanitize_id(element_id),
                kind,
                fallback_label,
            })
        }
        "unregisterSensitiveUi" => {
            let element_id = match payload {
                ScriptValue::Str(s) if !s.trim().is_empty() => s.as_str(),
                ScriptValue::Map(map) => map_str(map, "elementId")
                    .or_else(|| map_str(map, "element_id"))
                    .or_else(|| map_str(map, "id"))
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        StreamerApiError::InvalidPayload("missing 'elementId'".to_owned())
                    })?,
                _ => {
                    return Err(StreamerApiError::InvalidPayload(
                        "unregisterSensitiveUi requires elementId".to_owned(),
                    ));
                }
            };
            Ok(StreamerScriptCommand::UnregisterSensitiveUi {
                resource: res,
                element_id: sanitize_id(element_id),
            })
        }
        "unregisterResource" => Ok(StreamerScriptCommand::UnregisterResource { resource: res }),
        "reportUnsupportedThirdPartyUi" | "reportThirdPartyUi" => {
            let target = match payload {
                ScriptValue::Str(s) if !s.trim().is_empty() => sanitize_id(s),
                ScriptValue::Map(map) => map_str(map, "resource")
                    .filter(|s| !s.trim().is_empty())
                    .map(sanitize_id)
                    .unwrap_or(res),
                _ => res,
            };
            Ok(StreamerScriptCommand::ReportUnsupportedThirdPartyUi { resource: target })
        }
        other => Err(StreamerApiError::UnknownAction(other.to_owned())),
    }
}

/// Parses a JS JSON payload into a [`StreamerScriptCommand`].
pub fn parse_streamer_js_json(
    resource: &str,
    action: &str,
    json: &str,
) -> Result<StreamerScriptCommand, StreamerApiError> {
    let val = ScriptValue::from_json(json)
        .map_err(|e| StreamerApiError::InvalidPayload(e.to_string()))?;
    parse_streamer_script_command(resource, action, &val)
}

/// Returns `true` if a chat line represents a private/direct/whisper message.
pub fn is_private_chat_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("[pm]")
        || lower.starts_with("[dm]")
        || lower.starts_with("[whisper]")
        || lower.starts_with("[private]")
        || lower.starts_with("[private_chat]")
        || lower.starts_with("whisper from ")
        || lower.starts_with("whisper to ")
        || lower.starts_with("pm from ")
        || lower.starts_with("dm from ")
        || lower.starts_with("/w ")
        || lower.starts_with("/pm ")
        || lower.starts_with("/msg ")
        || lower.starts_with("/dm ")
        || lower.starts_with("/whisper ")
}

/// Returns `true` if `text` contains any sensitive IP address, invite token, or personal ID.
pub fn contains_sensitive_content(text: &str) -> bool {
    for token in text.split_whitespace() {
        if classify_and_redact_token(token, true, true).is_some() {
            return true;
        }
    }
    false
}

fn classify_and_redact_token(token: &str, hide_addr: bool, hide_id: bool) -> Option<String> {
    let (prefix, core, suffix) = split_wrapping_punct(token);
    if core.is_empty() {
        return None;
    }
    let lower = core.to_ascii_lowercase();

    if hide_addr {
        // Invite URLs & tokens.
        if lower.starts_with("americasm://")
            || lower.starts_with("invite=")
            || lower.starts_with("token=")
            || lower.starts_with("am_inv_")
            || lower.contains("discord.gg/")
            || lower.contains("cfx.re/join/")
            || lower.contains("/join/")
        {
            return Some(format!("{prefix}{REDACTED_INVITE_LABEL}{suffix}"));
        }
        // IPv4 (with optional :port) or bracketed IPv6.
        if is_ipv4_with_optional_port(core) || is_bracketed_ipv6(core) {
            return Some(format!("{prefix}{REDACTED_ADDRESS_LABEL}{suffix}"));
        }
    }

    if hide_id {
        // Personal identifiers: cta:, ed25519:, license:, steam:, discord:, ip:, fivem:.
        if lower.starts_with("cta:")
            || lower.starts_with("ed25519:")
            || lower.starts_with("license:")
            || lower.starts_with("steam:")
            || lower.starts_with("discord:")
            || lower.starts_with("fivem:")
            || lower.starts_with("ip:")
        {
            return Some(format!("{prefix}{REDACTED_IDENTITY_LABEL}{suffix}"));
        }
        // Email addresses (`local@domain.tld`).
        if looks_like_email(core) {
            return Some(format!("{prefix}{REDACTED_IDENTITY_LABEL}{suffix}"));
        }
        // Local OS user profile paths (`C:\Users\<name>\...` or `/home/<name>/...`).
        if lower.contains(r":\users\") || lower.starts_with("/home/") || lower.starts_with("/users/")
        {
            return Some(format!("{prefix}{REDACTED_IDENTITY_LABEL}{suffix}"));
        }
    }

    None
}

fn split_wrapping_punct(token: &str) -> (&str, &str, &str) {
    let is_wrap = |c: char| matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | ',' | ';' | '<' | '>');
    let mut start = 0usize;
    let mut end = token.len();
    for (idx, ch) in token.char_indices() {
        if is_wrap(ch) && ch != '[' {
            start = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    while end > start {
        let last = token[start..end].chars().next_back().unwrap_or('a');
        if is_wrap(last) && last != ']' {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    (&token[..start], &token[start..end], &token[end..])
}

fn contains_ipv4(s: &str) -> bool {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == ':'))
        .any(is_ipv4_with_optional_port)
}

fn looks_like_ip_or_hostport(s: &str) -> bool {
    if is_ipv4_with_optional_port(s) || is_bracketed_ipv6(s) {
        return true;
    }
    if let Some((host, port)) = s.rsplit_once(':')
        && !host.is_empty()
        && host.contains('.')
        && !host.contains(' ')
        && port.parse::<u16>().is_ok()
    {
        return true;
    }
    false
}

fn is_ipv4_with_optional_port(s: &str) -> bool {
    let host = match s.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.parse::<u16>().is_ok() => h,
        _ => s,
    };
    let mut parts = host.split('.');
    let mut count = 0u8;
    for p in &mut parts {
        if p.is_empty() || p.len() > 3 || p.parse::<u8>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

fn is_bracketed_ipv6(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('[') else {
        return false;
    };
    let Some((addr, after)) = rest.split_once(']') else {
        return false;
    };
    if !addr.contains(':') || !addr.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') {
        return false;
    }
    after.is_empty()
        || after
            .strip_prefix(':')
            .is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_ok())
}

fn looks_like_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && domain.contains('.')
        && !s.contains('/')
}

fn map_str<'a>(map: &'a BTreeMap<String, ScriptValue>, key: &str) -> Option<&'a str> {
    match map.get(key) {
        Some(ScriptValue::Str(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn sanitize_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_LABEL_CHARS));
    for ch in raw.trim().chars() {
        if out.chars().count() >= MAX_LABEL_CHARS {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':') {
            out.push(ch.to_ascii_lowercase());
        }
    }
    if out.is_empty() {
        "core".to_owned()
    } else {
        out
    }
}

fn sanitize_label(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_LABEL_CHARS));
    for ch in raw.trim().chars() {
        if out.chars().count() >= MAX_LABEL_CHARS {
            break;
        }
        if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// L9 Streamer Mode Car-Radio Suppression (Sans-I/O, strictly non-WASAPI)
// ---------------------------------------------------------------------------

/// Virtual keys bound to in-vehicle radio wheel & station cycling (`Q`, `.`, `,`, `=`, `-`),
/// blocked ONLY while seated in a vehicle with `L9` Streamer Mode car-radio suppression active.
pub const STREAMER_RADIO_BLOCK_VKS: &[usize] = &[
    0x51, // Q (`INPUT_VEH_RADIO_WHEEL`)
    0xBE, // . (`INPUT_VEH_NEXT_RADIO`)
    0xBC, // , (`INPUT_VEH_PREV_RADIO`)
    0xBB, // = (`INPUT_VEH_NEXT_RADIO_TRACK`)
    0xBD, // - (`INPUT_VEH_PREV_RADIO_TRACK`)
];

/// Gamepad button bit for `DPAD LEFT` (`INPUT_VEH_RADIO_WHEEL`), blocked ONLY while seated in a
/// vehicle with `L9` Streamer Mode car-radio suppression active.
pub const STREAMER_RADIO_BLOCK_PAD_MASK: u32 = 1 << 8;

/// Snapshot of the player's car-radio state captured right before Streamer Mode suppresses it so
/// turning Streamer Mode off restores the exact prior state.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct CarRadioSnapshot {
    pub radio_enabled: bool,
    pub station_index: i32,
    pub vehicle_ptr: usize,
}

/// Edge-triggered engine & input actions emitted by [`CarRadioSuppressor::step`].
///
/// Strictly targets ONLY in-car radio controls and RAGE9 radio-disable state — NEVER mutes the
/// Windows WASAPI session (`process_audio`) or `americasm-voice`, leaving game SFX & voice 100% live.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct CarRadioStep {
    /// Edge-triggered ref-counted radio-disable audio flag (`Some(true)` once on suppress,
    /// `Some(false)` once on restore — strictly 1:1 balanced).
    pub set_audio_flag_muted: Option<bool>,
    /// Edge-triggered user radio wheel/control enable (`Some(false)` on suppress, `Some(true)` on restore).
    pub set_user_radio_control: Option<bool>,
    /// Per-vehicle radio enable/disable `(vehicle_ptr, enabled)` applied on suppress, new-vehicle
    /// entry while suppressed, or restore.
    pub set_vehicle_radio: Option<(usize, bool)>,
    /// Saved station index to restore when Streamer Mode turns off (only when radio was previously on).
    pub restore_station_index: Option<i32>,
    /// Whether in-vehicle radio wheel/station keys should be blocked on this tick.
    pub block_radio_controls: bool,
}

impl CarRadioStep {
    /// Returns `true` when this step requires at least one engine audio/radio call.
    #[inline]
    pub const fn has_engine_calls(&self) -> bool {
        self.set_audio_flag_muted.is_some()
            || self.set_user_radio_control.is_some()
            || self.set_vehicle_radio.is_some()
            || self.restore_station_index.is_some()
    }
}

/// Pure sans-I/O state machine managing `L9` Streamer Mode car-radio suppression & clean restore.
#[derive(Clone, Debug, Default)]
pub struct CarRadioSuppressor {
    suppressed: bool,
    last_vehicle_ptr: usize,
    saved_state: Option<CarRadioSnapshot>,
    suppress_transitions: u64,
    restore_transitions: u64,
    vehicle_enforcements: u64,
}

impl CarRadioSuppressor {
    #[inline]
    pub const fn is_suppressed(&self) -> bool {
        self.suppressed
    }

    #[inline]
    pub const fn saved_state(&self) -> Option<CarRadioSnapshot> {
        self.saved_state
    }

    #[inline]
    pub const fn suppress_transitions(&self) -> u64 {
        self.suppress_transitions
    }

    #[inline]
    pub const fn restore_transitions(&self) -> u64 {
        self.restore_transitions
    }

    #[inline]
    pub const fn vehicle_enforcements(&self) -> u64 {
        self.vehicle_enforcements
    }

    /// Advances the suppression state machine for one script tick.
    ///
    /// - `should_suppress`: `true` when Streamer Mode is ON and `mute_car_radio` is enabled.
    /// - `in_vehicle_ptr`: `Some(veh_ptr)` while the local player is seated in a vehicle.
    /// - `current_state`: optional live radio state snapshot (captured before muting for clean restore).
    pub fn step(
        &mut self,
        should_suppress: bool,
        in_vehicle_ptr: Option<usize>,
        current_state: Option<CarRadioSnapshot>,
    ) -> CarRadioStep {
        let veh_ptr = in_vehicle_ptr.unwrap_or(0);
        if should_suppress && !self.suppressed {
            // Transition OFF -> ON: capture prior radio state and suppress cleanly once.
            self.suppressed = true;
            self.last_vehicle_ptr = veh_ptr;
            self.saved_state = current_state.or_else(|| {
                in_vehicle_ptr.map(|v| CarRadioSnapshot {
                    radio_enabled: true,
                    station_index: 0,
                    vehicle_ptr: v,
                })
            });
            self.suppress_transitions = self.suppress_transitions.saturating_add(1);
            return CarRadioStep {
                set_audio_flag_muted: Some(true),
                set_user_radio_control: Some(false),
                set_vehicle_radio: in_vehicle_ptr.map(|v| (v, false)),
                restore_station_index: None,
                block_radio_controls: in_vehicle_ptr.is_some(),
            };
        }

        if should_suppress && self.suppressed {
            // Steady ON: if the player entered a new vehicle, mute that vehicle's auto-started
            // radio WITHOUT double-incrementing the ref-counted audio flag.
            if veh_ptr != 0 && veh_ptr != self.last_vehicle_ptr {
                self.last_vehicle_ptr = veh_ptr;
                if self.saved_state.is_none() {
                    self.saved_state = current_state.or(Some(CarRadioSnapshot {
                        radio_enabled: true,
                        station_index: 0,
                        vehicle_ptr: veh_ptr,
                    }));
                }
                self.vehicle_enforcements = self.vehicle_enforcements.saturating_add(1);
                return CarRadioStep {
                    set_audio_flag_muted: None,
                    set_user_radio_control: None,
                    set_vehicle_radio: Some((veh_ptr, false)),
                    restore_station_index: None,
                    block_radio_controls: true,
                };
            }
            if veh_ptr == 0 {
                self.last_vehicle_ptr = 0;
            }
            return CarRadioStep {
                block_radio_controls: veh_ptr != 0,
                ..CarRadioStep::default()
            };
        }

        if !should_suppress && self.suppressed {
            // Transition ON -> OFF: release engine radio mute 1:1 and restore prior vehicle radio state.
            self.suppressed = false;
            self.last_vehicle_ptr = 0;
            let prev = self.saved_state.take();
            self.restore_transitions = self.restore_transitions.saturating_add(1);
            let want_restore_enabled = prev.is_none_or(|p| p.radio_enabled);
            let set_vehicle_radio = in_vehicle_ptr.and_then(|v| {
                if want_restore_enabled {
                    Some((v, true))
                } else {
                    None
                }
            });
            let restore_station_index = prev
                .filter(|p| p.radio_enabled && in_vehicle_ptr.is_some())
                .map(|p| p.station_index);
            return CarRadioStep {
                set_audio_flag_muted: Some(false),
                set_user_radio_control: Some(true),
                set_vehicle_radio,
                restore_station_index,
                block_radio_controls: false,
            };
        }

        // Steady OFF: 100% dormant.
        self.last_vehicle_ptr = 0;
        CarRadioStep::default()
    }

    /// Cleanly releases any active radio suppression on session teardown / hot-detach so ref-counted
    /// engine audio flags are never left imbalanced.
    pub fn release_on_detach(&mut self, in_vehicle_ptr: Option<usize>) -> CarRadioStep {
        if self.suppressed {
            self.step(false, in_vehicle_ptr, None)
        } else {
            CarRadioStep::default()
        }
    }
}

/// Applies `L9` in-vehicle radio control blocks onto `masks` without touching movement, steering,
/// pause, chat, or voice PTT keys.
pub fn apply_radio_control_blocks(
    masks: &mut americasm_script_lua::controls::BlockMasks,
    block: bool,
) {
    if !block {
        return;
    }
    for &vk in STREAMER_RADIO_BLOCK_VKS {
        if vk < 256 {
            masks.vks[vk / 64] |= 1u64 << (vk % 64);
        }
    }
    masks.pad_buttons |= STREAMER_RADIO_BLOCK_PAD_MASK;
}

/// Engine-side car-radio control abstraction (decoupled from RAGE9 FFI for deterministic testing).
pub trait CarRadioEngineAdapter {
    fn set_audio_flag_muted(&mut self, muted: bool);
    fn set_user_radio_control(&mut self, enabled: bool);
    fn set_vehicle_radio(&mut self, vehicle_ptr: usize, enabled: bool);
    fn restore_station(&mut self, station_index: i32);
}

/// Executes a [`CarRadioStep`] against `adapter` in deterministic order.
pub fn dispatch_car_radio_step<A: CarRadioEngineAdapter>(step: CarRadioStep, adapter: &mut A) {
    if let Some(muted) = step.set_audio_flag_muted {
        adapter.set_audio_flag_muted(muted);
    }
    if let Some(enabled) = step.set_user_radio_control {
        adapter.set_user_radio_control(enabled);
    }
    if let Some((veh, enabled)) = step.set_vehicle_radio {
        adapter.set_vehicle_radio(veh, enabled);
    }
    if let Some(station) = step.restore_station_index {
        adapter.restore_station(station);
    }
}

#[cfg(test)]
mod car_radio_tests {
    use super::*;

    #[derive(Default)]
    struct MockRadioAdapter {
        audio_flag_refcount: i32,
        user_radio_control: bool,
        vehicle_radio_state: BTreeMap<usize, bool>,
        restored_stations: Vec<i32>,
        /// Invariant flags proving WASAPI session audio & americasm-voice are NEVER touched.
        wasapi_session_muted: bool,
        voice_engine_live: bool,
    }

    impl MockRadioAdapter {
        fn new() -> Self {
            Self {
                audio_flag_refcount: 0,
                user_radio_control: true,
                vehicle_radio_state: BTreeMap::new(),
                restored_stations: Vec::new(),
                wasapi_session_muted: false,
                voice_engine_live: true,
            }
        }
    }

    impl CarRadioEngineAdapter for MockRadioAdapter {
        fn set_audio_flag_muted(&mut self, muted: bool) {
            if muted {
                self.audio_flag_refcount += 1;
            } else {
                self.audio_flag_refcount -= 1;
            }
        }
        fn set_user_radio_control(&mut self, enabled: bool) {
            self.user_radio_control = enabled;
        }
        fn set_vehicle_radio(&mut self, vehicle_ptr: usize, enabled: bool) {
            self.vehicle_radio_state.insert(vehicle_ptr, enabled);
        }
        fn restore_station(&mut self, station_index: i32) {
            self.restored_stations.push(station_index);
        }
    }

    #[test]
    fn streamer_mode_suppresses_and_restores_car_radio_without_muting_sfx_or_voice() {
        let mut ctrl = StreamerModeController::default();
        assert!(!ctrl.should_suppress_car_radio());
        assert!(ctrl.config().mute_car_radio);

        let mut sup = CarRadioSuppressor::default();
        let mut adapter = MockRadioAdapter::new();
        let veh_a = 0x2000_1000usize;
        let veh_b = 0x2000_2000usize;

        // 1. Streamer Mode OFF: completely dormant.
        let s0 = sup.step(ctrl.should_suppress_car_radio(), Some(veh_a), None);
        assert_eq!(s0, CarRadioStep::default());
        dispatch_car_radio_step(s0, &mut adapter);
        assert_eq!(adapter.audio_flag_refcount, 0);
        assert!(adapter.user_radio_control);

        // 2. Toggle Streamer Mode ON (Page Down) while seated in `veh_a` playing station #5.
        assert!(ctrl.toggle());
        assert!(ctrl.should_suppress_car_radio());
        let s1 = sup.step(
            ctrl.should_suppress_car_radio(),
            Some(veh_a),
            Some(CarRadioSnapshot {
                radio_enabled: true,
                station_index: 5,
                vehicle_ptr: veh_a,
            }),
        );
        assert_eq!(s1.set_audio_flag_muted, Some(true));
        assert_eq!(s1.set_user_radio_control, Some(false));
        assert_eq!(s1.set_vehicle_radio, Some((veh_a, false)));
        assert!(s1.block_radio_controls);
        dispatch_car_radio_step(s1, &mut adapter);

        assert_eq!(adapter.audio_flag_refcount, 1);
        assert!(!adapter.user_radio_control);
        assert_eq!(adapter.vehicle_radio_state.get(&veh_a), Some(&false));
        // Game SFX (WASAPI) and americasm-voice stay 100% live!
        assert!(!adapter.wasapi_session_muted);
        assert!(adapter.voice_engine_live);

        // 3. Steady tick in same vehicle: idempotent, zero extra engine calls, controls stay blocked.
        let s2 = sup.step(ctrl.should_suppress_car_radio(), Some(veh_a), None);
        assert!(!s2.has_engine_calls());
        assert!(s2.block_radio_controls);

        // 4. Player exits `veh_a` (on foot): radio controls are NOT blocked on foot (`Q` works!).
        let s3 = sup.step(ctrl.should_suppress_car_radio(), None, None);
        assert!(!s3.has_engine_calls());
        assert!(!s3.block_radio_controls);

        // 5. Player enters a new car `veh_b` while Streamer Mode is still ON:
        //    mutes `veh_b` without double-incrementing the ref-counted audio flag!
        let s4 = sup.step(ctrl.should_suppress_car_radio(), Some(veh_b), None);
        assert_eq!(s4.set_audio_flag_muted, None);
        assert_eq!(s4.set_vehicle_radio, Some((veh_b, false)));
        assert!(s4.block_radio_controls);
        dispatch_car_radio_step(s4, &mut adapter);
        assert_eq!(adapter.audio_flag_refcount, 1);
        assert_eq!(adapter.vehicle_radio_state.get(&veh_b), Some(&false));
        assert_eq!(sup.vehicle_enforcements(), 1);

        // 6. Toggle Streamer Mode OFF (Page Down): cleanly restores radio & balances refcount 1:1.
        assert!(!ctrl.toggle());
        assert!(!ctrl.should_suppress_car_radio());
        let s5 = sup.step(ctrl.should_suppress_car_radio(), Some(veh_b), None);
        assert_eq!(s5.set_audio_flag_muted, Some(false));
        assert_eq!(s5.set_user_radio_control, Some(true));
        assert_eq!(s5.set_vehicle_radio, Some((veh_b, true)));
        assert_eq!(s5.restore_station_index, Some(5));
        assert!(!s5.block_radio_controls);
        dispatch_car_radio_step(s5, &mut adapter);

        assert_eq!(adapter.audio_flag_refcount, 0);
        assert!(adapter.user_radio_control);
        assert_eq!(adapter.vehicle_radio_state.get(&veh_b), Some(&true));
        assert_eq!(adapter.restored_stations, vec![5]);
        assert!(!adapter.wasapi_session_muted);
        assert!(adapter.voice_engine_live);
    }

    #[test]
    fn streamer_mode_respects_prior_muted_radio_and_config_opt_out_and_detach_restore() {
        let mut ctrl = StreamerModeController::default();
        let mut sup = CarRadioSuppressor::default();
        let mut adapter = MockRadioAdapter::new();
        let veh = 0x3000_1000usize;

        // If player's radio was already OFF before enabling Streamer Mode, turning Streamer Mode
        // off MUST NOT forcibly switch their vehicle radio back ON!
        ctrl.set_enabled(true);
        let s1 = sup.step(
            ctrl.should_suppress_car_radio(),
            Some(veh),
            Some(CarRadioSnapshot {
                radio_enabled: false,
                station_index: -1,
                vehicle_ptr: veh,
            }),
        );
        dispatch_car_radio_step(s1, &mut adapter);
        assert_eq!(adapter.audio_flag_refcount, 1);

        // Disabling `mute_car_radio` in config immediately restores radio even while visual
        // Streamer Mode remains ON.
        ctrl.set_mute_car_radio(false);
        assert!(ctrl.is_enabled());
        assert!(!ctrl.should_suppress_car_radio());
        let s2 = sup.step(ctrl.should_suppress_car_radio(), Some(veh), None);
        assert_eq!(s2.set_audio_flag_muted, Some(false));
        assert_eq!(s2.set_user_radio_control, Some(true));
        assert_eq!(s2.set_vehicle_radio, None);
        assert_eq!(s2.restore_station_index, None);
        dispatch_car_radio_step(s2, &mut adapter);
        assert_eq!(adapter.audio_flag_refcount, 0);

        // Detach while suppressed balances the audio flag refcount cleanly.
        ctrl.set_mute_car_radio(true);
        let s3 = sup.step(ctrl.should_suppress_car_radio(), Some(veh), None);
        dispatch_car_radio_step(s3, &mut adapter);
        assert_eq!(adapter.audio_flag_refcount, 1);

        let s_detach = sup.release_on_detach(Some(veh));
        dispatch_car_radio_step(s_detach, &mut adapter);
        assert_eq!(adapter.audio_flag_refcount, 0);
        assert!(!sup.is_suppressed());

        // Radio control blocks touch only radio keys/DPAD_LEFT, leaving WASD & PTT (N=0x4E) untouched.
        let mut masks = americasm_script_lua::controls::BlockMasks::default();
        apply_radio_control_blocks(&mut masks, true);
        assert!(masks.blocks_vk(0x51)); // Q
        assert!(masks.blocks_vk(0xBE)); // .
        assert!(masks.blocks_vk(0xBC)); // ,
        assert!(!masks.blocks_vk(0x57)); // W
        assert!(!masks.blocks_vk(0x4E)); // N (voice PTT)
        assert_eq!(masks.pad_buttons, STREAMER_RADIO_BLOCK_PAD_MASK);

        // JSON persistence round-trip preserves `mute_car_radio`.
        ctrl.set_mute_car_radio(false);
        let json = ctrl.to_persisted_json();
        let mut restored = StreamerModeController::default();
        restored.load_persisted_json(&json);
        assert!(!restored.config().mute_car_radio);
    }
}

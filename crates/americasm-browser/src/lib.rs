//! Server Browser client (`#![deny(unsafe_code)]`; WinHTTP TLS FFI isolated to `masterlist`):
//! - Masterlist HTTPS (WinHTTP TLS on Windows) & HTTP/1.1 JSON (`GET /v1/servers`)
//! - Non-blocking LAN UDP broadcast discovery (`CTA_LAN_PING` / LMP2 Discover)
//! - Direct Connect `ip:port` validation & live UDP RTT ping
//! - Persistent favorites & connection history (`data-mp\servers.toml`)

#![deny(unsafe_code)]

pub mod direct;
pub mod join_check;
pub mod lan;
pub mod masterlist;
pub mod masterlist_v2;
pub mod store;
pub mod whitelist_client;

use std::collections::HashSet;

use americasm_proto::{ServerListing, ServerProfile};
use thiserror::Error;

pub use direct::{DirectConnectTarget, ServerPingResult, ping_server_udp, validate_direct_connect};
pub use join_check::{
    ProblemText, SERVER_ANSWER_TIMEOUT, ServerAnswer, ServerProblem, check_server, full_text,
};
pub use lan::{CTA_LAN_PING_PORT, LanDiscoveryEntry, LanScanner, MAX_LAN_SERVERS};
pub use masterlist::{
    MAX_MASTERLIST_RESPONSE_BYTES, MasterlistEndpoint, MasterlistResult, fetch_masterlist_servers,
    fetch_masterlist_servers_cached,
    format_winhttp_error, parse_masterlist_base_url,
};
pub use masterlist_v2::{
    DEFAULT_MAX_PLAYER_SPIKE_DELTA, FederatedIdentity, HEARTBEAT_REPLAY_WINDOW_SECS,
    HEARTBEAT_SIGNING_DOMAIN, HeartbeatAntiSpoofGuard, MAX_ENDPOINT_LEN, MAX_FEDERATED_ID_LEN,
    MAX_HEARTBEAT_PLAYERS, MAX_HEARTBEAT_TAG_LEN, MAX_HEARTBEAT_TAGS, MAX_REGION_LANG_LEN,
    MAX_SERVER_NAME_LEN, MAX_SSO_PROVIDER_LEN, MAX_SSO_SUBJECT_LEN, MasterlistV2Error,
    ServerHeartbeatPayload, ServerHeartbeatState, SignedServerHeartbeat, sanitize_tag,
    sanitize_tags,
};
pub use store::{SavedServer, ServerBrowserStore};
pub use whitelist_client::{
    APP_SIGNATURE_MAX_SKEW_SECS, ApplicantStatusResponse, ApplicationAnswer, ApplicationFormField,
    ApplicationFormSpec, ApplicationStatus, BrowserApplicationRecord, BrowserDecisionNotification,
    FormFieldType, MAX_ANSWER_LEN, MAX_DECISION_NOTE_LEN, MAX_DISPLAY_NAME_LEN, MAX_FIELD_HELP_LEN,
    MAX_FIELD_ID_LEN, MAX_FIELD_LABEL_LEN, MAX_FORM_FIELDS, MAX_INTRO_TEXT_LEN, MAX_JSON_DEPTH,
    MAX_OPTION_LEN, MAX_SELECT_OPTIONS, MAX_SERVER_ID_LEN, MAX_WHITELIST_RESPONSE_BYTES,
    NONCE_BYTES, SignedApplicationStatusQuery, SignedApplicationSubmit, SignedApplicationWithdraw,
    SignedNotificationAck, WHITELIST_APP_SIGNING_DOMAIN, WhitelistBrowserClient,
    server_advertises_applications, server_advertises_whitelist,
};

/// Errors produced by Server Browser operations.
#[derive(Debug, Error)]
pub enum BrowserError {
    #[error("invalid server endpoint '{0}'")]
    InvalidEndpoint(String),
    #[error("invalid masterlist URL '{0}'")]
    InvalidMasterlistUrl(String),
    #[error("HTTP {status} from masterlist")]
    HttpStatus { status: u16 },
    #[error("masterlist response exceeded {max} bytes")]
    ResponseTooLarge { max: usize },
    #[error("malformed response: {0}")]
    MalformedResponse(String),
    #[error("server ping timed out")]
    Timeout,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Filter & search criteria applied in the in-game Server Browser.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ServerFilter {
    pub query: String,
    pub profile: Option<ServerProfile>,
    pub favorites_only: bool,
    pub hide_full: bool,
    pub hide_empty: bool,
}

/// Filters and sorts server listings by favorite status, player count descending, and name.
pub fn filter_listings(
    listings: &[ServerListing],
    filter: &ServerFilter,
    favorite_endpoints: &HashSet<String>,
) -> Vec<ServerListing> {
    let q = filter.query.trim().to_ascii_lowercase();
    let mut out: Vec<ServerListing> = listings
        .iter()
        .filter(|s| {
            if let Some(p) = filter.profile
                && s.profile != p
            {
                return false;
            }
            if filter.favorites_only
                && !favorite_endpoints.contains(&s.endpoint.to_ascii_lowercase())
            {
                return false;
            }
            if filter.hide_full && s.players >= s.max_players {
                return false;
            }
            if filter.hide_empty && s.players == 0 {
                return false;
            }
            if !q.is_empty() {
                let in_name = s.name.to_ascii_lowercase().contains(&q);
                let in_endpoint = s.endpoint.to_ascii_lowercase().contains(&q);
                let in_tags = s.tags.iter().any(|t| t.to_ascii_lowercase().contains(&q));
                let in_desc = s
                    .description
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains(&q));
                if !in_name && !in_endpoint && !in_tags && !in_desc {
                    return false;
                }
            }
            true
        })
        .cloned()
        .collect();

    out.sort_by(|a, b| {
        let a_fav = favorite_endpoints.contains(&a.endpoint.to_ascii_lowercase());
        let b_fav = favorite_endpoints.contains(&b.endpoint.to_ascii_lowercase());
        b_fav
            .cmp(&a_fav)
            .then_with(|| b.players.cmp(&a.players))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

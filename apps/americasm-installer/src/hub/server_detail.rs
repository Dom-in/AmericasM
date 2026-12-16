//! One server's public detail from the masterlist (`GET <masterlist>/v1/servers/<server_id>`):
//! the same data the website's server page shows (connected players, resources, 24h peak).
//!
//! The masterlist decides what is public: it hides player names for servers that ask, and only
//! lists players from a fresh sync of an online server.

use std::collections::BTreeMap;
use std::time::Duration;

use super::alerts::{JsonValue, parse_json_value};

/// Largest detail body accepted (a full server with every resource is far below this).
const MAX_DETAIL_BYTES: usize = 1024 * 1024;

/// Whether the masterlist has a usable player list for this server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerListStatus {
    /// A fresh list from an online server (may be empty).
    Synced,
    /// The server is offline.
    Offline,
    /// The last list is too old to show.
    Stale,
    /// The server never sent a list.
    Unavailable,
}

/// Whether the masterlist has a resource list for this server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceListStatus {
    Synced,
    Stale,
    Unavailable,
}

/// One resource the server runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerResource {
    pub name: String,
    pub started: bool,
}

/// Public detail for one listed server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerDetail {
    pub online: bool,
    pub last_seen_unix: u64,
    pub peak_24h: Option<u32>,
    pub profile: Option<String>,
    /// `true` when the server hides player names (the list then holds placeholders).
    pub player_privacy: bool,
    pub player_status: PlayerListStatus,
    pub players: Vec<String>,
    pub resource_status: ResourceListStatus,
    /// Sorted by name, case-insensitive.
    pub resources: Vec<ServerResource>,
    pub synced_unix: Option<u64>,
}

impl ServerDetail {
    pub fn started_resources(&self) -> usize {
        self.resources.iter().filter(|r| r.started).count()
    }
}

/// Builds `<base>/v1/servers/<id>` with the id percent-encoded like `encodeURIComponent`.
pub fn server_detail_url(base_url: &str, server_id: &str) -> Option<String> {
    let id = server_id.trim();
    if id.is_empty() {
        return None;
    }
    let mut enc = String::with_capacity(id.len());
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            enc.push(b as char);
        } else {
            enc.push_str(&format!("%{b:02X}"));
        }
    }
    Some(format!(
        "{}/v1/servers/{enc}",
        base_url.trim().trim_end_matches('/')
    ))
}

/// Parses a `/v1/servers/<id>` body. Unknown fields are ignored; missing ones fall back to
/// "not shared" so a bare 2.0 directory never shows invented data.
pub fn parse_server_detail_json(body: &str) -> Result<ServerDetail, String> {
    let JsonValue::Object(root) = parse_json_value(body)? else {
        return Err("server detail must be a JSON object".to_owned());
    };
    let str_of = |m: &BTreeMap<String, JsonValue>, k: &str| {
        m.get(k).and_then(JsonValue::as_str).map(str::to_owned)
    };
    let online = root
        .get("online")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true);
    let player_status = match str_of(&root, "player_list_status").as_deref() {
        Some("synced") => PlayerListStatus::Synced,
        Some("offline") => PlayerListStatus::Offline,
        Some("stale") => PlayerListStatus::Stale,
        _ => PlayerListStatus::Unavailable,
    };
    let players = match (&player_status, root.get("player_list")) {
        (PlayerListStatus::Synced, Some(JsonValue::Array(items))) => items
            .iter()
            .filter_map(|p| match p {
                JsonValue::Object(o) => str_of(o, "name"),
                _ => None,
            })
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    let resource_status = match str_of(&root, "resources_status").as_deref() {
        Some("synced") => ResourceListStatus::Synced,
        Some("stale") => ResourceListStatus::Stale,
        _ => ResourceListStatus::Unavailable,
    };
    let mut resources: Vec<ServerResource> = match (&resource_status, root.get("resources")) {
        (ResourceListStatus::Unavailable, _) => Vec::new(),
        (_, Some(JsonValue::Array(items))) => items
            .iter()
            .filter_map(|r| match r {
                JsonValue::Object(o) => {
                    let name = str_of(o, "name")?.trim().to_owned();
                    let started = str_of(o, "state").as_deref() != Some("stopped");
                    (!name.is_empty()).then_some(ServerResource { name, started })
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    resources.sort_by_key(|r| r.name.to_lowercase());
    Ok(ServerDetail {
        online,
        last_seen_unix: root
            .get("last_seen_unix")
            .and_then(JsonValue::as_u64)
            .unwrap_or(0),
        peak_24h: root
            .get("peak_24h")
            .and_then(JsonValue::as_u64)
            .map(|v| v.min(u64::from(u32::MAX)) as u32),
        profile: str_of(&root, "profile").filter(|p| !p.trim().is_empty()),
        player_privacy: root
            .get("player_privacy")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false),
        player_status,
        players,
        resource_status,
        resources,
        synced_unix: root.get("synced_unix").and_then(JsonValue::as_u64),
    })
}

/// Fetches one server's public detail from an HTTPS masterlist. `None` when the masterlist is
/// not HTTPS, unreachable, or answers with something that is not a server detail.
pub fn fetch_server_detail(
    base_url: &str,
    server_id: &str,
    timeout: Duration,
) -> Option<ServerDetail> {
    let url = server_detail_url(base_url, server_id)?;
    let host = url
        .strip_prefix("https://")?
        .split('/')
        .next()?
        .split(':')
        .next()?
        .to_owned();
    if host.is_empty() {
        return None;
    }
    let bytes = crate::winhttp::https_get_bytes(
        &url,
        &[host.as_str()],
        "application/json",
        MAX_DETAIL_BYTES,
        timeout,
    )
    .ok()?;
    parse_server_detail_json(std::str::from_utf8(&bytes).ok()?).ok()
}

/// Short "how long ago" text for a unix time, like the website ("just now", "5 min ago").
pub fn ago_text(now_unix: u64, then_unix: u64) -> String {
    if then_unix == 0 {
        return "never".to_owned();
    }
    let s = now_unix.saturating_sub(then_unix);
    match s {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNCED: &str = r#"{"server_id":"harbor-1","name":"Harbor","online":true,"last_seen_unix":1000,
        "endpoint":"203.0.113.5:30120","privacy":false,"player_privacy":false,"profile":"standard",
        "players":2,"max_players":64,"peak_24h":40,"tags":["roleplay"],"whitelisted":false,
        "verified":true,"featured":false,"resources_status":"synced","synced_unix":990,
        "resources":[{"name":"vehicles","state":"started","updated_unix":5},
                     {"name":"Banking","state":"stopped","updated_unix":6},
                     {"name":"chat","state":"started","updated_unix":7}],"resource_count":3,
        "player_list_status":"synced","player_list":[{"name":"Ava"},{"name":" "},{"name":"Ben"}]}"#;

    #[test]
    fn parses_players_resources_and_peak_from_a_synced_server() {
        let d = parse_server_detail_json(SYNCED).unwrap();
        assert!(d.online);
        assert_eq!(d.peak_24h, Some(40));
        assert_eq!(d.profile.as_deref(), Some("standard"));
        assert_eq!(d.player_status, PlayerListStatus::Synced);
        assert_eq!(d.players, vec!["Ava".to_owned(), "Ben".to_owned()]);
        assert_eq!(d.resource_status, ResourceListStatus::Synced);
        let names: Vec<&str> = d.resources.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Banking", "chat", "vehicles"]);
        assert_eq!(d.started_resources(), 2);
        assert_eq!(d.synced_unix, Some(990));
    }

    #[test]
    fn missing_or_unshared_lists_stay_empty() {
        let d = parse_server_detail_json(
            r#"{"online":false,"resources_status":"unavailable","synced_unix":null,
            "resources":[{"name":"x"}],"player_list_status":"offline","player_list":[{"name":"Old"}]}"#,
        )
        .unwrap();
        assert!(!d.online);
        assert_eq!(d.player_status, PlayerListStatus::Offline);
        assert!(d.players.is_empty());
        assert_eq!(d.resource_status, ResourceListStatus::Unavailable);
        assert!(d.resources.is_empty());
        assert_eq!(d.synced_unix, None);

        let bare = parse_server_detail_json(r#"{"name":"2.0 directory"}"#).unwrap();
        assert_eq!(bare.player_status, PlayerListStatus::Unavailable);
        assert_eq!(bare.resource_status, ResourceListStatus::Unavailable);
        assert_eq!(bare.peak_24h, None);
    }

    #[test]
    fn rejects_bodies_that_are_not_a_detail_object() {
        assert!(parse_server_detail_json("[]").is_err());
        assert!(parse_server_detail_json("{\"a\":1} x").is_err());
        assert!(parse_server_detail_json("not json").is_err());
    }

    #[test]
    fn detail_url_encodes_the_server_id() {
        assert_eq!(
            server_detail_url("https://list.example.net/", "cta:ab c/1").as_deref(),
            Some("https://list.example.net/v1/servers/cta%3Aab%20c%2F1")
        );
        assert_eq!(server_detail_url("https://list.example.net", "  "), None);
    }

    #[test]
    fn fetch_refuses_plain_http_masterlists() {
        assert_eq!(
            fetch_server_detail("http://127.0.0.1:9", "id", Duration::from_millis(50)),
            None
        );
    }

    #[test]
    fn ago_text_reads_like_the_website() {
        assert_eq!(ago_text(1000, 0), "never");
        assert_eq!(ago_text(1000, 990), "just now");
        assert_eq!(ago_text(1000, 700), "5 min ago");
        assert_eq!(ago_text(10_000, 2_800), "2 h ago");
        assert_eq!(ago_text(300_000, 100_000), "2 d ago");
    }
}

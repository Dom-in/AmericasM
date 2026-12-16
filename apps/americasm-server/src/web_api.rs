//! Public JSON for server lists and tools, next to the connect page: `/info.json`,
//! `/players.json` and `/dynamic.json` (GET only).
//!
//! What may leave the server is decided here:
//! - `vars` lists only ServerInfo ConVars (`sets`, `[server_info_convars]`, `SetConvarServerInfo`)
//!   plus a few fixed settings; `set` and `setr` values never appear, and neither does any name
//!   or value that looks like a secret.
//! - `/players.json` without the players token shows each player's id, name and ping, with every
//!   name replaced by "Player" when the server sets `privacy_player`. With the token it shows the
//!   real names and the identifiers too. No answer ever holds an IP address, and no ConVar whose
//!   name mentions an endpoint.
//!
//! Answers are built on the game loop from data it already has, at most once per
//! [`CACHE_TTL`] per kind, and rebuilt early when the player count or the running resources
//! change.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Header that carries the players token (a token in the URL is ignored).
pub const PLAYERS_TOKEN_HEADER: &str = "X-Players-Token";

/// Shorter players tokens are refused at startup.
pub const MIN_PLAYERS_TOKEN_LEN: usize = 16;

/// The `endpoint` of every `/players.json` entry.
pub const ENDPOINT_PLACEHOLDER: &str = "hidden";

/// How long a built answer is reused.
pub const CACHE_TTL: Duration = Duration::from_secs(1);

/// Wrong players tokens allowed per IP (IPv6: /64) in [`BAD_TOKEN_WINDOW`] before `429`.
const MAX_BAD_TOKENS: u32 = 5;
const BAD_TOKEN_WINDOW: Duration = Duration::from_secs(60);
const MAX_TRACKED_BAD_TOKEN_IPS: usize = 1024;

/// `vars` caps, so a script cannot turn `/info.json` into a large download.
const MAX_VARS: usize = 64;
const MAX_VAR_NAME_LEN: usize = 64;
const MAX_VAR_VALUE_LEN: usize = 512;

/// Parts of a ConVar name that mark it as private, compared without case.
const SECRET_NAME_PARTS: &[&str] = &[
    "pass",
    "pwd",
    "token",
    "key",
    "secret",
    "database",
    "db_",
    "dsn",
    "mysql",
    "postgres",
    "redis",
    "mongo",
    "connection",
    "webhook",
    "credential",
    "auth",
    "license",
    "cookie",
    "session",
    "private",
    "rcon",
    "salt",
    "cert",
    "endpoint",
];

/// The name every player has in public answers when the server sets `privacy_player`.
pub const PRIVATE_PLAYER_NAME: &str = "Player";

/// What `/info.json` and `/dynamic.json` show, read from the running server.
#[derive(Clone, Debug, Default)]
pub struct InfoData {
    /// Running resource names.
    pub resources: Vec<String>,
    /// ServerInfo ConVars (unfiltered; [`WebApi`] drops the private ones).
    pub server_info: Vec<(String, String)>,
    /// Fixed public settings, added unless a ServerInfo ConVar has the same name.
    pub settings: Vec<(String, String)>,
}

/// One connected player.
#[derive(Clone, Debug, Default)]
pub struct PlayerRow {
    pub id: u32,
    pub name: String,
    pub ping: u32,
    pub identifiers: Vec<String>,
}

/// What `/dynamic.json` shows.
#[derive(Clone, Debug, Default)]
pub struct DynamicData {
    pub hostname: String,
    pub clients: usize,
    pub max_clients: u16,
    pub gametype: String,
    pub mapname: String,
}

/// The running server, read when an answer has to be (re)built.
pub trait WebApiSource {
    fn web_api_info(&self) -> InfoData;
    fn web_api_players(&self) -> Vec<PlayerRow>;
    fn web_api_dynamic(&self) -> DynamicData;
}

/// A JSON answer; the HTTP server adds the headers.
#[derive(Debug, PartialEq, Eq)]
pub struct WebApiResponse {
    pub status: &'static str,
    pub body: String,
    /// `Access-Control-Allow-Origin: *` (public answers only).
    pub cors: bool,
}

#[derive(Clone, Copy)]
enum Kind {
    Info = 0,
    Dynamic = 1,
    PlayersPublic = 2,
    PlayersFull = 3,
}

struct Cached {
    built: Instant,
    body: String,
}

/// The three endpoints, their toggles, the players token and the answer cache.
pub struct WebApi {
    info: bool,
    players: bool,
    dynamic: bool,
    /// BLAKE3 of the players token; `blake3::Hash` compares in constant time.
    token: Option<blake3::Hash>,
    /// `privacy_player`: public answers show every player as [`PRIVATE_PLAYER_NAME`].
    hide_player_names: bool,
    cache: [Option<Cached>; 4],
    /// Player count and running resource count the cache was built for.
    key: (usize, usize),
    bad_tokens: HashMap<IpAddr, (u32, Instant)>,
}

impl std::fmt::Debug for WebApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebApi")
            .field("info", &self.info)
            .field("players", &self.players)
            .field("dynamic", &self.dynamic)
            .field("token", &self.token.map(|_| "***"))
            .finish_non_exhaustive()
    }
}

impl WebApi {
    /// `None` when all three endpoints are off. A token shorter than
    /// [`MIN_PLAYERS_TOKEN_LEN`] is refused with a warning, so `/players.json` stays anonymous.
    pub fn new(info: bool, players: bool, dynamic: bool, token: Option<&str>) -> Option<Self> {
        if !(info || players || dynamic) {
            return None;
        }
        let token = token.map(str::trim).filter(|t| !t.is_empty());
        let token = match token {
            Some(t) if t.chars().count() < MIN_PLAYERS_TOKEN_LEN => {
                tracing::warn!(
                    "web API: the players token is shorter than {MIN_PLAYERS_TOKEN_LEN} characters and is ignored; /players.json shows only the player count"
                );
                None
            }
            Some(t) => Some(blake3::hash(t.as_bytes())),
            None => None,
        };
        Some(Self {
            info,
            players,
            dynamic,
            token,
            hide_player_names: false,
            cache: [None, None, None, None],
            key: (0, 0),
            bad_tokens: HashMap::new(),
        })
    }

    /// Shows every player as [`PRIVATE_PLAYER_NAME`] in `/players.json` without the players token
    /// (the server's `privacy_player`).
    pub fn with_private_player_names(mut self, hide: bool) -> Self {
        self.hide_player_names = hide;
        self
    }

    /// Drops the cached answers when the player count or the running resources change.
    pub fn set_live_key(&mut self, players: usize, running_resources: usize) {
        let key = (players, running_resources);
        if key != self.key {
            self.key = key;
            self.cache = [None, None, None, None];
        }
    }

    /// Answers `path` (query already stripped) if it is one of the three; `None` otherwise.
    /// `limiter_ip` is the client's rate-limit key.
    pub fn route(
        &mut self,
        method: &str,
        path: &str,
        token_header: Option<&str>,
        limiter_ip: IpAddr,
        now: Instant,
        source: Option<&dyn WebApiSource>,
    ) -> Option<WebApiResponse> {
        let enabled = match path {
            "/info.json" => self.info,
            "/players.json" => self.players,
            "/dynamic.json" => self.dynamic,
            _ => return None,
        };
        if !enabled {
            return Some(plain("404 Not Found", r#"{"error":"not found"}"#));
        }
        if method != "GET" {
            return Some(plain(
                "405 Method Not Allowed",
                r#"{"error":"method not allowed"}"#,
            ));
        }
        let Some(source) = source else {
            return Some(plain(
                "503 Service Unavailable",
                r#"{"error":"unavailable"}"#,
            ));
        };
        let kind = match path {
            "/info.json" => Kind::Info,
            "/dynamic.json" => Kind::Dynamic,
            _ => match self.check_token(token_header, limiter_ip, now) {
                TokenCheck::Valid => Kind::PlayersFull,
                TokenCheck::Anonymous => Kind::PlayersPublic,
                TokenCheck::Throttled => {
                    return Some(plain(
                        "429 Too Many Requests",
                        r#"{"error":"too many wrong tokens"}"#,
                    ));
                }
            },
        };
        let slot = &mut self.cache[kind as usize];
        if slot
            .as_ref()
            .is_none_or(|c| now.saturating_duration_since(c.built) >= CACHE_TTL)
        {
            let body = match kind {
                Kind::Info => info_json(&source.web_api_info()),
                Kind::Dynamic => dynamic_json(&source.web_api_dynamic()),
                Kind::PlayersPublic => players_json(
                    &source.web_api_players(),
                    PlayersView::Public {
                        hide_names: self.hide_player_names,
                    },
                ),
                Kind::PlayersFull => players_json(&source.web_api_players(), PlayersView::Full),
            };
            *slot = Some(Cached { built: now, body });
        }
        let body = slot.as_ref().map(|c| c.body.clone()).unwrap_or_default();
        Some(WebApiResponse {
            status: "200 OK",
            body,
            cors: !matches!(kind, Kind::PlayersFull),
        })
    }

    fn check_token(&mut self, header: Option<&str>, ip: IpAddr, now: Instant) -> TokenCheck {
        let Some(sent) = header.map(str::trim).filter(|t| !t.is_empty()) else {
            return TokenCheck::Anonymous;
        };
        let Some(expected) = self.token else {
            return TokenCheck::Anonymous;
        };
        if let Some((count, since)) = self.bad_tokens.get(&ip)
            && *count >= MAX_BAD_TOKENS
            && now.saturating_duration_since(*since) < BAD_TOKEN_WINDOW
        {
            return TokenCheck::Throttled;
        }
        if blake3::hash(sent.as_bytes()) == expected {
            return TokenCheck::Valid;
        }
        if self.bad_tokens.len() >= MAX_TRACKED_BAD_TOKEN_IPS && !self.bad_tokens.contains_key(&ip)
        {
            self.bad_tokens
                .retain(|_, (_, since)| now.saturating_duration_since(*since) < BAD_TOKEN_WINDOW);
            if self.bad_tokens.len() >= MAX_TRACKED_BAD_TOKEN_IPS {
                // Still full of recent guessers: refuse new ones rather than forget old ones.
                return TokenCheck::Throttled;
            }
        }
        let entry = self.bad_tokens.entry(ip).or_insert((0, now));
        if now.saturating_duration_since(entry.1) >= BAD_TOKEN_WINDOW {
            *entry = (0, now);
        }
        entry.0 += 1;
        TokenCheck::Anonymous
    }
}

enum TokenCheck {
    Valid,
    Anonymous,
    Throttled,
}

fn plain(status: &'static str, body: &str) -> WebApiResponse {
    WebApiResponse {
        status,
        body: body.to_owned(),
        cors: false,
    }
}

/// `true` for a ConVar name that looks like it holds a password, key or address with
/// credentials.
pub fn is_secret_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SECRET_NAME_PARTS.iter().any(|part| lower.contains(part))
}

/// `true` for a value that should not be public whatever its name: a URL with credentials.
fn is_secret_value(value: &str) -> bool {
    value
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or("").contains('@'))
}

fn public_var(name: &str, value: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_VAR_NAME_LEN
        && value.len() <= MAX_VAR_VALUE_LEN
        && !is_secret_name(name)
        && !is_secret_value(value)
}

/// `/info.json`. `version` is a hash of the rest, so it changes exactly when the content does.
fn info_json(data: &InfoData) -> String {
    let mut vars: Vec<(&str, &str)> = Vec::new();
    for (name, value) in &data.server_info {
        if public_var(name, value) && !vars.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
            vars.push((name, value));
        }
    }
    for (name, value) in &data.settings {
        if public_var(name, value) && !vars.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
            vars.push((name, value));
        }
    }
    vars.sort_unstable();
    vars.truncate(MAX_VARS);

    let mut rest = String::with_capacity(512);
    rest.push_str("\"resources\":[");
    for (i, name) in data.resources.iter().enumerate() {
        if i > 0 {
            rest.push(',');
        }
        push_json_str(&mut rest, name);
    }
    rest.push_str("],\"server\":");
    push_json_str(
        &mut rest,
        &format!(
            "AmericasM {} {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS
        ),
    );
    rest.push_str(",\"vars\":{");
    for (i, (name, value)) in vars.iter().enumerate() {
        if i > 0 {
            rest.push(',');
        }
        push_json_str(&mut rest, name);
        rest.push(':');
        push_json_str(&mut rest, value);
    }
    rest.push('}');
    let hash = blake3::hash(rest.as_bytes());
    let version = u32::from_le_bytes([
        hash.as_bytes()[0],
        hash.as_bytes()[1],
        hash.as_bytes()[2],
        hash.as_bytes()[3],
    ]);
    format!("{{{rest},\"version\":{version}}}")
}

/// What a `/players.json` answer shows.
#[derive(Clone, Copy)]
enum PlayersView {
    /// Id, name (or [`PRIVATE_PLAYER_NAME`]) and ping; no identifiers.
    Public { hide_names: bool },
    /// Everything, for a request with the players token.
    Full,
}

/// `/players.json`, sorted by id.
fn players_json(players: &[PlayerRow], view: PlayersView) -> String {
    let mut sorted: Vec<&PlayerRow> = players.iter().collect();
    sorted.sort_by_key(|p| p.id);
    let mut out = String::with_capacity(32 + players.len() * 96);
    out.push('[');
    for (i, p) in sorted.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"endpoint\":");
        push_json_str(&mut out, ENDPOINT_PLACEHOLDER);
        if let PlayersView::Public { hide_names } = view {
            out.push_str(&format!(",\"id\":{},\"identifiers\":[],\"name\":", p.id));
            push_json_str(
                &mut out,
                if hide_names { PRIVATE_PLAYER_NAME } else { &p.name },
            );
            out.push_str(&format!(",\"ping\":{}}}", p.ping));
            continue;
        }
        out.push_str(&format!(",\"id\":{},\"identifiers\":[", p.id));
        let ids = p
            .identifiers
            .iter()
            .filter(|id| !id.to_ascii_lowercase().starts_with("ip:"));
        for (j, id) in ids.enumerate() {
            if j > 0 {
                out.push(',');
            }
            push_json_str(&mut out, id);
        }
        out.push_str("],\"name\":");
        push_json_str(&mut out, &p.name);
        out.push_str(&format!(",\"ping\":{}}}", p.ping));
    }
    out.push(']');
    out
}

/// `/dynamic.json`; `sv_maxclients` and `iv` are strings, as server-list tools expect.
fn dynamic_json(data: &DynamicData) -> String {
    let mut out = String::with_capacity(256);
    out.push_str(&format!("{{\"clients\":{},\"gametype\":", data.clients));
    push_json_str(&mut out, &data.gametype);
    out.push_str(",\"hostname\":");
    push_json_str(&mut out, &data.hostname);
    out.push_str(",\"iv\":\"0\",\"mapname\":");
    push_json_str(&mut out, &data.mapname);
    out.push_str(&format!(",\"sv_maxclients\":\"{}\"}}", data.max_clients));
    out
}

/// Appends `s` as a JSON string. `<`, `>` and `&` are escaped too, so the JSON is safe to
/// paste into HTML.
pub(crate) fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20
                || c == '<'
                || c == '>'
                || c == '&'
                || c == '\u{2028}'
                || c == '\u{2029}'
                || c == '\u{7f}' =>
            {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    const TOKEN: &str = "players-token-0123456789";

    struct Fake;

    impl WebApiSource for Fake {
        fn web_api_info(&self) -> InfoData {
            InfoData {
                resources: vec!["chat".to_owned(), "map\"x".to_owned()],
                server_info: vec![
                    ("sv_projectName".to_owned(), "Harbor <City>".to_owned()),
                    ("sv_playersToken".to_owned(), "leak-1".to_owned()),
                    ("discord_webhook".to_owned(), "leak-2".to_owned()),
                    ("mysql_connection_string".to_owned(), "leak-3".to_owned()),
                    ("Steam_WebApiKey".to_owned(), "leak-4".to_owned()),
                    ("backend".to_owned(), "postgres://u:leak-5@db/x".to_owned()),
                    ("onesync".to_owned(), "from-sets".to_owned()),
                ],
                settings: vec![("onesync".to_owned(), "vehicles".to_owned())],
            }
        }
        fn web_api_players(&self) -> Vec<PlayerRow> {
            vec![
                PlayerRow {
                    id: 7,
                    name: "Ann \"A\"\n".to_owned(),
                    ping: 42,
                    identifiers: vec!["cta:abc".to_owned(), "ip:10.1.2.3".to_owned()],
                },
                PlayerRow {
                    id: 3,
                    name: "Bob".to_owned(),
                    ping: 9,
                    identifiers: vec![],
                },
            ]
        }
        fn web_api_dynamic(&self) -> DynamicData {
            DynamicData {
                hostname: "Harbor".to_owned(),
                clients: 2,
                max_clients: 48,
                gametype: "Roleplay".to_owned(),
                mapname: String::new(),
            }
        }
    }

    fn get(api: &mut WebApi, path: &str, token: Option<&str>, now: Instant) -> WebApiResponse {
        let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7));
        api.route("GET", path, token, ip, now, Some(&Fake))
            .expect("web API path")
    }

    #[test]
    fn vars_keep_server_info_and_drop_secret_names_and_values() {
        let body = info_json(&Fake.web_api_info());
        assert!(body.starts_with("{\"resources\":[\"chat\",\"map\\\"x\"],\"server\":\"AmericasM "));
        assert!(body.contains("\"sv_projectName\":\"Harbor \\u003cCity\\u003e\""));
        assert!(body.contains("\"onesync\":\"from-sets\""), "{body}");
        assert!(!body.contains("vehicles"));
        for leak in ["leak-1", "leak-2", "leak-3", "leak-4", "leak-5"] {
            assert!(!body.contains(leak), "{leak} in {body}");
        }
        let version = body.rsplit("\"version\":").next().unwrap().trim_end_matches('}');
        assert!(version.parse::<u32>().is_ok(), "{body}");
        let mut changed = Fake.web_api_info();
        changed.resources.pop();
        assert_ne!(info_json(&changed).rsplit("\"version\":").next(), Some(version));
    }

    #[test]
    fn players_show_names_without_the_token_unless_the_server_hides_them() {
        let now = Instant::now();
        let mut api = WebApi::new(true, true, true, Some(TOKEN)).unwrap();
        let public = get(&mut api, "/players.json", None, now);
        assert_eq!(
            public.body,
            "[{\"endpoint\":\"hidden\",\"id\":3,\"identifiers\":[],\"name\":\"Bob\",\"ping\":9},\
             {\"endpoint\":\"hidden\",\"id\":7,\"identifiers\":[],\"name\":\"Ann \\\"A\\\"\\n\",\"ping\":42}]"
        );
        assert!(public.cors);
        let mut private = WebApi::new(true, true, true, Some(TOKEN))
            .unwrap()
            .with_private_player_names(true);
        let hidden = get(&mut private, "/players.json", None, now);
        assert_eq!(
            hidden.body,
            "[{\"endpoint\":\"hidden\",\"id\":3,\"identifiers\":[],\"name\":\"Player\",\"ping\":9},\
             {\"endpoint\":\"hidden\",\"id\":7,\"identifiers\":[],\"name\":\"Player\",\"ping\":42}]"
        );
        // The players token still shows the real names.
        let full = get(&mut private, "/players.json", Some(TOKEN), now);
        assert!(full.body.contains("\"name\":\"Bob\""), "{}", full.body);
        let full = get(&mut api, "/players.json", Some(TOKEN), now);
        assert_eq!(
            full.body,
            "[{\"endpoint\":\"hidden\",\"id\":3,\"identifiers\":[],\"name\":\"Bob\",\"ping\":9},\
             {\"endpoint\":\"hidden\",\"id\":7,\"identifiers\":[\"cta:abc\"],\
             \"name\":\"Ann \\\"A\\\"\\n\",\"ping\":42}]"
        );
        assert!(!full.cors);
    }

    #[test]
    fn wrong_tokens_are_throttled_per_ip() {
        let now = Instant::now();
        let mut api = WebApi::new(true, true, true, Some(TOKEN)).unwrap();
        for _ in 0..MAX_BAD_TOKENS {
            let r = get(&mut api, "/players.json", Some("wrong-token-0123456789"), now);
            assert_eq!(r.status, "200 OK");
            assert!(!r.body.contains("cta:abc"));
        }
        let r = get(&mut api, "/players.json", Some(TOKEN), now);
        assert_eq!(r.status, "429 Too Many Requests");
        assert_eq!(get(&mut api, "/players.json", None, now).status, "200 OK");
        let other = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 8));
        let r = api.route("GET", "/players.json", Some(TOKEN), other, now, Some(&Fake));
        assert!(r.unwrap().body.contains("cta:abc"));
        let later = now + BAD_TOKEN_WINDOW;
        assert!(get(&mut api, "/players.json", Some(TOKEN), later).body.contains("cta:abc"));
    }

    #[test]
    fn a_short_token_is_refused_and_toggles_answer_404() {
        let now = Instant::now();
        let mut api = WebApi::new(true, true, true, Some("short")).unwrap();
        assert!(!get(&mut api, "/players.json", Some("short"), now).body.contains("cta:abc"));
        assert!(WebApi::new(false, false, false, Some(TOKEN)).is_none());
        let mut api = WebApi::new(false, true, false, None).unwrap();
        assert_eq!(get(&mut api, "/info.json", None, now).status, "404 Not Found");
        assert_eq!(get(&mut api, "/dynamic.json", None, now).status, "404 Not Found");
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let post = api.route("POST", "/players.json", None, ip, now, Some(&Fake));
        assert_eq!(post.unwrap().status, "405 Method Not Allowed");
        assert!(api.route("GET", "/other.json", None, ip, now, Some(&Fake)).is_none());
        assert!(!format!("{:?}", WebApi::new(true, true, true, Some(TOKEN))).contains(TOKEN));
    }

    #[test]
    fn dynamic_json_matches_the_usual_shape() {
        assert_eq!(
            dynamic_json(&Fake.web_api_dynamic()),
            "{\"clients\":2,\"gametype\":\"Roleplay\",\"hostname\":\"Harbor\",\"iv\":\"0\",\
             \"mapname\":\"\",\"sv_maxclients\":\"48\"}"
        );
    }

    #[test]
    fn answers_are_cached_until_the_ttl_or_a_change() {
        struct Counting(std::cell::Cell<u32>);
        impl WebApiSource for Counting {
            fn web_api_info(&self) -> InfoData {
                InfoData::default()
            }
            fn web_api_players(&self) -> Vec<PlayerRow> {
                Vec::new()
            }
            fn web_api_dynamic(&self) -> DynamicData {
                self.0.set(self.0.get() + 1);
                DynamicData::default()
            }
        }
        let src = Counting(std::cell::Cell::new(0));
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let now = Instant::now();
        let mut api = WebApi::new(true, true, true, None).unwrap();
        for _ in 0..3 {
            api.route("GET", "/dynamic.json", None, ip, now, Some(&src));
        }
        assert_eq!(src.0.get(), 1);
        api.set_live_key(1, 0);
        api.route("GET", "/dynamic.json", None, ip, now, Some(&src));
        assert_eq!(src.0.get(), 2);
        api.route("GET", "/dynamic.json", None, ip, now + CACHE_TTL, Some(&src));
        assert_eq!(src.0.get(), 3);
    }
}

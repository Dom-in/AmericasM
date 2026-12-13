//! WebPanel routes for Built-in Whitelist Applications (F02).
//!
//! Security guarantees:
//! - Strict RBAC enforced before every route (`Moderator` for queue/review, `Admin` for config/delete/purge).
//! - Forwards canonical authenticated `actor` and `actor_role` to upstream `americasm-server` so
//!   live permission downgrades are enforced end-to-end.
//! - Redacts Discord webhook URLs from audit entries (never logs secret tokens).
//! - Strict input validation & query-parameter sanitization before proxying.

use crate::DEFAULT_API_PORT;
use crate::audit::AuditBuffer;
use crate::auth::{AdminIdentity, AdminRole};
use crate::http::{
    build_json_response, escape_json_str, parse_json_bool, parse_json_str, parse_json_u64,
    upstream_http_request_with_headers,
};

/// Embedded strict-CSP frontend controller (`GET /whitelist_apps.js`).
pub const WHITELIST_APPS_JS: &str = include_str!("../web/whitelist_apps.js");

/// Returns the required [`AdminRole`] for `/api/whitelist/applications*` routes, or `None` if not
/// a whitelist applications route.
pub fn required_role_for_route(method: &str, path: &str) -> Option<AdminRole> {
    match (method, path) {
        (
            "GET",
            "/api/whitelist/applications" | "/api/whitelist/applications/config",
        )
        | ("POST", "/api/whitelist/applications/review") => Some(AdminRole::Moderator),
        (
            "POST",
            "/api/whitelist/applications/config"
            | "/api/whitelist/applications/delete"
            | "/api/whitelist/applications/purge",
        ) => Some(AdminRole::Admin),
        _ => None,
    }
}

/// Request parameters forwarded to [`handle_route`].
pub struct WhitelistRouteRequest<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub body: &'a str,
}

/// Dispatches `/api/whitelist/applications*` endpoints for an already-authenticated & RBAC-checked admin.
///
/// Returns `None` if `req.path` does not belong to this route group.
pub fn handle_route(
    api_url: &str,
    api_token: &str,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    req: WhitelistRouteRequest<'_>,
) -> Option<Vec<u8>> {
    handle_route_with_headers(api_url, api_token, audit, identity, req, &[])
}

/// Same as [`handle_route`] while forwarding delegated `X-AmericasM-*` headers upstream.
pub fn handle_route_with_headers(
    api_url: &str,
    api_token: &str,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    req: WhitelistRouteRequest<'_>,
    extra_headers: &[(&str, &str)],
) -> Option<Vec<u8>> {
    let actor = identity.username.as_str();
    let role = identity.role.as_str();
    let WhitelistRouteRequest {
        method,
        path,
        query,
        body,
    } = req;

    match (method, path) {
        ("GET", "/api/whitelist/applications") => {
            let upstream = build_list_upstream_path(query);
            Some(proxy_json(api_url, api_token, "GET", &upstream, None, extra_headers))
        }
        ("GET", "/api/whitelist/applications/config") => Some(proxy_json(
            api_url,
            api_token,
            "GET",
            "/v1/whitelist/applications/config",
            None,
            extra_headers,
        )),
        ("POST", "/api/whitelist/applications/config") => {
            let trimmed = body.trim();
            if let Err(err) = validate_config_json_for_actor_injection(trimmed) {
                return Some(build_json_response(
                    400,
                    &format!(r#"{{"error":"{}"}}"#, escape_json_str(err)),
                ));
            }
            let payload = inject_actor_fields(trimmed, actor, role);
            let resp = proxy_json(
                api_url,
                api_token,
                "POST",
                "/v1/whitelist/applications/config",
                Some(&payload),
                extra_headers,
            );
            let enabled = parse_json_bool(trimmed, "enabled")
                .map(|b| format!("enabled={b}"))
                .unwrap_or_else(|| "config_updated".to_owned());
            let has_webhook = parse_json_str(trimmed, "discord_webhook_url")
                .is_some_and(|s| !s.trim().is_empty());
            let detail = if has_webhook {
                format!("{enabled}, discord_webhook=[REDACTED]")
            } else {
                enabled
            };
            audit.record_as(actor, role, "whitelist_app_config", "config", &detail);
            Some(resp)
        }
        ("POST", "/api/whitelist/applications/review") => {
            let Some(app_id) = parse_json_str(body, "application_id")
                .map(|s| s.trim().to_owned())
                .filter(|s| is_valid_app_id(s))
            else {
                return Some(build_json_response(
                    400,
                    r#"{"error":"valid application_id is required"}"#,
                ));
            };
            let Some(decision) = parse_json_str(body, "decision").and_then(|s| {
                match s.trim().to_ascii_lowercase().as_str() {
                    "accept" | "accepted" | "approve" | "approved" => Some("accept"),
                    "reject" | "rejected" | "deny" | "denied" => Some("reject"),
                    _ => None,
                }
            }) else {
                return Some(build_json_response(
                    400,
                    r#"{"error":"decision must be 'accept' or 'reject'"}"#,
                ));
            };
            let note = parse_json_str(body, "decision_note")
                .or_else(|| parse_json_str(body, "reason"))
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            if note.chars().count() > 256 || note.chars().any(|c| c.is_control()) {
                return Some(build_json_response(
                    400,
                    r#"{"error":"decision_note must be <= 256 printable characters"}"#,
                ));
            }

            let mut payload = format!(
                r#"{{"application_id":"{}","decision":"{}","decision_note":"{}","actor":"{}","actor_role":"{}""#,
                escape_json_str(&app_id),
                decision,
                escape_json_str(&note),
                escape_json_str(actor),
                role,
            );
            if let Some(rev) = parse_json_u64(body, "expected_revision") {
                payload.push_str(&format!(r#","expected_revision":{rev}"#));
            }
            if let Some(add_wl) = parse_json_bool(body, "add_to_whitelist") {
                payload.push_str(&format!(r#","add_to_whitelist":{add_wl}"#));
            }
            payload.push('}');

            let resp = proxy_json(
                api_url,
                api_token,
                "POST",
                "/v1/whitelist/applications/review",
                Some(&payload),
                extra_headers,
            );
            audit.record_as(
                actor,
                role,
                "whitelist_app_review",
                &app_id,
                &format!("decision={decision}"),
            );
            Some(resp)
        }
        ("POST", "/api/whitelist/applications/delete") => {
            let app_id = parse_json_str(body, "application_id")
                .map(|s| s.trim().to_owned())
                .filter(|s| is_valid_app_id(s));
            let identity_id = parse_json_str(body, "identity_id")
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| is_valid_cta_id(s));

            let (payload, target, detail) = if let Some(aid) = app_id {
                (
                    format!(
                        r#"{{"application_id":"{}","actor":"{}","actor_role":"{}"}}"#,
                        escape_json_str(&aid),
                        escape_json_str(actor),
                        role
                    ),
                    aid,
                    "delete_application",
                )
            } else if let Some(cid) = identity_id {
                (
                    format!(
                        r#"{{"identity_id":"{}","actor":"{}","actor_role":"{}"}}"#,
                        escape_json_str(&cid),
                        escape_json_str(actor),
                        role
                    ),
                    cid,
                    "delete_identity_data",
                )
            } else {
                return Some(build_json_response(
                    400,
                    r#"{"error":"provide valid application_id or canonical cta: identity_id"}"#,
                ));
            };

            let resp = proxy_json(
                api_url,
                api_token,
                "POST",
                "/v1/whitelist/applications/delete",
                Some(&payload),
                extra_headers,
            );
            audit.record_as(actor, role, "whitelist_app_delete", &target, detail);
            Some(resp)
        }
        ("POST", "/api/whitelist/applications/purge") => {
            let payload = format!(
                r#"{{"actor":"{}","actor_role":"{}"}}"#,
                escape_json_str(actor),
                role
            );
            let resp = proxy_json(
                api_url,
                api_token,
                "POST",
                "/v1/whitelist/applications/purge",
                Some(&payload),
                extra_headers,
            );
            audit.record_as(
                actor,
                role,
                "whitelist_app_purge",
                "retention",
                "retention purge requested",
            );
            Some(resp)
        }
        _ => None,
    }
}

fn build_list_upstream_path(query: Option<&str>) -> String {
    let Some(q) = query.filter(|s| !s.is_empty()) else {
        return "/v1/whitelist/applications".to_owned();
    };
    let mut params = Vec::new();
    for pair in q.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "status" => {
                let norm = v.trim().to_ascii_lowercase();
                if matches!(
                    norm.as_str(),
                    "pending" | "accepted" | "rejected" | "withdrawn"
                ) {
                    params.push(format!("status={norm}"));
                }
            }
            "limit" => {
                if let Ok(n) = v.trim().parse::<u64>() {
                    params.push(format!("limit={}", n.clamp(1, 200)));
                }
            }
            "offset" => {
                if let Ok(n) = v.trim().parse::<u64>() {
                    params.push(format!("offset={}", n.min(100_000)));
                }
            }
            "q" => {
                let decoded = percent_decode_query_value(v);
                if !decoded.is_empty() {
                    params.push(format!("q={}", percent_encode_query_value(&decoded)));
                }
            }
            _ => {}
        }
    }
    if params.is_empty() {
        "/v1/whitelist/applications".to_owned()
    } else {
        format!("/v1/whitelist/applications?{}", params.join("&"))
    }
}

const MAX_CONFIG_JSON_DEPTH: usize = 32;

/// Strictly validates that `json` is a single balanced JSON object (with bounded nesting depth and
/// no trailing tokens) and rejects ANY top-level key that unescapes (including `\uXXXX`) to
/// `"actor"` or `"actor_role"`, regardless of its value type.
fn validate_config_json_for_actor_injection(json: &str) -> Result<(), &'static str> {
    let mut s = JsonScanner { src: json, pos: 0 };
    s.skip_ws();
    s.expect('{')?;
    s.skip_ws();
    if s.peek() != Some('}') {
        loop {
            s.skip_ws();
            let key = s.read_unescaped_string()?;
            if key == "actor" || key == "actor_role" {
                return Err("actor and actor_role are server-assigned and must not be supplied by clients");
            }
            s.skip_ws();
            s.expect(':')?;
            s.skip_value(1)?;
            s.skip_ws();
            if s.peek() == Some(',') {
                s.next_char();
            } else {
                break;
            }
        }
    }
    s.expect('}')?;
    s.skip_ws();
    if s.peek().is_some() {
        return Err("unexpected trailing content after JSON object");
    }
    Ok(())
}

struct JsonScanner<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> JsonScanner<'a> {
    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_ascii_whitespace() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn expect(&mut self, ch: char) -> Result<(), &'static str> {
        match self.next_char() {
            Some(c) if c == ch => Ok(()),
            _ => Err("malformed JSON object"),
        }
    }

    fn read_unescaped_string(&mut self) -> Result<String, &'static str> {
        self.expect('"')?;
        let mut out = String::new();
        while let Some(c) = self.next_char() {
            match c {
                '"' => return Ok(out),
                '\\' => match self.next_char() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{0008}'),
                    Some('f') => out.push('\u{000C}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let hex = self
                            .src
                            .get(self.pos..self.pos + 4)
                            .ok_or("truncated unicode escape")?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| "invalid unicode escape")?;
                        self.pos += 4;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        } else {
                            // Reject unpaired surrogate or invalid scalar in key/string cleanly.
                            return Err("invalid unicode scalar escape");
                        }
                    }
                    _ => return Err("invalid JSON escape sequence"),
                },
                c if (c as u32) < 0x20 => return Err("unescaped control character in JSON string"),
                other => out.push(other),
            }
        }
        Err("unterminated JSON string")
    }

    fn skip_value(&mut self, depth: usize) -> Result<(), &'static str> {
        if depth >= MAX_CONFIG_JSON_DEPTH {
            return Err("JSON nesting depth exceeded");
        }
        self.skip_ws();
        match self.peek() {
            Some('"') => {
                let _ = self.read_unescaped_string()?;
                Ok(())
            }
            Some('{') => {
                self.next_char();
                self.skip_ws();
                if self.peek() != Some('}') {
                    loop {
                        self.skip_ws();
                        let _ = self.read_unescaped_string()?;
                        self.skip_ws();
                        self.expect(':')?;
                        self.skip_value(depth + 1)?;
                        self.skip_ws();
                        if self.peek() == Some(',') {
                            self.next_char();
                        } else {
                            break;
                        }
                    }
                }
                self.expect('}')
            }
            Some('[') => {
                self.next_char();
                self.skip_ws();
                if self.peek() != Some(']') {
                    loop {
                        self.skip_value(depth + 1)?;
                        self.skip_ws();
                        if self.peek() == Some(',') {
                            self.next_char();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(']')
            }
            Some('t') if self.src[self.pos..].starts_with("true") => {
                self.pos += 4;
                Ok(())
            }
            Some('f') if self.src[self.pos..].starts_with("false") => {
                self.pos += 5;
                Ok(())
            }
            Some('n') if self.src[self.pos..].starts_with("null") => {
                self.pos += 4;
                Ok(())
            }
            Some(c) if c == '-' || c.is_ascii_digit() => {
                let start = self.pos;
                while let Some(d) = self.peek() {
                    if d.is_ascii_digit() || matches!(d, '-' | '+' | '.' | 'e' | 'E') {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                if self.pos == start {
                    Err("invalid JSON number")
                } else {
                    Ok(())
                }
            }
            _ => Err("invalid JSON value"),
        }
    }
}

fn percent_decode_query_value(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().min(128));
    let mut i = 0usize;
    while i < bytes.len() && out.len() < 128 {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out)
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn percent_encode_query_value(clean: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(clean.len() + 8);
    for &b in clean.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn inject_actor_fields(json_obj: &str, actor: &str, role: &str) -> String {
    let inner = json_obj
        .trim()
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or("")
        .trim();
    // Prepend canonical server-authenticated identity so first-key JSON parsers always read it.
    if inner.is_empty() {
        format!(
            r#"{{"actor":"{}","actor_role":"{}"}}"#,
            escape_json_str(actor),
            role
        )
    } else {
        format!(
            r#"{{"actor":"{}","actor_role":"{}",{inner}}}"#,
            escape_json_str(actor),
            role
        )
    }
}

fn is_valid_app_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_valid_cta_id(s: &str) -> bool {
    let Some(hex) = s.strip_prefix("cta:") else {
        return false;
    };
    hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn proxy_json(
    api_url: &str,
    api_token: &str,
    method: &str,
    upstream_path: &str,
    body: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    match upstream_http_request_with_headers(
        api_url,
        DEFAULT_API_PORT,
        method,
        upstream_path,
        Some(api_token),
        extra_headers,
        body,
    ) {
        Ok((status, resp_body)) => {
            let safe = if resp_body.trim().is_empty() {
                "{}".to_owned()
            } else {
                resp_body
            };
            build_json_response(status, &safe)
        }
        Err(err) => build_json_response(
            502,
            &format!(
                r#"{{"error":"upstream admin API unreachable","detail":"{}"}}"#,
                escape_json_str(&err.to_string())
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn rbac_roles_match_least_privilege() {
        assert_eq!(
            required_role_for_route("GET", "/api/whitelist/applications"),
            Some(AdminRole::Moderator)
        );
        assert_eq!(
            required_role_for_route("POST", "/api/whitelist/applications/review"),
            Some(AdminRole::Moderator)
        );
        assert_eq!(
            required_role_for_route("POST", "/api/whitelist/applications/config"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_route("POST", "/api/whitelist/applications/delete"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_route("POST", "/api/whitelist/applications/purge"),
            Some(AdminRole::Admin)
        );
        assert_eq!(required_role_for_route("GET", "/api/status"), None);
    }

    #[test]
    fn review_validation_rejects_bad_decision_and_forwards_valid_request() {
        let mut audit = AuditBuffer::new();
        let identity = AdminIdentity {
            username: "mod_jane".to_owned(),
            role: AdminRole::Moderator,
        };
        let bad = handle_route(
            "http://127.0.0.1:1",
            "tok",
            &mut audit,
            &identity,
            WhitelistRouteRequest {
                method: "POST",
                path: "/api/whitelist/applications/review",
                query: None,
                body: r#"{"application_id":"wapp-000001","decision":"maybe"}"#,
            },
        )
        .expect("route matched");
        let bad_str = String::from_utf8_lossy(&bad);
        assert!(bad_str.starts_with("HTTP/1.1 400"));

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let mut raw = Vec::new();
            let mut chunk = [0u8; 1024];
            let hdr_end = loop {
                let n = s.read(&mut chunk).expect("read hdr");
                assert!(n > 0);
                raw.extend_from_slice(&chunk[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
            };
            let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]).into_owned();
            let content_len: usize = hdr_str
                .lines()
                .skip(1)
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while raw.len() < hdr_end + 4 + content_len {
                let n = s.read(&mut chunk).expect("read body");
                assert!(n > 0);
                raw.extend_from_slice(&chunk[..n]);
            }
            let req = String::from_utf8_lossy(&raw).into_owned();
            assert!(req.contains("/v1/whitelist/applications/review"));
            assert!(req.contains(r#""actor":"mod_jane""#));
            assert!(req.contains(r#""actor_role":"moderator""#));
            assert!(req.contains(r#""expected_revision":2"#));
            let body = r#"{"ok":true}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            s.write_all(resp.as_bytes()).expect("write");
        });

        let ok = handle_route(
            &format!("http://{addr}"),
            "tok",
            &mut audit,
            &identity,
            WhitelistRouteRequest {
                method: "POST",
                path: "/api/whitelist/applications/review",
                query: None,
                body: r#"{"application_id":"wapp-000001","decision":"accept","decision_note":"Welcome!","expected_revision":2}"#,
            },
        )
        .expect("route matched");
        let ok_str = String::from_utf8_lossy(&ok);
        assert!(ok_str.starts_with("HTTP/1.1 200"));
        handle.join().expect("join");
    }

    #[test]
    fn config_audit_redacts_discord_webhook_secret() {
        let mut audit = AuditBuffer::new();
        let identity = AdminIdentity {
            username: "owner".to_owned(),
            role: AdminRole::Superadmin,
        };
        let _ = handle_route(
            "http://127.0.0.1:1",
            "tok",
            &mut audit,
            &identity,
            WhitelistRouteRequest {
                method: "POST",
                path: "/api/whitelist/applications/config",
                query: None,
                body: r#"{"enabled":true,"discord_webhook_url":"https://discord.com/api/webhooks/12345/SUPER_SECRET_TOKEN"}"#,
            },
        );
        let entries = audit.collect_filtered(None, None, 10, None, None, None);
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].detail.contains("SUPER_SECRET_TOKEN"));
        assert!(entries[0].detail.contains("[REDACTED]"));
    }

    #[test]
    fn webpanel_serves_whitelist_apps_js_with_strict_csp_and_enforces_rbac() {
        use std::net::TcpStream;
        use std::time::{Duration, Instant};

        use crate::{WebPanelConfig, WebPanelServer};

        let mut cfg = WebPanelConfig::new("http://127.0.0.1:1", "owner-token-1234567890")
            .with_admin_account("viewer_u", AdminRole::Viewer, "viewer-token-1234567890")
            .with_admin_account("mod_u", AdminRole::Moderator, "mod-token-1234567890");
        cfg.bind = "127.0.0.1:0".to_owned();
        let mut panel = WebPanelServer::bind(cfg).expect("bind webpanel");
        let addr = panel.local_addr();

        let send = |panel: &mut WebPanelServer, req: String| -> String {
            let mut client = TcpStream::connect(addr).expect("connect");
            client.set_nonblocking(true).expect("nonblocking");
            let mut written = 0;
            let bytes = req.as_bytes();
            while written < bytes.len() {
                panel.poll(Instant::now());
                match client.write(&bytes[written..]) {
                    Ok(n) => written += n,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => panic!("write failed: {e}"),
                }
            }
            let mut resp = Vec::new();
            for _ in 0..80 {
                panel.poll(Instant::now());
                let mut buf = [0u8; 4096];
                match client.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => resp.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
            String::from_utf8_lossy(&resp).into_owned()
        };

        // 1. Public asset /whitelist_apps.js served with strict CSP header.
        let js_resp = send(
            &mut panel,
            format!("GET /whitelist_apps.js HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        );
        assert!(js_resp.starts_with("HTTP/1.1 200"));
        assert!(js_resp.contains("Content-Security-Policy: default-src 'self'"));
        assert!(js_resp.contains("AmericasMWhitelistApps"));

        // 2. Viewer is denied (403) on GET /api/whitelist/applications.
        let viewer_resp = send(
            &mut panel,
            format!(
                "GET /api/whitelist/applications HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer viewer-token-1234567890\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(viewer_resp.starts_with("HTTP/1.1 403"));

        // 3. Moderator is denied (403) on POST /api/whitelist/applications/config.
        let body = r#"{"enabled":true}"#;
        let mod_cfg_resp = send(
            &mut panel,
            format!(
                "POST /api/whitelist/applications/config HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer mod-token-1234567890\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            ),
        );
        assert!(mod_cfg_resp.starts_with("HTTP/1.1 403"));
    }

    #[test]
    fn config_route_rejects_client_supplied_actor_or_role_spoofing() {
        let mut audit = AuditBuffer::new();
        let identity = AdminIdentity {
            username: "admin_u".to_owned(),
            role: AdminRole::Admin,
        };
        for payload in [
            r#"{"actor_role":"superadmin","enabled":true}"#,
            r#"{"enabled":true,"min_config_role":"superadmin","actor\u005frole":"superadmin"}"#,
            r#"{"enabled":true,"\u0061ctor":"owner"}"#,
            r#"{"enabled":true,"actor_role":null}"#,
            r#"{"enabled":true}{"actor_role":"superadmin"}"#,
        ] {
            let spoofed = handle_route(
                "http://127.0.0.1:1",
                "tok",
                &mut audit,
                &identity,
                WhitelistRouteRequest {
                    method: "POST",
                    path: "/api/whitelist/applications/config",
                    query: None,
                    body: payload,
                },
            )
            .expect("route matched");
            assert!(
                String::from_utf8_lossy(&spoofed).starts_with("HTTP/1.1 400"),
                "payload should be rejected with 400: {payload}"
            );
        }
    }

    #[test]
    fn list_query_preserves_encoded_cta_prefix_and_multiword_search() {
        let p1 = build_list_upstream_path(Some("status=pending&q=cta%3A0123456789abcdef&limit=50"));
        assert_eq!(
            p1,
            "/v1/whitelist/applications?status=pending&q=cta%3A0123456789abcdef&limit=50"
        );
        let p2 = build_list_upstream_path(Some("q=Alex+Rivera"));
        assert_eq!(p2, "/v1/whitelist/applications?q=Alex%20Rivera");
        assert_eq!(
            percent_decode_query_value("cta%3A0123456789abcdef"),
            "cta:0123456789abcdef"
        );
        assert_eq!(percent_decode_query_value("Alex+Rivera"), "Alex Rivera");
    }
}

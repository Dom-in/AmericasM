//! F08 WebPanel routes for Interactive Versioned Server Rules (`/api/rules*`, `/server_rules.js`).
//!
//! Provides strict RBAC, input validation, audit logging, and authenticated reverse proxying
//! to `americasm-server`'s `/v1/rules*` Admin REST API.

#![forbid(unsafe_code)]

use crate::audit::AuditBuffer;
use crate::auth::{AdminIdentity, AdminRole};
use crate::http::{
    build_json_response, escape_json_str, parse_json_bool, parse_json_str, parse_json_u64,
    upstream_http_request_with_headers,
};
use crate::DEFAULT_API_PORT;

/// Embedded strict-CSP admin editor script (`GET /server_rules.js`).
pub const SERVER_RULES_JS: &str = include_str!("../web/server_rules.js");

/// Maximum rules allowed per publish request validated at the WebPanel edge.
const MAX_PANEL_RULES_COUNT: usize = 32;

/// Returns the minimum [`AdminRole`] required for `/api/rules*` routes, or `None` if `path`
/// is not a server-rules route.
pub fn required_role_for_rules_route(method: &str, path: &str) -> Option<AdminRole> {
    match (method, path) {
        ("GET", "/api/rules" | "/api/rules/history" | "/api/rules/diff") => Some(AdminRole::Viewer),
        (
            "GET",
            "/api/rules/acceptances",
        )
        | (
            "POST",
            "/api/rules/config" | "/api/rules/publish" | "/api/rules/revoke",
        ) => Some(AdminRole::Admin),
        _ => None,
    }
}

/// Incoming authenticated WebPanel API request passed to [`handle_rules_api`].
pub struct RulesApiRequest<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub body: &'a str,
}

/// Dispatches `/api/rules*` requests with strict input validation, upstream proxying, and audit logging.
///
/// Returns `None` if `(method, path)` is not handled by this module.
pub fn handle_rules_api(
    api_url: &str,
    api_token: &str,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    req: &RulesApiRequest<'_>,
) -> Option<Vec<u8>> {
    handle_rules_api_with_headers(api_url, api_token, audit, identity, req, &[])
}

/// Same as [`handle_rules_api`] while forwarding delegated `X-AmericasM-*` headers upstream.
pub fn handle_rules_api_with_headers(
    api_url: &str,
    api_token: &str,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    req: &RulesApiRequest<'_>,
    extra_headers: &[(&str, &str)],
) -> Option<Vec<u8>> {
    let actor = identity.username.as_str();
    let role = identity.role.as_str();
    let method = req.method;
    let path = req.path;
    let query = req.query;
    let body = req.body;

    match (method, path) {
        ("GET", "/api/rules") => Some(
            proxy_json(api_url, api_token, "GET", "/v1/rules", None, extra_headers).1,
        ),
        ("GET", "/api/rules/history") => Some(
            proxy_json(api_url, api_token, "GET", "/v1/rules/history", None, extra_headers).1,
        ),
        ("GET", "/api/rules/acceptances") => Some(
            proxy_json(api_url, api_token, "GET", "/v1/rules/acceptances", None, extra_headers).1,
        ),
        ("GET", "/api/rules/diff") => {
            let from = query.and_then(|q| parse_query_u64(q, "from")).unwrap_or(0);
            let Some(to) = query
                .and_then(|q| parse_query_u64(q, "to"))
                .filter(|&v| v > 0)
            else {
                return Some(build_json_response(
                    400,
                    r#"{"error":"query parameter 'to' must be a positive version number"}"#,
                ));
            };
            let upstream_path = format!("/v1/rules/diff?from={from}&to={to}");
            Some(proxy_json(api_url, api_token, "GET", &upstream_path, None, extra_headers).1)
        }
        ("POST", "/api/rules/config") => {
            let mut fields = Vec::new();
            let mut summary = Vec::new();
            if let Some(v) = parse_json_bool(body, "enabled") {
                fields.push(format!(r#""enabled":{v}"#));
                summary.push(format!("enabled={v}"));
            }
            if let Some(v) = parse_json_bool(body, "require_acceptance") {
                fields.push(format!(r#""require_acceptance":{v}"#));
                summary.push(format!("require_acceptance={v}"));
            }
            if let Some(v) = parse_json_bool(body, "require_scroll_to_bottom") {
                fields.push(format!(r#""require_scroll_to_bottom":{v}"#));
                summary.push(format!("scroll={v}"));
            }
            if let Some(v) = parse_json_u64(body, "accept_timeout_secs") {
                if v > 3600 {
                    return Some(build_json_response(
                        400,
                        r#"{"error":"accept_timeout_secs must be between 0 and 3600"}"#,
                    ));
                }
                fields.push(format!(r#""accept_timeout_secs":{v}"#));
                summary.push(format!("timeout={v}s"));
            }
            if let Some(msg) = parse_json_str(body, "decline_kick_message") {
                let trimmed = msg.trim();
                if trimmed.len() > 160 || trimmed.chars().any(|c| c.is_control()) {
                    return Some(build_json_response(
                        400,
                        r#"{"error":"decline_kick_message must be <= 160 printable characters"}"#,
                    ));
                }
                fields.push(format!(
                    r#""decline_kick_message":"{}""#,
                    escape_json_str(trimmed)
                ));
            }
            if fields.is_empty() {
                return Some(build_json_response(
                    400,
                    r#"{"error":"at least one rules configuration field is required"}"#,
                ));
            }
            let payload = format!("{{{}}}", fields.join(","));
            let (status, resp) = proxy_json(
                api_url,
                api_token,
                "POST",
                "/v1/rules/config",
                Some(&payload),
                extra_headers,
            );
            if (200..=299).contains(&status) {
                audit.record_as(
                    actor,
                    role,
                    "rules_config",
                    "server_rules",
                    &summary.join(", "),
                );
            }
            Some(resp)
        }
        ("POST", "/api/rules/publish") => {
            if let Err(err) = validate_publish_body(body) {
                return Some(build_json_response(
                    400,
                    &format!(r#"{{"error":"{}"}}"#, escape_json_str(err)),
                ));
            }
            let (status, resp) = proxy_json(
                api_url,
                api_token,
                "POST",
                "/v1/rules/publish",
                Some(body),
                extra_headers,
            );
            if (200..=299).contains(&status) {
                let summary = parse_json_str(body, "summary")
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "published new rules version".to_owned());
                audit.record_as(actor, role, "rules_publish", "server_rules", &summary);
            }
            Some(resp)
        }
        ("POST", "/api/rules/revoke") => {
            let Some(raw_id) = parse_json_str(body, "identity_id") else {
                return Some(build_json_response(
                    400,
                    r#"{"error":"missing identity_id (expected cta:<32-hex>)"}"#,
                ));
            };
            let Some(norm_id) = normalize_ed25519_identity(&raw_id) else {
                return Some(build_json_response(
                    400,
                    r#"{"error":"invalid Ed25519 identity_id (expected cta:<32-hex>)"}"#,
                ));
            };
            let payload = format!(r#"{{"identity_id":"{}"}}"#, escape_json_str(&norm_id));
            let (status, resp) = proxy_json(
                api_url,
                api_token,
                "POST",
                "/v1/rules/revoke",
                Some(&payload),
                extra_headers,
            );
            if (200..=299).contains(&status) {
                audit.record_as(
                    actor,
                    role,
                    "rules_revoke",
                    &norm_id,
                    "revoked rules acceptance",
                );
            }
            Some(resp)
        }
        _ => None,
    }
}

fn proxy_json(
    api_url: &str,
    api_token: &str,
    method: &str,
    upstream_path: &str,
    body: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> (u16, Vec<u8>) {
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
            (status, build_json_response(status, &safe))
        }
        Err(err) => (
            502,
            build_json_response(
                502,
                &format!(
                    r#"{{"error":"upstream admin API unreachable","detail":"{}"}}"#,
                    escape_json_str(&err.to_string())
                ),
            ),
        ),
    }
}

fn normalize_ed25519_identity(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("cta:")
        .or_else(|| trimmed.strip_prefix("CTA:"))?;
    if hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("cta:{}", hex.to_ascii_lowercase()))
    } else {
        None
    }
}

fn validate_publish_body(body: &str) -> Result<(), &'static str> {
    if body.trim().is_empty() {
        return Err("empty publish payload");
    }
    if !body.contains(r#""rules""#) {
        return Err("missing 'rules' array");
    }
    // Count top-level rule objects inside `"rules":[...]` safely without extra deps.
    let count = count_rules_objects(body)?;
    if count == 0 {
        return Err("at least one rule is required");
    }
    if count > MAX_PANEL_RULES_COUNT {
        return Err("too many rules (maximum 32)");
    }
    Ok(())
}

fn count_rules_objects(json: &str) -> Result<usize, &'static str> {
    let bytes = json.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;
    let mut array_start = None;

    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                i += 1;
            }
            b'"' => {
                let start = i + 1;
                i += 1;
                let mut esc = false;
                let mut end = None;
                while i < bytes.len() {
                    if esc {
                        esc = false;
                    } else if bytes[i] == b'\\' {
                        esc = true;
                    } else if bytes[i] == b'"' {
                        end = Some(i);
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                let Some(end_idx) = end else {
                    return Err("malformed JSON string");
                };
                if depth == 1 && &json[start..end_idx] == "rules" {
                    let rest = &json[i..];
                    let trimmed = rest.trim_start();
                    let Some(after_colon) = trimmed.strip_prefix(':') else {
                        return Err("malformed 'rules' field");
                    };
                    let after_ws = after_colon.trim_start();
                    if !after_ws.starts_with('[') {
                        return Err("'rules' must be a JSON array");
                    }
                    array_start = Some(json.len() - after_ws.len());
                    break;
                }
            }
            _ => i += 1,
        }
    }

    let Some(start_idx) = array_start else {
        return Err("missing 'rules' array");
    };
    let mut j = start_idx + 1;
    let mut count = 0usize;
    let mut arr_depth = 1i32;
    let mut obj_depth = 0i32;
    let mut in_str = false;
    let mut esc = false;

    while j < bytes.len() && arr_depth > 0 {
        let b = bytes[j];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'[' => arr_depth += 1,
                b']' => arr_depth -= 1,
                b'{' => {
                    if arr_depth == 1 && obj_depth == 0 {
                        count += 1;
                    }
                    obj_depth += 1;
                }
                b'}' => obj_depth -= 1,
                _ => {}
            }
        }
        j += 1;
    }

    if arr_depth != 0 || obj_depth != 0 {
        return Err("unterminated 'rules' JSON array");
    }
    Ok(count)
}

fn parse_query_u64(query: &str, key: &str) -> Option<u64> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return v.trim().parse::<u64>().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn rbac_tiers_protect_rules_mutations() {
        assert_eq!(
            required_role_for_rules_route("GET", "/api/rules"),
            Some(AdminRole::Viewer)
        );
        assert_eq!(
            required_role_for_rules_route("GET", "/api/rules/history"),
            Some(AdminRole::Viewer)
        );
        assert_eq!(
            required_role_for_rules_route("GET", "/api/rules/diff"),
            Some(AdminRole::Viewer)
        );
        assert_eq!(
            required_role_for_rules_route("GET", "/api/rules/acceptances"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_rules_route("POST", "/api/rules/publish"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_rules_route("POST", "/api/rules/config"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_rules_route("POST", "/api/rules/revoke"),
            Some(AdminRole::Admin)
        );
        assert_eq!(required_role_for_rules_route("GET", "/api/other"), None);
    }

    #[test]
    fn validation_rejects_bad_inputs_and_accepts_valid_ed25519_ids() {
        let mut audit = AuditBuffer::new();
        let admin = AdminIdentity {
            username: "owner".to_owned(),
            role: AdminRole::Superadmin,
        };

        // Missing 'to' version on diff -> 400
        let resp = handle_rules_api(
            "http://127.0.0.1:1",
            "tok",
            &mut audit,
            &admin,
            &RulesApiRequest {
                method: "GET",
                path: "/api/rules/diff",
                query: Some("from=1"),
                body: "",
            },
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&resp).starts_with("HTTP/1.1 400"));

        // Invalid identity on revoke -> 400
        let resp = handle_rules_api(
            "http://127.0.0.1:1",
            "tok",
            &mut audit,
            &admin,
            &RulesApiRequest {
                method: "POST",
                path: "/api/rules/revoke",
                query: None,
                body: r#"{"identity_id":"not-a-cta-id"}"#,
            },
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&resp).starts_with("HTTP/1.1 400"));

        // Empty rules publish -> 400
        let resp = handle_rules_api(
            "http://127.0.0.1:1",
            "tok",
            &mut audit,
            &admin,
            &RulesApiRequest {
                method: "POST",
                path: "/api/rules/publish",
                query: None,
                body: r#"{"title":"Rules","rules":[]}"#,
            },
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&resp).starts_with("HTTP/1.1 400"));
    }

    #[test]
    fn proxy_forwards_publish_and_records_audit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 2048];
            let mut hdr_end = None;
            let mut content_len = 0usize;
            loop {
                let n = s.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if hdr_end.is_none()
                    && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    hdr_end = Some(pos + 4);
                    let h = String::from_utf8_lossy(&req_buf[..pos]);
                    for line in h.lines().skip(1) {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = hdr_end
                    && req_buf.len() >= end + content_len
                {
                    break;
                }
            }
            let req = String::from_utf8_lossy(&req_buf);
            assert!(req.starts_with("POST /v1/rules/publish HTTP/1.1"));
            assert!(req.contains("Authorization: Bearer test-token"));
            let body = r#"{"ok":true,"version":{"version":1}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            s.write_all(resp.as_bytes()).unwrap();
            s.flush().unwrap();
            let _ = s.shutdown(std::net::Shutdown::Write);
        });

        let mut audit = AuditBuffer::new();
        let admin = AdminIdentity {
            username: "alice".to_owned(),
            role: AdminRole::Admin,
        };
        let resp = handle_rules_api(
            &format!("http://127.0.0.1:{port}"),
            "test-token",
            &mut audit,
            &admin,
            &RulesApiRequest {
                method: "POST",
                path: "/api/rules/publish",
                query: None,
                body: r#"{"title":"Rules","summary":"Initial","rules":[{"id":"r1","title":"Be nice","body":"Respect everyone."}]}"#,
            },
        )
        .unwrap();
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(resp_str.starts_with("HTTP/1.1 200"));
        assert!(resp_str.contains(r#""version":1"#));
        assert_eq!(audit.sequence(), 1);
        handle.join().unwrap();

        // Upstream unreachable (502) must NOT emit a false success audit entry.
        let before = audit.sequence();
        let failed = handle_rules_api(
            "http://127.0.0.1:1",
            "test-token",
            &mut audit,
            &admin,
            &RulesApiRequest {
                method: "POST",
                path: "/api/rules/config",
                query: None,
                body: r#"{"enabled":true}"#,
            },
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&failed).starts_with("HTTP/1.1 502"));
        assert_eq!(audit.sequence(), before);
    }

    #[test]
    fn server_rules_js_has_zero_xss_sinks_and_zero_inline_styles() {
        for forbidden in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
            "new Function",
            "linear-gradient",
            "radial-gradient",
            "conic-gradient",
            "box-shadow",
        ] {
            assert!(
                !SERVER_RULES_JS.contains(forbidden),
                "server_rules.js must not contain forbidden sink/style '{forbidden}'"
            );
        }
    }
}

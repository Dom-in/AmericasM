//! Web Panel routes for F16 (Visual Resource Configuration) and F19 (Reliable Webhook Delivery).
//!
//! Security guarantees:
//! - Strict RBAC role mapping (`required_role_for_ops_route`).
//! - Authoritative `actor` and `actor_role` injected from the verified [`AdminIdentity`] (never
//!   trusted from client JSON body).
//! - Resource names and IDs strictly validated before proxying to `americasm-server`.
//! - Sensitive values and secrets are never logged into panel audit receipts.

use crate::audit::AuditBuffer;
use crate::auth::{AdminIdentity, AdminRole};
use crate::http::{
    build_json_response, escape_json_str, is_valid_resource_name, parse_json_str, parse_json_u64,
    upstream_http_request_with_headers,
};
use crate::{DEFAULT_API_PORT, WebPanelConfig};

/// Embedded strict-CSP operations UI controller (`GET /ops_features.js`).
/// Zero `innerHTML`, zero inline scripts/styles, zero CSS gradients, zero neon glows, 100% English.
pub const OPS_FEATURES_JS: &str = include_str!("../web/ops_features.js");

/// Returns the minimum [`AdminRole`] required for `/api/ops/*` routes, or `None` if `path`
/// is not handled by this module.
pub fn required_role_for_ops_route(method: &str, path: &str) -> Option<AdminRole> {
    match (method, path) {
        // F16 Visual Resource Configuration
        ("GET", "/api/ops/resource-config") => Some(AdminRole::Viewer),
        ("GET", "/api/ops/resource-config/history") => Some(AdminRole::Admin),
        // Individual fields may permit Moderator, Admin, or Superadmin; server enforces per-field role.
        ("POST", "/api/ops/resource-config/apply") => Some(AdminRole::Moderator),
        ("POST", "/api/ops/resource-config/reset" | "/api/ops/resource-config/rollback") => {
            Some(AdminRole::Admin)
        }
        // F19 Reliable Webhook Delivery
        ("GET", "/api/ops/webhooks" | "/api/ops/webhooks/detail") => Some(AdminRole::Admin),
        ("POST", "/api/ops/webhooks/retry" | "/api/ops/webhooks/cancel") => Some(AdminRole::Admin),
        _ => None,
    }
}

/// Dispatches an authenticated `/api/ops/*` request. Returns `None` if `path` is not an ops route.
pub fn handle_ops_api(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    method: &str,
    path: &str,
    query: Option<&str>,
    body: &str,
) -> Option<Vec<u8>> {
    handle_ops_api_with_headers(config, audit, identity, method, path, query, body, &[])
}

/// Same as [`handle_ops_api`] while forwarding delegated `X-AmericasM-*` headers upstream.
#[allow(clippy::too_many_arguments)]
pub fn handle_ops_api_with_headers(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    method: &str,
    path: &str,
    query: Option<&str>,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Option<Vec<u8>> {
    match (method, path) {
        ("GET", "/api/ops/resource-config") => {
            Some(handle_get_resource_config(config, query, extra_headers))
        }
        ("GET", "/api/ops/resource-config/history") => {
            Some(handle_get_resource_config_history(config, query, extra_headers))
        }
        ("POST", "/api/ops/resource-config/apply") => Some(handle_post_resource_config_apply(
            config,
            audit,
            identity,
            body,
            extra_headers,
        )),
        ("POST", "/api/ops/resource-config/reset") => Some(handle_post_resource_config_reset(
            config,
            audit,
            identity,
            body,
            extra_headers,
        )),
        ("POST", "/api/ops/resource-config/rollback") => Some(
            handle_post_resource_config_rollback(config, audit, identity, body, extra_headers),
        ),
        ("GET", "/api/ops/webhooks") => Some(handle_get_webhooks(config, query, extra_headers)),
        ("GET", "/api/ops/webhooks/detail") => {
            Some(handle_get_webhook_detail(config, query, extra_headers))
        }
        ("POST", "/api/ops/webhooks/retry") => Some(handle_post_webhook_retry(
            config,
            audit,
            identity,
            body,
            extra_headers,
        )),
        ("POST", "/api/ops/webhooks/cancel") => Some(handle_post_webhook_cancel(
            config,
            audit,
            identity,
            body,
            extra_headers,
        )),
        _ => None,
    }
}

fn handle_get_resource_config(
    config: &WebPanelConfig,
    query: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let upstream_path = match query.and_then(|q| parse_query_param(q, "resource")) {
        Some(res) => {
            if !is_valid_resource_name(&res) {
                return build_json_response(400, r#"{"error":"invalid resource name"}"#);
            }
            format!("/v1/ops/resource-config?resource={res}")
        }
        None => "/v1/ops/resource-config".to_owned(),
    };
    proxy_ops(config, "GET", &upstream_path, None, extra_headers)
}

fn handle_get_resource_config_history(
    config: &WebPanelConfig,
    query: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let Some(res) = query
        .and_then(|q| parse_query_param(q, "resource"))
        .filter(|s| is_valid_resource_name(s))
    else {
        return build_json_response(400, r#"{"error":"missing or invalid resource parameter"}"#);
    };
    let limit = query
        .and_then(|q| parse_query_u64(q, "limit"))
        .unwrap_or(50)
        .clamp(1, 200);
    let upstream_path = format!("/v1/ops/resource-config/history?resource={res}&limit={limit}");
    proxy_ops(config, "GET", &upstream_path, None, extra_headers)
}

fn handle_post_resource_config_apply(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let Some(res) = parse_json_str(body, "resource").filter(|s| is_valid_resource_name(s)) else {
        return build_json_response(400, r#"{"error":"missing or invalid resource name"}"#);
    };
    let Some(values_obj) = extract_json_object_field(body, "values") else {
        return build_json_response(400, r#"{"error":"missing values JSON object"}"#);
    };
    let reason = sanitize_short_text(
        parse_json_str(body, "reason").as_deref().unwrap_or(""),
        256,
        "Updated via Web Admin Panel",
    );
    let payload = format!(
        r#"{{"resource":"{}","actor":"{}","actor_role":"{}","reason":"{}","values":{}}}"#,
        escape_json_str(&res),
        escape_json_str(&identity.username),
        identity.role.as_str(),
        escape_json_str(&reason),
        values_obj,
    );
    let resp = proxy_ops(
        config,
        "POST",
        "/v1/ops/resource-config/apply",
        Some(&payload),
        extra_headers,
    );
    // Audit summary intentionally omits raw values so sensitive fields never appear in audit logs.
    audit.record_as(
        &identity.username,
        identity.role.as_str(),
        "resource_config_apply",
        &res,
        &reason,
    );
    resp
}

fn handle_post_resource_config_reset(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let Some(res) = parse_json_str(body, "resource").filter(|s| is_valid_resource_name(s)) else {
        return build_json_response(400, r#"{"error":"missing or invalid resource name"}"#);
    };
    let reason = sanitize_short_text(
        parse_json_str(body, "reason").as_deref().unwrap_or(""),
        256,
        "Reset to defaults via Web Admin Panel",
    );
    let payload = format!(
        r#"{{"resource":"{}","actor":"{}","actor_role":"{}","reason":"{}"}}"#,
        escape_json_str(&res),
        escape_json_str(&identity.username),
        identity.role.as_str(),
        escape_json_str(&reason),
    );
    let resp = proxy_ops(
        config,
        "POST",
        "/v1/ops/resource-config/reset",
        Some(&payload),
        extra_headers,
    );
    audit.record_as(
        &identity.username,
        identity.role.as_str(),
        "resource_config_reset",
        &res,
        &reason,
    );
    resp
}

fn handle_post_resource_config_rollback(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let Some(res) = parse_json_str(body, "resource").filter(|s| is_valid_resource_name(s)) else {
        return build_json_response(400, r#"{"error":"missing or invalid resource name"}"#);
    };
    let Some(revision) = parse_json_u64(body, "revision") else {
        return build_json_response(400, r#"{"error":"missing valid revision number"}"#);
    };
    let reason = sanitize_short_text(
        parse_json_str(body, "reason").as_deref().unwrap_or(""),
        256,
        &format!("Rollback to revision {revision}"),
    );
    let payload = format!(
        r#"{{"resource":"{}","revision":{},"actor":"{}","actor_role":"{}","reason":"{}"}}"#,
        escape_json_str(&res),
        revision,
        escape_json_str(&identity.username),
        identity.role.as_str(),
        escape_json_str(&reason),
    );
    let resp = proxy_ops(
        config,
        "POST",
        "/v1/ops/resource-config/rollback",
        Some(&payload),
        extra_headers,
    );
    audit.record_as(
        &identity.username,
        identity.role.as_str(),
        "resource_config_rollback",
        &res,
        &format!("revision={revision}; {reason}"),
    );
    resp
}

fn handle_get_webhooks(
    config: &WebPanelConfig,
    query: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let limit = query
        .and_then(|q| parse_query_u64(q, "limit"))
        .unwrap_or(50)
        .clamp(1, 200);
    let mut upstream_path = format!("/v1/ops/webhooks?limit={limit}");
    if let Some(status) = query.and_then(|q| parse_query_param(q, "status")) {
        let lower = status.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "pending" | "retrying" | "in_flight" | "delivered" | "dead_letter" | "expired" | "cancelled"
        ) {
            upstream_path.push_str(&format!("&status={lower}"));
        } else if lower != "all" {
            return build_json_response(400, r#"{"error":"invalid webhook status filter"}"#);
        }
    }
    proxy_ops(config, "GET", &upstream_path, None, extra_headers)
}

fn handle_get_webhook_detail(
    config: &WebPanelConfig,
    query: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let Some(id) = query
        .and_then(|q| parse_query_param(q, "id"))
        .filter(|s| is_valid_delivery_id(s))
    else {
        return build_json_response(400, r#"{"error":"missing or invalid delivery id"}"#);
    };
    let upstream_path = format!("/v1/ops/webhooks/detail?id={id}");
    proxy_ops(config, "GET", &upstream_path, None, extra_headers)
}

fn handle_post_webhook_retry(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let Some(id) = parse_json_str(body, "delivery_id").filter(|s| is_valid_delivery_id(s)) else {
        return build_json_response(400, r#"{"error":"missing or invalid delivery_id"}"#);
    };
    let ttl_part = parse_json_u64(body, "extend_ttl_secs")
        .map(|s| format!(r#","extend_ttl_secs":{}"#, s.clamp(10, 86_400)))
        .unwrap_or_default();
    let payload = format!(
        r#"{{"delivery_id":"{}","actor":"{}","actor_role":"{}"{}}}"#,
        escape_json_str(&id),
        escape_json_str(&identity.username),
        identity.role.as_str(),
        ttl_part,
    );
    let resp = proxy_ops(
        config,
        "POST",
        "/v1/ops/webhooks/retry",
        Some(&payload),
        extra_headers,
    );
    audit.record_as(
        &identity.username,
        identity.role.as_str(),
        "webhook_manual_retry",
        &id,
        "manual retry requested",
    );
    resp
}

fn handle_post_webhook_cancel(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let Some(id) = parse_json_str(body, "delivery_id").filter(|s| is_valid_delivery_id(s)) else {
        return build_json_response(400, r#"{"error":"missing or invalid delivery_id"}"#);
    };
    let payload = format!(
        r#"{{"delivery_id":"{}","actor":"{}","actor_role":"{}"}}"#,
        escape_json_str(&id),
        escape_json_str(&identity.username),
        identity.role.as_str(),
    );
    let resp = proxy_ops(
        config,
        "POST",
        "/v1/ops/webhooks/cancel",
        Some(&payload),
        extra_headers,
    );
    audit.record_as(
        &identity.username,
        identity.role.as_str(),
        "webhook_cancel",
        &id,
        "delivery cancelled",
    );
    resp
}

fn is_valid_delivery_id(id: &str) -> bool {
    (4..=64).contains(&id.len())
        && id.starts_with("whd_")
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn proxy_ops(
    config: &WebPanelConfig,
    method: &str,
    upstream_path: &str,
    body: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    match upstream_http_request_with_headers(
        &config.api_url,
        DEFAULT_API_PORT,
        method,
        upstream_path,
        Some(&config.api_token),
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

fn parse_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            let trimmed = v.trim();
            if !trimmed.is_empty() && trimmed.len() <= 128 {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn parse_query_u64(query: &str, key: &str) -> Option<u64> {
    parse_query_param(query, key).and_then(|v| v.parse::<u64>().ok())
}

fn sanitize_short_text(raw: &str, max_len: usize, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect();
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    }
}

/// Extracts a raw nested JSON object value `{...}` strictly for a **top-level** (`depth == 1`)
/// key `field_name`, ignoring any matching keys inside nested objects, arrays, or string literals.
pub fn extract_json_object_field(body: &str, field_name: &str) -> Option<String> {
    let bytes = body.as_bytes();
    let mut i = skip_json_ws(bytes, 0);
    if i >= bytes.len() || bytes[i] != b'{' {
        return None;
    }
    i += 1; // enter top-level object (depth == 1)

    loop {
        i = skip_json_ws(bytes, i);
        if i >= bytes.len() || bytes[i] == b'}' {
            return None;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        if bytes[i] != b'"' {
            return None;
        }
        let (key, next_i) = parse_json_string_at(body, i)?;
        i = skip_json_ws(bytes, next_i);
        if i >= bytes.len() || bytes[i] != b':' {
            return None;
        }
        i = skip_json_ws(bytes, i + 1);
        if i >= bytes.len() {
            return None;
        }
        let val_start = i;
        let val_end = scan_json_value_end(body, val_start)?;
        if key == field_name {
            return (bytes[val_start] == b'{').then(|| body[val_start..val_end].to_owned());
        }
        i = skip_json_ws(bytes, val_end);
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
        }
    }
}

fn skip_json_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

fn parse_json_string_at(s: &str, start: usize) -> Option<(String, usize)> {
    let mut chars = s[start..].char_indices();
    if chars.next()?.1 != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for (rel, ch) in chars {
        if escaped {
            match ch {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some((out, start + rel + 1));
        } else {
            out.push(ch);
        }
    }
    None
}

fn scan_json_value_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if start >= bytes.len() {
        return None;
    }
    match bytes[start] {
        b'"' => parse_json_string_at(s, start).map(|(_, end)| end),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut in_quotes = false;
            let mut escaped = false;
            for (rel, ch) in s[start..].char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' && in_quotes {
                    escaped = true;
                    continue;
                }
                if ch == '"' {
                    in_quotes = !in_quotes;
                    continue;
                }
                if !in_quotes {
                    if ch == '{' || ch == '[' {
                        depth += 1;
                    } else if ch == '}' || ch == ']' {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            return Some(start + rel + 1);
                        }
                    }
                }
            }
            None
        }
        _ => {
            let mut i = start;
            while i < bytes.len()
                && !matches!(bytes[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
            {
                i += 1;
            }
            (i > start).then_some(i)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_nested_values_object_cleanly() {
        let body = r#"{"resource":"americasm-economy","reason":"tune","values":{"enabled":true,"zones":["a","b"]}}"#;
        let extracted = extract_json_object_field(body, "values").expect("values object");
        assert_eq!(extracted, r#"{"enabled":true,"zones":["a","b"]}"#);
    }

    #[test]
    fn extract_json_object_field_ignores_nested_and_quoted_keys() {
        let nested = r#"{"resource":"demo","meta":{"values":{"evil":1}},"values":{"real":2}}"#;
        assert_eq!(
            extract_json_object_field(nested, "values").as_deref(),
            Some(r#"{"real":2}"#)
        );

        let quoted = r#"{"note":"\"values\":{\"fake\":1}","values":{"real":3}}"#;
        assert_eq!(
            extract_json_object_field(quoted, "values").as_deref(),
            Some(r#"{"real":3}"#)
        );

        let only_nested = r#"{"resource":"demo","meta":{"values":{"evil":1}}}"#;
        assert_eq!(extract_json_object_field(only_nested, "values"), None);
    }

    #[test]
    fn enforces_ops_rbac_roles() {
        assert_eq!(
            required_role_for_ops_route("GET", "/api/ops/resource-config"),
            Some(AdminRole::Viewer)
        );
        assert_eq!(
            required_role_for_ops_route("POST", "/api/ops/resource-config/apply"),
            Some(AdminRole::Moderator)
        );
        assert_eq!(
            required_role_for_ops_route("POST", "/api/ops/resource-config/reset"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_ops_route("POST", "/api/ops/resource-config/rollback"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_ops_route("GET", "/api/ops/webhooks"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_ops_route("GET", "/api/ops/webhooks/detail"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_ops_route("POST", "/api/ops/webhooks/retry"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_ops_route("POST", "/api/ops/webhooks/cancel"),
            Some(AdminRole::Admin)
        );
    }

    #[test]
    fn ops_features_js_satisfies_strict_csp_and_flat_design_rules() {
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
            "setAttribute(\"style\"",
            "setAttribute('style'",
            ".style.",
        ] {
            assert!(
                !OPS_FEATURES_JS.contains(forbidden),
                "OPS_FEATURES_JS must not contain forbidden pattern '{forbidden}'"
            );
        }
    }

    #[test]
    fn apply_route_injects_authoritative_identity_and_never_audits_secret_values() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = listener.local_addr().expect("addr");
        let captured = Arc::new(Mutex::new(String::new()));
        let captured_bg = Arc::clone(&captured);

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let mut expected = None;
            loop {
                let n = stream.read(&mut buf).expect("read");
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if expected.is_none()
                    && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let cl = crate::http::parse_content_length(&raw[..pos]).unwrap_or(0);
                    expected = Some(pos + 4 + cl);
                }
                if let Some(total) = expected
                    && raw.len() >= total
                {
                    break;
                }
            }
            let req = String::from_utf8_lossy(&raw).into_owned();
            *captured_bg.lock().unwrap() = req;
            let body = r#"{"ok":true,"revision":1,"restart_required":false}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Write);
        });

        let cfg = WebPanelConfig::new(format!("http://{addr}"), "test-api-token-123456");
        let mut audit = AuditBuffer::new();
        let identity = AdminIdentity {
            username: "mod_alice".to_owned(),
            role: AdminRole::Moderator,
        };
        // Even if the client tries to spoof actor/role inside the body, route MUST overwrite them
        // with the authenticated AdminIdentity and never copy sensitive values into panel audit!
        let body = r#"{"resource":"americasm-economy","actor":"owner","actor_role":"superadmin","reason":"Update key","values":{"ledger_api_key":"top-secret-999"}}"#;
        let resp = handle_ops_api(
            &cfg,
            &mut audit,
            &identity,
            "POST",
            "/api/ops/resource-config/apply",
            None,
            body,
        )
        .expect("handled");
        handle.join().expect("mock join");

        let resp_str = String::from_utf8_lossy(&resp);
        assert!(resp_str.contains("200 OK"), "resp={resp_str}");

        let forwarded = captured.lock().unwrap().clone();
        assert!(forwarded.contains(r#""actor":"mod_alice""#), "forwarded={forwarded}");
        assert!(forwarded.contains(r#""actor_role":"moderator""#), "forwarded={forwarded}");
        assert!(!forwarded.contains(r#""actor":"owner""#));

        let entries = audit.collect_filtered(None, None, 10, None, None, None);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].action, "resource_config_apply");
        assert!(!entries[0].detail.contains("top-secret-999"));
    }

    #[test]
    fn webhook_routes_reject_malformed_delivery_ids_and_status_filters() {
        let cfg = WebPanelConfig::new("http://127.0.0.1:1", "test-api-token-123456");
        let mut audit = AuditBuffer::new();
        let admin = AdminIdentity {
            username: "admin_ops".to_owned(),
            role: AdminRole::Admin,
        };

        let bad_status = handle_ops_api(
            &cfg,
            &mut audit,
            &admin,
            "GET",
            "/api/ops/webhooks",
            Some("status=../../etc"),
            "",
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&bad_status).contains("400 Bad Request"));

        let bad_id = handle_ops_api(
            &cfg,
            &mut audit,
            &admin,
            "GET",
            "/api/ops/webhooks/detail",
            Some("id=not_a_valid_id"),
            "",
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&bad_id).contains("400 Bad Request"));

        let bad_retry = handle_ops_api(
            &cfg,
            &mut audit,
            &admin,
            "POST",
            "/api/ops/webhooks/retry",
            None,
            r#"{"delivery_id":"whd_BAD_UPPER"}"#,
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&bad_retry).contains("400 Bad Request"));
    }
}

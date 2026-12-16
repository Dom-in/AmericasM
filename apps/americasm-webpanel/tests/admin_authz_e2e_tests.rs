//! End-to-end HTTP integration tests for F18 (Two-Person Admin Approval), F20 (Temporary Staff
//! Shifts), F02/F08/F16/F19 WebPanel proxy routing, strict CSP, and Flat Industrial Design #2.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use americasm_webpanel::http::parse_json_str;
use americasm_webpanel::{AdminRole, WebPanelConfig, WebPanelServer};

struct RecordedUpstream {
    method: String,
    path: String,
    body: String,
}

struct MiniUpstream {
    base_url: String,
    recorded: Arc<Mutex<Vec<RecordedUpstream>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MiniUpstream {
    fn start(expected_token: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback upstream");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let recorded_bg = Arc::clone(&recorded);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let token = expected_token.to_owned();

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // On macOS an accepted socket keeps the listener's non-blocking mode.
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 8192];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let raw = String::from_utf8_lossy(&buf[..n]);
                        let (hdrs, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                        let mut first = hdrs.lines().next().unwrap_or("").split_whitespace();
                        let method = first.next().unwrap_or("").to_owned();
                        let path = first.next().unwrap_or("").to_owned();

                        let auth_ok = hdrs.lines().any(|l| {
                            l.to_ascii_lowercase()
                                .starts_with("authorization:")
                                && l.contains(&format!("Bearer {token}"))
                        });
                        let (status, resp_body) = if !auth_ok {
                            (401, r#"{"error":"unauthorized"}"#.to_owned())
                        } else if path.starts_with("/v1/approvals")
                            || path.starts_with("/v1/temp-permissions")
                        {
                            (404, r#"{"error":"not found"}"#.to_owned())
                        } else {
                            recorded_bg.lock().unwrap().push(RecordedUpstream {
                                method: method.clone(),
                                path: path.clone(),
                                body: body.to_owned(),
                            });
                            (200, format!(r#"{{"ok":true,"upstream_path":"{path}"}}"#))
                        };
                        let resp = format!(
                            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                            resp_body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url: format!("http://{addr}"),
            recorded,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MiniUpstream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn make_panel(api_url: &str) -> WebPanelServer {
    let mut cfg = WebPanelConfig::new(api_url, "upstream-secret-token");
    cfg.bind = "127.0.0.1:0".to_owned();
    cfg.panel_token = "owner-secret-token-123456".to_owned();
    cfg.admin_accounts = vec![
        (
            "alice".to_owned(),
            AdminRole::Admin,
            "alice-secret-token-123456".to_owned(),
        ),
        (
            "bob".to_owned(),
            AdminRole::Admin,
            "bob-secret-token-123456".to_owned(),
        ),
        (
            "dana".to_owned(),
            AdminRole::Viewer,
            "dana-secret-token-123456".to_owned(),
        ),
    ];
    WebPanelServer::bind(cfg).expect("bind webpanel")
}

fn split_http(resp: &[u8]) -> (u16, String, String) {
    let text = String::from_utf8(resp.to_vec()).expect("utf8 http response");
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, head.to_owned(), body.to_owned())
}

fn extract_set_cookie_session(headers: &str) -> String {
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("set-cookie")
            && let Some(first_part) = v.trim().split(';').next()
        {
            return first_part.trim().to_owned();
        }
    }
    panic!("missing Set-Cookie header in:\n{headers}");
}

fn req_panel(
    panel: &mut WebPanelServer,
    method: &str,
    path: &str,
    auth_header: Option<&str>,
    body: &str,
) -> (u16, String, String) {
    let host = panel.local_addr().to_string();
    let auth_line = auth_header
        .map(|h| format!("{h}\r\n"))
        .unwrap_or_default();
    let ct_line = if method == "POST" {
        "Content-Type: application/json\r\n"
    } else {
        ""
    };
    let raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n{auth_line}{ct_line}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let resp = panel.dispatch_in_process(
        raw.as_bytes(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        Instant::now(),
    );
    split_http(&resp)
}

#[test]
fn f18_end_to_end_real_execution_amend_invalidation_second_session_rejection_and_no_double_exec() {
    let upstream = MiniUpstream::start("upstream-secret-token");
    let mut panel = make_panel(&upstream.base_url);
    panel.set_clock_override(Some(1_700_000_000));

    let owner_auth = "Authorization: Bearer owner-secret-token-123456";

    // Login Alice in TWO distinct browser sessions AND login Bob in his own session!
    let (st, hdr_a1, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"alice","token":"alice-secret-token-123456"}"#,
    );
    assert_eq!(st, 200);
    let alice_cookie_1 = format!("Cookie: {}", extract_set_cookie_session(&hdr_a1));

    let (st, hdr_a2, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"alice","token":"alice-secret-token-123456"}"#,
    );
    assert_eq!(st, 200);
    let alice_cookie_2 = format!("Cookie: {}", extract_set_cookie_session(&hdr_a2));
    assert_ne!(alice_cookie_1, alice_cookie_2);

    let (st, hdr_b, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"bob","token":"bob-secret-token-123456"}"#,
    );
    assert_eq!(st, 200);
    let bob_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_b));

    // 1. Owner enables F18 two-person approval policy.
    let (st, _, pol_body) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/policy",
        Some(owner_auth),
        r#"{"enabled":true,"reason":"enable dual control"}"#,
    );
    assert_eq!(st, 200, "enable policy failed: {pol_body}");

    // 2. Direct unapproved privileged mutations MUST be blocked with 409 Conflict across entry points!
    let (st, _, ban_block) = req_panel(
        &mut panel,
        "POST",
        "/api/ban",
        Some(&alice_cookie_1),
        r#"{"player_id":7,"reason":"cheating"}"#,
    );
    assert_eq!(st, 409, "direct permanent ban must be gated: {ban_block}");
    assert!(ban_block.contains(r#""requires_approval":true"#));

    let (st, _, stop_block) = req_panel(
        &mut panel,
        "POST",
        "/api/resource/stop",
        Some(&alice_cookie_1),
        r#"{"resource":"americasm-economy"}"#,
    );
    assert_eq!(st, 409, "direct resource stop must be gated: {stop_block}");

    let (st, _, adm_block) = req_panel(
        &mut panel,
        "POST",
        "/api/admins",
        Some(owner_auth),
        r#"{"username":"newmod","role":"moderator","token":"newmod-secret-token-123"}"#,
    );
    assert_eq!(st, 409, "direct admin upsert must be gated: {adm_block}");
    assert!(upstream.recorded.lock().unwrap().is_empty());

    // 3. Alice proposes permanent ban on player 7 via session 1.
    let (st, _, prop_body) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/propose",
        Some(&alice_cookie_1),
        r#"{"action":"ban_permanent","target":"player:7","reason":"initial evidence","params":{"player_id":"7","reason":"speedhack"}}"#,
    );
    assert_eq!(st, 202, "propose failed: {prop_body}");
    let prop_id = parse_json_str(&prop_body, "proposal_id").unwrap();
    let prop_hash_v1 = parse_json_str(&prop_body, "proposal_hash").unwrap();

    // 4. Same operator (Alice) in SECOND distinct browser session tries to self-approve -> 403!
    let (st, _, self_err) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/approve",
        Some(&alice_cookie_2),
        &format!(r#"{{"proposal_id":"{prop_id}","proposal_hash":"{prop_hash_v1}"}}"#),
    );
    assert_eq!(st, 403, "same operator second session must be rejected: {self_err}");

    // 5. Bob approves v1 -> Approved.
    let (st, _, app1_body) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/approve",
        Some(&bob_cookie),
        &format!(r#"{{"proposal_id":"{prop_id}","proposal_hash":"{prop_hash_v1}","note":"verified"}}"#),
    );
    assert_eq!(st, 200, "bob approve v1 failed: {app1_body}");
    assert!(app1_body.contains(r#""state":"approved""#));

    // 6. Proposal change (`POST /api/approvals/amend`) MUST cancel Bob's approval & change hash!
    let (st, _, amend_body) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/amend",
        Some(&alice_cookie_1),
        &format!(
            r#"{{"proposal_id":"{prop_id}","target":"player:99","reason":"changed target","params":{{"player_id":"99","reason":"tampered"}}}}"#
        ),
    );
    assert_eq!(st, 200, "amend failed: {amend_body}");
    assert!(amend_body.contains(r#""cleared_approvals":1"#));
    assert!(amend_body.contains(r#""state":"pending""#));
    let prop_hash_v2 = parse_json_str(&amend_body, "proposal_hash").unwrap();
    assert_ne!(prop_hash_v1, prop_hash_v2);

    // Executing with old hash OR new hash before re-approval MUST fail with 409!
    for h in [&prop_hash_v1, &prop_hash_v2] {
        let (st, _, exec_err) = req_panel(
            &mut panel,
            "POST",
            "/api/approvals/execute",
            Some(&alice_cookie_1),
            &format!(r#"{{"proposal_id":"{prop_id}","proposal_hash":"{h}"}}"#),
        );
        assert_eq!(st, 409, "amended unapproved proposal must fail: {exec_err}");
    }
    assert!(upstream.recorded.lock().unwrap().is_empty());

    // 7. Bob re-approves v2 with exact new hash -> execute runs REAL upstream POST /v1/ban ONCE!
    let (st, _, app2_body) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/approve",
        Some(&bob_cookie),
        &format!(r#"{{"proposal_id":"{prop_id}","proposal_hash":"{prop_hash_v2}","note":"rechecked"}}"#),
    );
    assert_eq!(st, 200, "bob re-approve v2 failed: {app2_body}");

    let (st, _, exec_ok) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/execute",
        Some(&alice_cookie_1),
        &format!(r#"{{"proposal_id":"{prop_id}","proposal_hash":"{prop_hash_v2}"}}"#),
    );
    assert_eq!(st, 200, "real execute failed: {exec_ok}");
    assert!(exec_ok.contains(r#""status":"executed""#));
    assert!(exec_ok.contains("upstream /v1/ban HTTP 200"));
    {
        let calls = upstream.recorded.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "POST");
        assert_eq!(calls[0].path, "/v1/ban");
        assert!(calls[0].body.contains(r#""player_id":99"#));
    }

    // 8. Replay execute -> 409 Conflict, ZERO double execution!
    let (st, _, replay_err) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/execute",
        Some(&alice_cookie_1),
        &format!(r#"{{"proposal_id":"{prop_id}","proposal_hash":"{prop_hash_v2}"}}"#),
    );
    assert_eq!(st, 409, "replay execute must be blocked: {replay_err}");
    assert_eq!(upstream.recorded.lock().unwrap().len(), 1);
}

#[test]
fn f20_end_to_end_temp_shift_utc_window_and_revocation_checked_per_operation_without_logout() {
    let upstream = MiniUpstream::start("upstream-secret-token");
    let mut panel = make_panel(&upstream.base_url);
    panel.set_clock_override(Some(1_700_000_000));

    let owner_auth = "Authorization: Bearer owner-secret-token-123456";

    // Viewer "dana" logs in ONCE — keeps the exact same cookie for the entire test (NO logout!).
    let (st, hdr_d, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"dana","token":"dana-secret-token-123456"}"#,
    );
    assert_eq!(st, 200);
    let dana_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_d));

    // 1. Before shift starts (T = 1_700_000_000): kick is forbidden (403).
    let (st, _, _) = req_panel(
        &mut panel,
        "POST",
        "/api/kick",
        Some(&dana_cookie),
        r#"{"player_id":5,"reason":"test"}"#,
    );
    assert_eq!(st, 403);

    // 2. Owner grants temporary Admin shift to dana for UTC window [1_700_000_100, 1_700_000_700).
    let (st, _, grant_body) = req_panel(
        &mut panel,
        "POST",
        "/api/temp-permissions/grant",
        Some(owner_auth),
        r#"{"grantee":"dana","kind":"role","value":"admin","starts_at_unix_secs":1700000100,"ends_at_unix_secs":1700000700,"reason":"night coverage"}"#,
    );
    assert_eq!(st, 200, "grant failed: {grant_body}");
    let grant_id = parse_json_str(&grant_body, "grant_id").unwrap();

    // Still before window start (T = 1_700_000_050): STILL 403!
    panel.set_clock_override(Some(1_700_000_050));
    let (st, _, _) = req_panel(
        &mut panel,
        "POST",
        "/api/kick",
        Some(&dana_cookie),
        r#"{"player_id":5,"reason":"too early"}"#,
    );
    assert_eq!(st, 403);

    // 3. Inside UTC window (T = 1_700_000_200), SAME session cookie WITHOUT logout!
    panel.set_clock_override(Some(1_700_000_200));
    let (st, _, sess_body) = req_panel(&mut panel, "GET", "/api/session", Some(&dana_cookie), "");
    assert_eq!(st, 200);
    assert!(sess_body.contains(r#""role":"admin""#), "{sess_body}");
    assert!(sess_body.contains(r#""permanent_role":"viewer""#), "{sess_body}");
    assert!(sess_body.contains(r#""temporary_elevated":true"#), "{sess_body}");

    let (st, _, _) = req_panel(
        &mut panel,
        "POST",
        "/api/kick",
        Some(&dana_cookie),
        r#"{"player_id":5,"reason":"in shift"}"#,
    );
    assert_eq!(st, 200);
    assert_eq!(upstream.recorded.lock().unwrap().len(), 1);

    // Anti-privilege-escalation: temporary Admin MUST NEVER access permanent-only governance routes!
    let (st, _, gov_err) = req_panel(
        &mut panel,
        "POST",
        "/api/temp-permissions/grant",
        Some(&dana_cookie),
        r#"{"grantee":"bob","kind":"role","value":"admin","starts_at_unix_secs":1700000200,"ends_at_unix_secs":1700000500,"reason":"laundering"}"#,
    );
    assert_eq!(st, 403, "temp admin must not grant temp perms: {gov_err}");

    let (st, _, adm_err) = req_panel(
        &mut panel,
        "POST",
        "/api/admins",
        Some(&dana_cookie),
        r#"{"username":"rogue","role":"admin","token":"rogue-token-123456"}"#,
    );
    assert_eq!(st, 403, "temp admin must not manage permanent admins: {adm_err}");

    // 4. Past UTC window end (T = 1_700_000_700), SAME session cookie WITHOUT logout -> immediate 403!
    panel.set_clock_override(Some(1_700_000_700));
    let (st, _, _) = req_panel(
        &mut panel,
        "POST",
        "/api/kick",
        Some(&dana_cookie),
        r#"{"player_id":5,"reason":"expired"}"#,
    );
    assert_eq!(st, 403);
    let (st, _, sess_after) = req_panel(&mut panel, "GET", "/api/session", Some(&dana_cookie), "");
    assert_eq!(st, 200);
    assert!(sess_after.contains(r#""role":"viewer""#), "{sess_after}");
    assert!(sess_after.contains(r#""temporary_elevated":false"#), "{sess_after}");

    // 5. Mid-shift revocation takes effect on the very next request without logout!
    panel.set_clock_override(Some(1_700_000_250));
    let (st, _, _) = req_panel(
        &mut panel,
        "POST",
        "/api/kick",
        Some(&dana_cookie),
        r#"{"player_id":5,"reason":"before revoke"}"#,
    );
    assert_eq!(st, 200);

    let (st, _, rev_body) = req_panel(
        &mut panel,
        "POST",
        "/api/temp-permissions/revoke",
        Some(owner_auth),
        &format!(r#"{{"grant_id":"{grant_id}","reason":"shift ended early"}}"#),
    );
    assert_eq!(st, 200, "revoke failed: {rev_body}");

    let (st, _, _) = req_panel(
        &mut panel,
        "POST",
        "/api/kick",
        Some(&dana_cookie),
        r#"{"player_id":5,"reason":"after revoke"}"#,
    );
    assert_eq!(st, 403);
}

#[test]
fn webpanel_serves_all_feature_scripts_with_strict_csp_and_flat_design_compliance() {
    let upstream = MiniUpstream::start("upstream-secret-token");
    let mut panel = make_panel(&upstream.base_url);

    let (st, hdrs, html) = req_panel(&mut panel, "GET", "/", None, "");
    assert_eq!(st, 200);
    assert!(hdrs.contains("Content-Security-Policy: default-src 'self'"));
    for script in [
        "/whitelist_apps.js",
        "/server_rules.js",
        "/ops_features.js",
        "/authz_features.js",
    ] {
        assert!(
            html.contains(&format!(r#"<script src="{script}"></script>"#)),
            "index.html must load {script}"
        );
        let (js_st, js_hdrs, js_body) = req_panel(&mut panel, "GET", script, None, "");
        assert_eq!(js_st, 200, "GET {script} failed");
        assert!(js_hdrs.contains("Content-Security-Policy: default-src 'self'"));
        let code_lines: String = js_body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//") && !l.trim_start().starts_with('*'))
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "eval(",
            "new Function",
            "linear-gradient",
            "radial-gradient",
            "box-shadow",
        ] {
            assert!(
                !code_lines.contains(forbidden),
                "{script} must not contain forbidden pattern '{forbidden}'"
            );
        }
    }
}

#[test]
fn webpanel_proxies_f18_and_f20_to_authoritative_upstream_with_actor_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind authoritative upstream mock");
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_headers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = Arc::clone(&seen_headers);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);

    let bg = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // On macOS an accepted socket keeps the listener's non-blocking mode.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]);
                    let (hdrs, _body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                    let mut first = hdrs.lines().next().unwrap_or("").split_whitespace();
                    let method = first.next().unwrap_or("").to_owned();
                    let path = first.next().unwrap_or("").to_owned();
                    seen_bg
                        .lock()
                        .unwrap()
                        .push((method.clone(), path.clone(), hdrs.to_owned()));

                    let (status, resp_body) = match (method.as_str(), path.as_str()) {
                        ("POST", "/v1/temp-permissions/check") => (
                            200,
                            r#"{"subject":"dana","permanent_role":1,"effective_role":2,"effective_role_name":"moderator","role_allowed":true,"permission_allowed":false,"allowed":true,"temporary_elevated":true}"#
                                .to_owned(),
                        ),
                        ("GET", "/v1/approvals/policy") => (
                            200,
                            r#"{"enabled":true,"required_actions":["ban_permanent"],"enforced_interfaces":["webpanel"]}"#
                                .to_owned(),
                        ),
                        ("POST", "/v1/approvals/propose") => (
                            202,
                            r#"{"ok":true,"status":"pending_approval","proposal_id":"apr_srv_001","proposal_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#
                                .to_owned(),
                        ),
                        ("POST", "/v1/kick") => (200, r#"{"ok":true,"kicked":true}"#.to_owned()),
                        _ => (404, r#"{"error":"not found"}"#.to_owned()),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let mut panel = make_panel(&format!("http://{addr}"));
    // Viewer "dana" logs in and hits POST /api/kick: authoritative server /v1/temp-permissions/check
    // elevates dana to moderator (WITHOUT any grant stored locally in WebPanel!).
    let (st, hdr_d, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"dana","token":"dana-secret-token-123456"}"#,
    );
    assert_eq!(st, 200);
    let dana_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_d));

    let (st, _, kick_body) = req_panel(
        &mut panel,
        "POST",
        "/api/kick",
        Some(&dana_cookie),
        r#"{"player_id":12,"reason":"shift test","proposal_id":"apr_srv_001"}"#,
    );
    assert_eq!(st, 200, "authoritative upstream shift elevation failed: {kick_body}");

    // Forged proposal_id on direct POST /api/ban MUST STILL return 409 when upstream policy requires ban_permanent!
    let (st, _, ban_body) = req_panel(
        &mut panel,
        "POST",
        "/api/ban",
        Some(&dana_cookie),
        r#"{"player_id":12,"reason":"forged bypass","proposal_id":"forged-id"}"#,
    );
    assert_eq!(
        st, 409,
        "forged proposal_id must not bypass WebPanel dual-approval gate: {ban_body}"
    );

    // Propose via WebPanel proxies straight to authoritative server /v1/approvals/propose!
    let (st, _, prop_body) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/propose",
        Some(&dana_cookie),
        r#"{"action":"ban_permanent","target":"player:7","reason":"test"}"#,
    );
    assert_eq!(st, 202, "authoritative propose proxy failed: {prop_body}");
    assert!(prop_body.contains("apr_srv_001"));

    stop.store(true, Ordering::Relaxed);
    let _ = bg.join();

    let calls = seen_headers.lock().unwrap();
    let kick_call = calls
        .iter()
        .find(|(m, p, _)| m == "POST" && p == "/v1/kick")
        .expect("expected POST /v1/kick upstream call");
    assert!(kick_call.2.contains("X-AmericasM-Actor: dana"));
    assert!(kick_call.2.contains("X-AmericasM-Permanent-Role: viewer"));
    assert!(kick_call.2.contains("X-AmericasM-Actor-Role: moderator"));
    assert!(kick_call.2.contains("X-AmericasM-Required-Role: moderator"));
    assert!(kick_call.2.contains("X-AmericasM-Interface: webpanel"));
    assert!(kick_call.2.contains("X-AmericasM-Session: "));
    assert!(kick_call.2.contains("X-AmericasM-Proposal-Id: apr_srv_001"));
    // Raw cookie token must NEVER be leaked in X-AmericasM-Session!
    assert!(!kick_call.2.contains("cta_session="));
}

#[test]
fn sec_high_05_06_07_08_and_low_03_webpanel_hardening_e2e() {
    let seen_headers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let fail_policy = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let seen_bg = Arc::clone(&seen_headers);
    let fail_pol_bg = Arc::clone(&fail_policy);

    let bg = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // On macOS an accepted socket keeps the listener's non-blocking mode.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let (hdrs, _) = req.split_once("\r\n\r\n").unwrap_or((&req, ""));
                    let mut parts = hdrs.lines().next().unwrap_or("").split_whitespace();
                    let method = parts.next().unwrap_or("").to_owned();
                    let path = parts.next().unwrap_or("").to_owned();
                    seen_bg
                        .lock()
                        .unwrap()
                        .push((method.clone(), path.clone(), hdrs.to_owned()));

                    let (status, resp_body) = match (method.as_str(), path.as_str()) {
                        ("GET", "/v1/approvals/policy") => {
                            if fail_pol_bg.load(Ordering::Relaxed) {
                                (503, r#"{"error":"upstream overloaded"}"#.to_owned())
                            } else {
                                (404, r#"{"error":"not found"}"#.to_owned())
                            }
                        }
                        ("POST", "/v1/approvals/propose")
                        | ("POST", "/v1/approvals/approve")
                        | ("POST", "/v1/approvals/execute")
                        | ("GET", "/v1/approvals")
                        | ("POST", "/v1/approvals/policy")
                        | ("POST", "/v1/temp-permissions/check") => {
                            (404, r#"{"error":"not found"}"#.to_owned())
                        }
                        _ => (200, r#"{"ok":true}"#.to_owned()),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let mut cfg = WebPanelConfig::new(format!("http://{addr}"), "upstream-secret-token");
    cfg.bind = "127.0.0.1:0".to_owned();
    cfg.admin_accounts = vec![
        ("owner2".to_owned(), AdminRole::Superadmin, "owner2-secret-token-123456".to_owned()),
        ("alice".to_owned(), AdminRole::Admin, "alice-secret-token-123456".to_owned()),
        ("bob".to_owned(), AdminRole::Admin, "bob-secret-token-123456".to_owned()),
        ("mod1".to_owned(), AdminRole::Moderator, "mod1-secret-token-123456".to_owned()),
    ];
    let mut panel = WebPanelServer::bind(cfg).unwrap();
    panel.set_clock_override(Some(1_700_000_000));

    // SEC-LOW-03: Login with X-Forwarded-Proto: https MUST set `; Secure` on Set-Cookie!
    let host = panel.local_addr().to_string();
    let https_login_body = r#"{"username":"owner","token":"upstream-secret-token"}"#;
    let raw_https_login = format!(
        "POST /api/login HTTP/1.1\r\nHost: {host}\r\nX-Forwarded-Proto: https\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{https_login_body}",
        https_login_body.len()
    );
    let resp_https = String::from_utf8(panel.dispatch_in_process(
        raw_https_login.as_bytes(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        Instant::now(),
    ))
    .unwrap();
    assert!(
        resp_https.contains("; Secure"),
        "SEC-LOW-03: HTTPS proxied login must set Secure cookie attribute: {resp_https}"
    );
    let owner_cookie = format!("Cookie: {}", extract_set_cookie_session(&resp_https));

    // Login alice, owner2, mod1 over plain loopback HTTP (must NOT set `; Secure`).
    let (_, hdr_a, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"alice","token":"alice-secret-token-123456"}"#,
    );
    assert!(!hdr_a.contains("; Secure"), "plain HTTP loopback must not force Secure cookie");
    let alice_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_a));

    let (_, hdr_o2, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"owner2","token":"owner2-secret-token-123456"}"#,
    );
    let owner2_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_o2));

    let (_, hdr_m, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"mod1","token":"mod1-secret-token-123456"}"#,
    );
    let mod_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_m));

    // SEC-HIGH-07: Feature routes & /api/announce & /api/world MUST forward X-AmericasM-* headers (incl. Cred-Fp on cookie sessions)!
    let _ = req_panel(
        &mut panel,
        "POST",
        "/api/announce",
        Some(&alice_cookie),
        r#"{"message":"hello"}"#,
    );
    let _ = req_panel(
        &mut panel,
        "POST",
        "/api/whitelist/applications/config",
        Some(&alice_cookie),
        r#"{"enabled":true}"#,
    );
    let _ = req_panel(
        &mut panel,
        "POST",
        "/api/rules/config",
        Some(&alice_cookie),
        r#"{"enabled":true}"#,
    );
    let _ = req_panel(
        &mut panel,
        "POST",
        "/api/ops/resource-config/apply",
        Some(&alice_cookie),
        r#"{"resource":"americasm-economy","values":{"starting_cash":500}}"#,
    );

    // Enable F18 dual control locally.
    let (st, _, b) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/policy",
        Some(&owner_cookie),
        r#"{"enabled":true,"reason":"hardening"}"#,
    );
    assert_eq!(st, 200, "enable policy failed: {b}");

    // SEC-HIGH-05: Tier-3 Admin MUST NOT be able to propose `console_command`!
    let (st, _, b) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/propose",
        Some(&alice_cookie),
        r#"{"action":"console_command","target":"server","reason":"escalate","params":{"command":"add_ace x y allow"}}"#,
    );
    assert_eq!(st, 403, "SEC-HIGH-05: Admin must NOT propose console_command: {b}");

    // SEC-HIGH-06: Long ban (minutes=525600) and whitelist review accept MUST be gated with 409!
    let (st, _, b) = req_panel(
        &mut panel,
        "POST",
        "/api/ban",
        Some(&alice_cookie),
        r#"{"player_id":9,"reason":"1y","minutes":525600}"#,
    );
    assert_eq!(st, 409, "SEC-HIGH-06: 1-year ban must be gated on WebPanel: {b}");

    let (st, _, b) = req_panel(
        &mut panel,
        "POST",
        "/api/whitelist/applications/review",
        Some(&alice_cookie),
        r#"{"application_id":"app_1","decision":"accept","note":"ok"}"#,
    );
    assert_eq!(st, 409, "SEC-HIGH-06: whitelist review accept must be gated on WebPanel: {b}");

    // SEC-HIGH-08: Propose ModifyAdminAccount with plaintext token -> Moderator MUST NOT see plaintext token in GET /api/approvals,
    // AND second Superadmin approval + execute MUST actually create the account!
    let secret_new_tok = "brand-new-admin-secret-token-xyz-987654";
    let (st, _, prop_b) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/propose",
        Some(&owner_cookie),
        &format!(
            r#"{{"action":"modify_admin_account","target":"charlie","reason":"new staff","params":{{"op":"upsert","username":"charlie","role":"admin","token":"{secret_new_tok}"}}}}"#
        ),
    );
    assert_eq!(st, 202, "SEC-HIGH-08: propose modify_admin_account failed: {prop_b}");
    assert!(!prop_b.contains(secret_new_tok), "SEC-HIGH-08: propose response leaked plaintext token: {prop_b}");

    let (st, _, list_b) = req_panel(&mut panel, "GET", "/api/approvals", Some(&mod_cookie), "");
    assert_eq!(st, 200);
    assert!(
        !list_b.contains(secret_new_tok),
        "SEC-HIGH-08: Moderator saw plaintext admin token in GET /api/approvals: {list_b}"
    );

    let extract_str = |json: &str, key: &str| -> String {
        let pat = format!(r#""{key}":""#);
        let idx = json.find(&pat).unwrap() + pat.len();
        json[idx..].split('"').next().unwrap().to_owned()
    };
    let prop_id = extract_str(&prop_b, "proposal_id");
    let prop_hash = extract_str(&prop_b, "proposal_hash");
    let (st, _, app_b) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/approve",
        Some(&owner2_cookie),
        &format!(r#"{{"proposal_id":"{prop_id}","proposal_hash":"{prop_hash}","note":"approved"}}"#),
    );
    assert_eq!(st, 200, "owner2 approve failed: {app_b}");

    let (st, _, exec_b) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/execute",
        Some(&owner_cookie),
        &format!(r#"{{"proposal_id":"{prop_id}","proposal_hash":"{prop_hash}"}}"#),
    );
    assert_eq!(st, 200, "SEC-HIGH-08: approved modify_admin_account execute failed: {exec_b}");
    assert!(!exec_b.contains(secret_new_tok), "SEC-HIGH-08: execute response leaked plaintext token: {exec_b}");

    // Verify charlie can now actually log in with `secret_new_tok`!
    let (st, _, login_c) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        &format!(r#"{{"username":"charlie","token":"{secret_new_tok}"}}"#),
    );
    assert_eq!(st, 200, "SEC-HIGH-08: newly created admin charlie must log in cleanly: {login_c}");

    // SEC-HIGH-06: Upstream 503 / failure on `/v1/approvals/policy` MUST FAIL CLOSED on local `POST /api/admins`!
    fail_policy.store(true, Ordering::Relaxed);
    let (st, _, fail_b) = req_panel(
        &mut panel,
        "POST",
        "/api/admins",
        Some(&owner_cookie),
        r#"{"username":"sneaky","role":"superadmin","token":"sneaky-token-1234567890"}"#,
    );
    assert!(
        st == 409 || st == 503,
        "SEC-HIGH-06: upstream policy outage must FAIL CLOSED on /api/admins (got {st}): {fail_b}"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = bg.join();

    // Verify SEC-HIGH-07 forwarded headers on ALL checked routes!
    let calls = seen_headers.lock().unwrap();
    for expected_path in [
        "/v1/announce",
        "/v1/whitelist/applications/config",
        "/v1/rules/config",
        "/v1/ops/resource-config/apply",
    ] {
        let hit = calls
            .iter()
            .find(|(m, p, _)| m == "POST" && p == expected_path)
            .unwrap_or_else(|| panic!("missing upstream POST {expected_path}"));
        assert!(
            hit.2.contains("X-AmericasM-Actor: alice"),
            "SEC-HIGH-07: missing X-AmericasM-Actor on {expected_path}: {}",
            hit.2
        );
        assert!(
            hit.2.contains("X-AmericasM-Interface: webpanel"),
            "SEC-HIGH-07: missing X-AmericasM-Interface on {expected_path}: {}",
            hit.2
        );
        assert!(
            hit.2.contains("X-AmericasM-Cred-Fp: "),
            "SEC-HIGH-07: missing X-AmericasM-Cred-Fp on cookie session for {expected_path}: {}",
            hit.2
        );
    }
}

#[test]
fn sec_authz_r2_01_and_02_webpanel_delegation_header_and_console_temp_block() {
    let seen: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let seen_bg = Arc::clone(&seen);

    let bg = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // On macOS an accepted socket keeps the listener's non-blocking mode.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let (hdrs, _) = req.split_once("\r\n\r\n").unwrap_or((&req, ""));
                    let mut parts = hdrs.lines().next().unwrap_or("").split_whitespace();
                    let method = parts.next().unwrap_or("").to_owned();
                    let path = parts.next().unwrap_or("").to_owned();
                    seen_bg
                        .lock()
                        .unwrap()
                        .push((method.clone(), path.clone(), hdrs.to_owned()));
                    let (st, body) = match (method.as_str(), path.as_str()) {
                        ("POST", "/v1/approvals/propose") => (
                            202,
                            r#"{"ok":true,"status":"pending_approval","proposal_id":"apr_1","proposal_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
                        ),
                        ("POST", "/v1/approvals/approve") => (200, r#"{"ok":true}"#),
                        ("GET", "/v1/approvals/policy") => (200, r#"{"enabled":false}"#),
                        _ => (404, r#"{"error":"not found"}"#),
                    };
                    let resp = format!(
                        "HTTP/1.1 {st} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let mut cfg = WebPanelConfig::new(format!("http://{addr}"), "upstream-secret-token")
        .with_delegation_token("shared-del-secret-2026");
    cfg.bind = "127.0.0.1:0".to_owned();
    cfg.admin_accounts = vec![
        ("alice".to_owned(), AdminRole::Admin, "alice-secret-token-123456".to_owned()),
        ("bob".to_owned(), AdminRole::Admin, "bob-secret-token-123456".to_owned()),
        ("dana".to_owned(), AdminRole::Viewer, "dana-secret-token-123456".to_owned()),
    ];
    let mut panel = WebPanelServer::bind(cfg).unwrap();
    panel.set_clock_override(Some(1_700_000_200));

    let (_, hdr_a, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"alice","token":"alice-secret-token-123456"}"#,
    );
    let alice_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_a));

    let (_, hdr_b, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"bob","token":"bob-secret-token-123456"}"#,
    );
    let bob_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_b));

    let (_, hdr_d, _) = req_panel(
        &mut panel,
        "POST",
        "/api/login",
        None,
        r#"{"username":"dana","token":"dana-secret-token-123456"}"#,
    );
    let dana_cookie = format!("Cookie: {}", extract_set_cookie_session(&hdr_d));

    // SEC-AUTHZ-R2-01: Both Alice and Bob forward X-AmericasM-Delegation-Token & distinct X-AmericasM-Cred-Fp!
    let (st, _, _) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/propose",
        Some(&alice_cookie),
        r#"{"action":"ban_permanent","target":"player:7","reason":"test"}"#,
    );
    assert_eq!(st, 202);
    let (st, _, _) = req_panel(
        &mut panel,
        "POST",
        "/api/approvals/approve",
        Some(&bob_cookie),
        r#"{"proposal_id":"apr_1"}"#,
    );
    assert_eq!(st, 200);

    // SEC-AUTHZ-R2-02: Permanent Admin MUST NOT grant temporary `command.console` or `console`,
    // and `POST /api/console` MUST remain permanent-only Superadmin!
    let (st, _, grant_err) = req_panel(
        &mut panel,
        "POST",
        "/api/temp-permissions/grant",
        Some(&alice_cookie),
        r#"{"grantee":"dana","kind":"perm","value":"command.console","starts_at_unix_secs":1700000100,"ends_at_unix_secs":1700000700,"reason":"escalate"}"#,
    );
    assert_eq!(st, 403, "SEC-AUTHZ-R2-02: Admin must not grant temp command.console: {grant_err}");

    let (st, _, con_err) = req_panel(
        &mut panel,
        "POST",
        "/api/console",
        Some(&dana_cookie),
        r#"{"command":"status"}"#,
    );
    assert_eq!(st, 403, "SEC-AUTHZ-R2-02: non-Superadmin must never execute /api/console: {con_err}");

    stop.store(true, Ordering::Relaxed);
    let _ = bg.join();

    let calls = seen.lock().unwrap();
    let prop_hdrs = &calls
        .iter()
        .find(|(m, p, _)| m == "POST" && p == "/v1/approvals/propose")
        .unwrap()
        .2;
    let app_hdrs = &calls
        .iter()
        .find(|(m, p, _)| m == "POST" && p == "/v1/approvals/approve")
        .unwrap()
        .2;
    assert!(prop_hdrs.contains("X-AmericasM-Delegation-Token: shared-del-secret-2026"));
    assert!(app_hdrs.contains("X-AmericasM-Delegation-Token: shared-del-secret-2026"));
    let fp_of = |h: &str| {
        h.lines()
            .find(|l| l.starts_with("X-AmericasM-Cred-Fp: "))
            .unwrap()
            .to_owned()
    };
    assert_ne!(fp_of(prop_hdrs), fp_of(app_hdrs));
}

fn login_from(panel: &mut WebPanelServer, peer: IpAddr, client_header: Option<&str>, token: &str) -> u16 {
    let host = panel.local_addr().to_string();
    let extra = client_header.map(|h| format!("{h}\r\n")).unwrap_or_default();
    let body = format!(r#"{{"token":"{token}"}}"#);
    let raw = format!(
        "POST /api/login HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    split_http(&panel.dispatch_in_process(raw.as_bytes(), peer, Instant::now())).0
}

#[test]
fn wrong_tokens_through_a_trusted_proxy_lock_out_only_that_client() {
    let proxy = IpAddr::V4(Ipv4Addr::new(172, 18, 0, 2));
    let mut cfg = WebPanelConfig::new("http://127.0.0.1:9", "upstream-secret-token");
    cfg.bind = "127.0.0.1:0".to_owned();
    cfg.panel_token = "owner-secret-token-123456".to_owned();
    cfg.trusted_proxies = americasm_webpanel::parse_trusted_proxies("172.16.0.0/12, ::1");
    let mut panel = WebPanelServer::bind(cfg).expect("bind webpanel");

    let attacker = Some("X-AmericasM-Client-IP: 203.0.113.9");
    let statuses: Vec<u16> = (0..8).map(|_| login_from(&mut panel, proxy, attacker, "wrong")).collect();
    assert_eq!(statuses.last(), Some(&429), "{statuses:?}");
    // The attacker can't pick another address with a header of their own: the proxy sets it.
    // The real admin behind the same proxy still gets in.
    let admin = Some("X-AmericasM-Client-IP: 198.51.100.7");
    assert_eq!(login_from(&mut panel, proxy, admin, "owner-secret-token-123456"), 200);
    // Without the header, the last X-Forwarded-For entry is used.
    let xff = Some("X-Forwarded-For: 203.0.113.9, 198.51.100.8");
    assert_eq!(login_from(&mut panel, proxy, xff, "owner-secret-token-123456"), 200);

    // A peer that is not a trusted proxy can't choose its address with the header.
    let stranger = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 50));
    let spoof: Vec<u16> = (0..8)
        .map(|i| {
            let h = format!("X-AmericasM-Client-IP: 203.0.113.{}", 100 + i);
            login_from(&mut panel, stranger, Some(&h), "wrong")
        })
        .collect();
    assert_eq!(spoof.last(), Some(&429), "{spoof:?}");
}

#[test]
fn trusted_proxy_list_parses_ips_and_cidrs() {
    let list = americasm_webpanel::parse_trusted_proxies("172.16.0.0/12, ::1, bad, 10.0.0.1/40, 192.0.2.7");
    assert_eq!(list.len(), 3);
    let peer = IpAddr::V4(Ipv4Addr::new(172, 31, 255, 1));
    let raw = b"GET / HTTP/1.1\r\nX-AmericasM-Client-IP: 203.0.113.5\r\n\r\n";
    assert_eq!(
        americasm_webpanel::resolve_client_ip(peer, raw, &list),
        "203.0.113.5".parse::<IpAddr>().unwrap()
    );
    let outside = IpAddr::V4(Ipv4Addr::new(172, 32, 0, 1));
    assert_eq!(americasm_webpanel::resolve_client_ip(outside, raw, &list), outside);
    let mapped: IpAddr = "::ffff:192.0.2.7".parse().unwrap();
    assert_eq!(
        americasm_webpanel::resolve_client_ip(mapped, raw, &list),
        "203.0.113.5".parse::<IpAddr>().unwrap()
    );
}

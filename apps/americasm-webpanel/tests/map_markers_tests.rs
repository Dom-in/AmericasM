use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use americasm_resources::ResourceCatalog;
use americasm_script_lua::LuaScriptRuntime;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_scripting::{
    InMemoryHostApi, ScriptEvent, ScriptRuntime, ScriptSide, ScriptValue,
};
use americasm_webpanel::http::{STRICT_CSP_HEADER, escape_json_str, raw_http_request};
use americasm_webpanel::map_markers_routes::MAP_MARKERS_JS;
use americasm_webpanel::{AdminRole, INDEX_HTML, STYLE_CSS, WebPanelConfig, WebPanelServer};

struct PanelHarness {
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl PanelHarness {
    fn start(mut cfg: WebPanelConfig) -> Self {
        cfg.bind = "127.0.0.1:0".to_owned();
        let mut server = WebPanelServer::bind(cfg).expect("bind webpanel");
        let addr = server.local_addr();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                server.poll(Instant::now());
                thread::sleep(Duration::from_millis(2));
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for PanelHarness {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct MockUpstream {
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockUpstream {
    fn start<F>(mut handler: F) -> Self
    where
        F: FnMut(&str, &str, &str, &str) -> (u16, String) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
        listener.set_nonblocking(true).expect("nonblocking mock");
        let addr = listener.local_addr().expect("mock addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        let mut hdr_end = None;
                        let mut content_len = 0usize;
                        loop {
                            match stream.read(&mut tmp) {
                                Ok(0) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&tmp[..n]);
                                    if hdr_end.is_none()
                                        && let Some(pos) =
                                            buf.windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        hdr_end = Some(pos + 4);
                                        let h = String::from_utf8_lossy(&buf[..pos]);
                                        for line in h.lines().skip(1) {
                                            if let Some((k, v)) = line.split_once(':')
                                                && k.trim().eq_ignore_ascii_case("content-length")
                                            {
                                                content_len = v.trim().parse().unwrap_or(0);
                                            }
                                        }
                                    }
                                    if let Some(end) = hdr_end
                                        && buf.len() >= end + content_len
                                    {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        if let Some(end) = hdr_end {
                            let headers = String::from_utf8_lossy(&buf[..end - 4]).into_owned();
                            let body = String::from_utf8_lossy(&buf[end..]).into_owned();
                            let first = headers.lines().next().unwrap_or("");
                            let mut p = first.split_whitespace();
                            let method = p.next().unwrap_or("");
                            let path = p.next().unwrap_or("");
                            let (status, resp_body) = handler(method, path, &headers, &body);
                            let resp = format!(
                                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                                resp_body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MockUpstream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn repo_resources_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("resources")
}

fn load_map_markers_runtime() -> (InMemoryHostApi, LuaScriptRuntime) {
    let host = InMemoryHostApi::new();
    let mut catalog = ResourceCatalog::new(repo_resources_dir());
    let (_, errors) = catalog.refresh();
    assert!(errors.is_empty(), "resource parse errors: {errors:?}");

    let cfg = LuaSandboxConfig {
        hard_budget_us: 200_000,
        ..LuaSandboxConfig::default()
    };
    let mut rt = LuaScriptRuntime::new(ScriptSide::Server, cfg);
    let bundles = catalog
        .start_with_deps("americasm-map-markers")
        .expect("start americasm-map-markers with deps");
    for bundle in bundles {
        host.register_resource_capabilities(
            bundle.name(),
            bundle.manifest.resource.api_version,
            bundle.manifest.capabilities,
        );
        rt.load_resource(&bundle, &host)
            .unwrap_or_else(|e| panic!("failed to load '{}': {e}", bundle.name()));
        rt.dispatch_event(
            &ScriptEvent {
                name: "onResourceStart".to_owned(),
                source: None,
                args: vec![ScriptValue::Str(bundle.name().to_owned())],
            },
            &host,
        )
        .unwrap_or_else(|e| panic!("onResourceStart failed for '{}': {e}", bundle.name()));
    }
    (host, rt)
}

fn lua_last_error(rt: &mut LuaScriptRuntime, host: &InMemoryHostApi) -> String {
    match rt.call_export("americasm-map-markers", "getLastError", vec![], host) {
        Ok(ScriptValue::Str(s)) => s,
        _ => "unknown marker error".to_owned(),
    }
}

#[test]
fn unauthenticated_and_non_admin_requests_refused() {
    let upstream_marker_hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&upstream_marker_hits);
    let upstream = MockUpstream::start(move |_m, path, _h, _b| {
        if path.starts_with("/v1/ops/map-markers") {
            hits_bg.fetch_add(1, Ordering::SeqCst);
        }
        (404, r#"{"error":"not found"}"#.to_owned())
    });

    let cfg = WebPanelConfig::new(format!("http://{}", upstream.addr), "owner-secret-token-1234")
        .with_admin_account("viewer_u", AdminRole::Viewer, "viewer-secret-token-1234")
        .with_admin_account("mod_u", AdminRole::Moderator, "mod-secret-token-1234")
        .with_admin_account("admin_u", AdminRole::Admin, "admin-secret-token-1234");
    let panel = PanelHarness::start(cfg);

    let cases = [
        ("GET", "/api/ops/map-markers", None),
        (
            "POST",
            "/api/ops/map-markers/add",
            Some(r#"{"label":"Depot","coords":{"x":1,"y":2,"z":3}}"#),
        ),
        (
            "POST",
            "/api/ops/map-markers/update",
            Some(r#"{"id":"rt_depot_1","partial":{"label":"Updated"}}"#),
        ),
        (
            "POST",
            "/api/ops/map-markers/remove",
            Some(r#"{"id":"rt_depot_1"}"#),
        ),
    ];

    for (method, path, body) in cases {
        // 1. Unauthenticated -> 401
        let (st, _, _) = raw_http_request(panel.addr, method, path, &[], body).expect("unauth");
        assert_eq!(st, 401, "{method} {path} must reject unauthenticated with 401");

        // 2. Viewer -> 403
        let (st, _, _) = raw_http_request(
            panel.addr,
            method,
            path,
            &[("Authorization", "Bearer viewer-secret-token-1234")],
            body,
        )
        .expect("viewer");
        assert_eq!(st, 403, "{method} {path} must reject Viewer with 403");

        // 3. Moderator -> 403
        let (st, _, _) = raw_http_request(
            panel.addr,
            method,
            path,
            &[("Authorization", "Bearer mod-secret-token-1234")],
            body,
        )
        .expect("mod");
        assert_eq!(st, 403, "{method} {path} must reject Moderator with 403");
    }

    assert_eq!(
        upstream_marker_hits.load(Ordering::SeqCst),
        0,
        "refused requests must never reach upstream map-markers endpoints"
    );
}

#[test]
fn add_edit_delete_round_trip_reaches_resource_exports_and_writes_audit() {
    let export_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_actors = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls_bg = Arc::clone(&export_calls);
    let actors_bg = Arc::clone(&captured_actors);

    let (host, rt) = load_map_markers_runtime();
    let runtime = Arc::new(Mutex::new((host, rt)));
    let rt_bg = Arc::clone(&runtime);

    let upstream = MockUpstream::start(move |method, path, _hdrs, body| {
        let mut guard = rt_bg.lock().unwrap();
        let (ref host, ref mut rt) = *guard;

        if method == "GET" && path == "/v1/ops/map-markers" {
            calls_bg.lock().unwrap().push("getMarkers".to_owned());
            let val = rt
                .call_export("americasm-map-markers", "getMarkers", vec![], host)
                .expect("getMarkers export");
            let json = val.to_json().expect("serialize markers");
            return (200, format!(r#"{{"markers":{json}}}"#));
        }

        if method == "POST" && path == "/v1/ops/map-markers/add" {
            calls_bg.lock().unwrap().push("addMarker".to_owned());
            let parsed = ScriptValue::from_json(body).expect("valid add json");
            let ScriptValue::Map(root) = parsed else {
                return (400, r#"{"error":"invalid json object"}"#.to_owned());
            };
            if let Some(ScriptValue::Str(actor)) = root.get("actor") {
                actors_bg.lock().unwrap().push(actor.clone());
            }
            let marker = root.get("marker").cloned().unwrap_or(ScriptValue::Null);
            let res = rt
                .call_export("americasm-map-markers", "addMarker", vec![marker], host)
                .expect("addMarker export");
            return match res {
                ScriptValue::Str(id) => (
                    200,
                    format!(r#"{{"ok":true,"id":"{}"}}"#, escape_json_str(&id)),
                ),
                _ => {
                    let err = lua_last_error(rt, host);
                    (400, format!(r#"{{"error":"{}"}}"#, escape_json_str(&err)))
                }
            };
        }

        if method == "POST" && path == "/v1/ops/map-markers/update" {
            calls_bg.lock().unwrap().push("updateMarker".to_owned());
            let parsed = ScriptValue::from_json(body).expect("valid update json");
            let ScriptValue::Map(root) = parsed else {
                return (400, r#"{"error":"invalid json object"}"#.to_owned());
            };
            if let Some(ScriptValue::Str(actor)) = root.get("actor") {
                actors_bg.lock().unwrap().push(actor.clone());
            }
            let id = match root.get("id") {
                Some(ScriptValue::Str(s)) => s.clone(),
                _ => return (400, r#"{"error":"missing id"}"#.to_owned()),
            };
            let partial = root.get("partial").cloned().unwrap_or(ScriptValue::Null);
            let res = rt
                .call_export(
                    "americasm-map-markers",
                    "updateMarker",
                    vec![ScriptValue::Str(id.clone()), partial],
                    host,
                )
                .expect("updateMarker export");
            return match res {
                ScriptValue::Bool(true) => (
                    200,
                    format!(r#"{{"ok":true,"id":"{}"}}"#, escape_json_str(&id)),
                ),
                _ => {
                    let err = lua_last_error(rt, host);
                    (400, format!(r#"{{"error":"{}"}}"#, escape_json_str(&err)))
                }
            };
        }

        if method == "POST" && path == "/v1/ops/map-markers/remove" {
            calls_bg.lock().unwrap().push("removeMarker".to_owned());
            let parsed = ScriptValue::from_json(body).expect("valid remove json");
            let ScriptValue::Map(root) = parsed else {
                return (400, r#"{"error":"invalid json object"}"#.to_owned());
            };
            if let Some(ScriptValue::Str(actor)) = root.get("actor") {
                actors_bg.lock().unwrap().push(actor.clone());
            }
            let id = match root.get("id") {
                Some(ScriptValue::Str(s)) => s.clone(),
                _ => return (400, r#"{"error":"missing id"}"#.to_owned()),
            };
            let res = rt
                .call_export(
                    "americasm-map-markers",
                    "removeMarker",
                    vec![ScriptValue::Str(id.clone())],
                    host,
                )
                .expect("removeMarker export");
            return match res {
                ScriptValue::Bool(true) => (
                    200,
                    format!(r#"{{"ok":true,"id":"{}"}}"#, escape_json_str(&id)),
                ),
                _ => {
                    let err = lua_last_error(rt, host);
                    (400, format!(r#"{{"error":"{}"}}"#, escape_json_str(&err)))
                }
            };
        }

        if method == "GET" && path.starts_with("/v1/audit") {
            return (200, "[]".to_owned());
        }

        (404, r#"{"error":"not found"}"#.to_owned())
    });

    let cfg = WebPanelConfig::new(format!("http://{}", upstream.addr), "owner-secret-token-1234")
        .with_admin_account("ops_admin", AdminRole::Admin, "admin-secret-token-1234");
    let panel = PanelHarness::start(cfg);
    let admin_hdr = [("Authorization", "Bearer admin-secret-token-1234")];

    // 1. Initial GET shows 3 config markers labelled source=config
    let (st, _, list_body) =
        raw_http_request(panel.addr, "GET", "/api/ops/map-markers", &admin_hdr, None)
            .expect("list initial");
    assert_eq!(st, 200, "body={list_body}");
    assert!(list_body.contains("harbor_garage"), "body={list_body}");
    assert!(list_body.contains(r#""source":"config""#), "body={list_body}");

    // 2. Add a runtime marker (including spoofed actor which must be overwritten)
    let add_payload = r#"{
        "actor":"spoofed_owner",
        "actor_role":"superadmin",
        "id":"panel_supply_drop",
        "label":"Supply Drop North",
        "coords":{"x":-5310.5,"y":3480.25,"z":66.5},
        "sprite":52,
        "colour":2,
        "scale":1.15,
        "short_range":false,
        "radius":35.0,
        "job":"Police",
        "marker":{
            "type":1,
            "size":{"x":2.0,"y":2.0,"z":1.2},
            "colour":{"r":104,"g":168,"b":41,"a":180},
            "draw_distance":30.0
        }
    }"#;
    let (st, _, add_body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/add",
        &admin_hdr,
        Some(add_payload),
    )
    .expect("add marker");
    assert_eq!(st, 200, "add failed: {add_body}");
    assert!(add_body.contains("panel_supply_drop"), "add_body={add_body}");

    // Verify GET now includes runtime marker with lowercased job
    let (st, _, list_after_add) =
        raw_http_request(panel.addr, "GET", "/api/ops/map-markers", &admin_hdr, None)
            .expect("list after add");
    assert_eq!(st, 200);
    assert!(list_after_add.contains("Supply Drop North"), "body={list_after_add}");
    assert!(list_after_add.contains(r#""source":"runtime""#), "body={list_after_add}");
    assert!(list_after_add.contains(r#""job":"police""#), "body={list_after_add}");

    // 3. Edit the runtime marker
    let update_payload = r#"{
        "id":"panel_supply_drop",
        "partial":{
            "label":"Supply Drop Updated",
            "coords":{"x":-5312.0,"y":3482.0,"z":67.0},
            "colour":5,
            "radius":null,
            "job":null,
            "marker":null
        }
    }"#;
    let (st, _, upd_body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/update",
        &admin_hdr,
        Some(update_payload),
    )
    .expect("update marker");
    assert_eq!(st, 200, "update failed: {upd_body}");

    let (st, _, list_after_upd) =
        raw_http_request(panel.addr, "GET", "/api/ops/map-markers", &admin_hdr, None)
            .expect("list after update");
    assert_eq!(st, 200);
    assert!(list_after_upd.contains("Supply Drop Updated"), "body={list_after_upd}");
    assert!(!list_after_upd.contains("Supply Drop North"), "body={list_after_upd}");

    // 4. Delete the runtime marker
    let (st, _, rem_body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/remove",
        &admin_hdr,
        Some(r#"{"id":"panel_supply_drop"}"#),
    )
    .expect("remove marker");
    assert_eq!(st, 200, "remove failed: {rem_body}");

    let (st, _, list_after_rem) =
        raw_http_request(panel.addr, "GET", "/api/ops/map-markers", &admin_hdr, None)
            .expect("list after remove");
    assert_eq!(st, 200);
    assert!(!list_after_rem.contains("panel_supply_drop"), "body={list_after_rem}");

    // Confirm all 4 Lua exports were invoked
    let calls = export_calls.lock().unwrap().clone();
    assert!(calls.contains(&"getMarkers".to_owned()), "calls={calls:?}");
    assert!(calls.contains(&"addMarker".to_owned()), "calls={calls:?}");
    assert!(calls.contains(&"updateMarker".to_owned()), "calls={calls:?}");
    assert!(calls.contains(&"removeMarker".to_owned()), "calls={calls:?}");

    // Confirm authenticated actor was injected (never spoofed_owner)
    let actors = captured_actors.lock().unwrap().clone();
    assert_eq!(actors, vec!["ops_admin", "ops_admin", "ops_admin"]);

    // Confirm audit log contains entries for add, update, and remove
    let (st, _, audit_body) =
        raw_http_request(panel.addr, "GET", "/api/audit?limit=20", &admin_hdr, None)
            .expect("audit");
    assert_eq!(st, 200, "audit={audit_body}");
    assert!(audit_body.contains(r#""action":"map_marker_add""#), "audit={audit_body}");
    assert!(audit_body.contains(r#""action":"map_marker_update""#), "audit={audit_body}");
    assert!(audit_body.contains(r#""action":"map_marker_remove""#), "audit={audit_body}");
    assert!(audit_body.contains(r#""target":"panel_supply_drop""#), "audit={audit_body}");
    assert!(audit_body.contains(r#""actor":"ops_admin""#), "audit={audit_body}");
}

#[test]
fn bad_coords_and_resource_refusals_surface_resource_error_without_false_audit() {
    // 1. Query the real Lua resource directly for the canonical bad-coords error message.
    let (host, mut rt) = load_map_markers_runtime();
    let bad_coords_lua = ScriptValue::Map(BTreeMap::from([
        ("label".to_owned(), ScriptValue::Str("Too Far".to_owned())),
        (
            "coords".to_owned(),
            ScriptValue::Map(BTreeMap::from([
                ("x".to_owned(), ScriptValue::Float(25000.0)),
                ("y".to_owned(), ScriptValue::Float(0.0)),
                ("z".to_owned(), ScriptValue::Float(10.0)),
            ])),
        ),
    ]));
    let lua_res = rt
        .call_export("americasm-map-markers", "addMarker", vec![bad_coords_lua], &host)
        .expect("call addMarker");
    assert_eq!(lua_res, ScriptValue::Null, "Lua must refuse out-of-range coords");
    let expected_lua_coords_err = lua_last_error(&mut rt, &host);
    assert!(
        expected_lua_coords_err.contains("20000"),
        "expected coords limit message from Lua, got: {expected_lua_coords_err}"
    );

    // 2. Spin up upstream backed by the same real Lua resource so any upstream refusal
    //    (e.g. duplicate id, missing marker) also surfaces the resource's exact message.
    let runtime = Arc::new(Mutex::new((host, rt)));
    let rt_bg = Arc::clone(&runtime);
    let upstream = MockUpstream::start(move |method, path, _h, body| {
        let mut guard = rt_bg.lock().unwrap();
        let (ref host, ref mut rt) = *guard;
        if method == "POST" && path == "/v1/ops/map-markers/add" {
            let parsed = ScriptValue::from_json(body).expect("json");
            let ScriptValue::Map(root) = parsed else {
                return (400, r#"{"error":"invalid payload"}"#.to_owned());
            };
            let marker = root.get("marker").cloned().unwrap_or(ScriptValue::Null);
            let res = rt
                .call_export("americasm-map-markers", "addMarker", vec![marker], host)
                .expect("addMarker");
            return match res {
                ScriptValue::Str(id) => (200, format!(r#"{{"ok":true,"id":"{id}"}}"#)),
                _ => {
                    let err = lua_last_error(rt, host);
                    (400, format!(r#"{{"error":"{}"}}"#, escape_json_str(&err)))
                }
            };
        }
        if method == "POST" && path == "/v1/ops/map-markers/remove" {
            let parsed = ScriptValue::from_json(body).expect("json");
            let ScriptValue::Map(root) = parsed else {
                return (400, r#"{"error":"invalid payload"}"#.to_owned());
            };
            let id = match root.get("id") {
                Some(ScriptValue::Str(s)) => s.clone(),
                _ => return (400, r#"{"error":"missing id"}"#.to_owned()),
            };
            let res = rt
                .call_export(
                    "americasm-map-markers",
                    "removeMarker",
                    vec![ScriptValue::Str(id)],
                    host,
                )
                .expect("removeMarker");
            return match res {
                ScriptValue::Bool(true) => (200, r#"{"ok":true}"#.to_owned()),
                _ => {
                    let err = lua_last_error(rt, host);
                    (404, format!(r#"{{"error":"{}"}}"#, escape_json_str(&err)))
                }
            };
        }
        if method == "GET" && path.starts_with("/v1/audit") {
            return (200, "[]".to_owned());
        }
        (404, r#"{"error":"not found"}"#.to_owned())
    });

    let cfg = WebPanelConfig::new(format!("http://{}", upstream.addr), "owner-secret-token-1234")
        .with_admin_account("ops_admin", AdminRole::Admin, "admin-secret-token-1234");
    let panel = PanelHarness::start(cfg);
    let admin_hdr = [("Authorization", "Bearer admin-secret-token-1234")];

    // Bad coords (> 20000) -> 400 with exact resource validation message
    let (st, _, body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/add",
        &admin_hdr,
        Some(r#"{"label":"Too Far","coords":{"x":25000,"y":0,"z":10}}"#),
    )
    .expect("bad coords");
    assert_eq!(st, 400, "body={body}");
    assert!(
        body.contains(&expected_lua_coords_err),
        "panel error '{body}' must match resource error '{expected_lua_coords_err}'"
    );

    // Non-numeric coords -> 400 with exact resource message
    let (st, _, body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/add",
        &admin_hdr,
        Some(r#"{"label":"Bad Coords","coords":{"x":"abc","y":0,"z":10}}"#),
    )
    .expect("non-numeric coords");
    assert_eq!(st, 400, "body={body}");
    assert!(body.contains("coords x, y, z must be finite numbers"), "body={body}");

    // Out-of-range sprite & colour -> 400 with resource messages
    let (st, _, body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/add",
        &admin_hdr,
        Some(r#"{"label":"Bad Sprite","coords":{"x":1,"y":2,"z":3},"sprite":1001}"#),
    )
    .expect("bad sprite");
    assert_eq!(st, 400, "body={body}");
    assert!(body.contains("sprite must be between 0 and 1000"), "body={body}");

    let (st, _, body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/add",
        &admin_hdr,
        Some(r#"{"label":"Bad Colour","coords":{"x":1,"y":2,"z":3},"colour":86}"#),
    )
    .expect("bad colour");
    assert_eq!(st, 400, "body={body}");
    assert!(body.contains("colour must be between 0 and 85"), "body={body}");

    // Duplicate config ID reaches Lua addMarker export and surfaces Lua's exact refusal
    let (st, _, dup_body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/add",
        &admin_hdr,
        Some(r#"{"id":"harbor_garage","label":"Dup","coords":{"x":1,"y":2,"z":3}}"#),
    )
    .expect("duplicate id");
    assert_eq!(st, 400, "dup_body={dup_body}");
    assert!(
        dup_body.contains("duplicate marker id: harbor_garage"),
        "must surface resource refusal verbatim, got: {dup_body}"
    );

    // Removing unknown marker reaches Lua removeMarker export and surfaces Lua's refusal
    let (st, _, missing_body) = raw_http_request(
        panel.addr,
        "POST",
        "/api/ops/map-markers/remove",
        &admin_hdr,
        Some(r#"{"id":"does_not_exist"}"#),
    )
    .expect("missing id");
    assert_eq!(st, 404, "missing_body={missing_body}");
    assert!(
        missing_body.contains("marker not found: does_not_exist"),
        "must surface resource refusal verbatim, got: {missing_body}"
    );

    // Zero failed requests should have produced a false success audit entry!
    let (st, _, audit_body) =
        raw_http_request(panel.addr, "GET", "/api/audit?limit=20", &admin_hdr, None)
            .expect("audit");
    assert_eq!(st, 200);
    assert!(
        !audit_body.contains("map_marker_add") && !audit_body.contains("map_marker_remove"),
        "refused mutations must not emit success audit entries: {audit_body}"
    );
}

#[test]
fn serves_map_markers_js_with_strict_csp_and_flat_dark_accent() {
    let cfg = WebPanelConfig::new("http://127.0.0.1:1", "owner-secret-token-1234");
    let panel = PanelHarness::start(cfg);

    let (st, hdrs, body) =
        raw_http_request(panel.addr, "GET", "/map_markers.js", &[], None).expect("get js");
    assert_eq!(st, 200);
    assert!(
        hdrs.contains(STRICT_CSP_HEADER),
        "strict CSP must be set on /map_markers.js"
    );
    assert!(body.contains("/api/ops/map-markers"), "JS must call map-markers API");
    assert!(body.contains("Use my in-game position"), "JS must expose in-game position button");
    assert!(body.contains("from config"), "JS must label config markers read-only");
    assert!(INDEX_HTML.contains(r#"<script src="/map_markers.js"></script>"#));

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
            !MAP_MARKERS_JS.contains(forbidden),
            "map_markers.js must not contain forbidden pattern '{forbidden}'"
        );
    }

    assert!(
        STYLE_CSS.to_ascii_lowercase().contains("#68a829"),
        "style.css must include the #68A829 accent token for Map Markers"
    );
    assert!(!STYLE_CSS.to_ascii_lowercase().contains("gradient("));
    assert!(!STYLE_CSS.to_ascii_lowercase().contains("box-shadow"));
}

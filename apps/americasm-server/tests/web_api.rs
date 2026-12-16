//! `/info.json`, `/players.json` and `/dynamic.json` on the game port (TCP) and the asset port,
//! with a connected player: what an anonymous caller sees, what the players token adds, the
//! per-address limits, the off switches, and that no address, token or private ConVar leaves
//! the server.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use americasm_proto::{ClientTransport, ConnectionStatus, PlayerIdentity};
use americasm_server::{Server, ServerConfig};

const TOKEN: &str = "players-token-0123456789";
const ICON: &[u8] = b"\x89PNG\r\n\x1a\nnot-really-an-image";

/// A port free for both UDP and TCP.
fn free_port() -> u16 {
    loop {
        let udp = UdpSocket::bind("127.0.0.1:0").expect("udp port");
        let addr = udp.local_addr().expect("udp addr");
        if TcpListener::bind(addr).is_ok() {
            return addr.port();
        }
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "americasm_web_api_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn config(port: u16, tag: &str) -> ServerConfig {
    let tmp = temp_dir(tag);
    fs::write(tmp.join("icon.png"), ICON).expect("icon");
    let mut server_info = BTreeMap::new();
    server_info.insert("sv_projectName".to_owned(), "Harbor \"<City>\"".to_owned());
    server_info.insert("players_token".to_owned(), "SECRET_SETS_TOKEN".to_owned());
    server_info.insert(
        "discord_webhook".to_owned(),
        "SECRET_SETS_WEBHOOK".to_owned(),
    );
    server_info.insert(
        "backend_url".to_owned(),
        "postgres://user:SECRET_SETS_DSN@db.internal/app".to_owned(),
    );
    let mut convars = BTreeMap::new();
    convars.insert("plain_set".to_owned(), "SECRET_SET_VALUE".to_owned());
    let mut replicated = BTreeMap::new();
    replicated.insert("plain_setr".to_owned(), "SECRET_SETR_VALUE".to_owned());
    ServerConfig {
        name: "Harbor".to_owned(),
        bind: format!("127.0.0.1:{port}"),
        asset_http_bind: Some("127.0.0.1:0".to_owned()),
        config_path: Some(tmp.join("server.toml")),
        max_players: 48,
        tick_rate_hz: 50,
        resources_dir: tmp.join("resources"),
        characters_path: Some(tmp.join("characters.json")),
        pcap_dir: tmp.join("netdumps"),
        backup_dir: tmp.join("backups"),
        server_info_convars: server_info,
        convars,
        replicated_convars: replicated,
        webapi_players_token: Some(TOKEN.to_owned()),
        server_icon: Some(PathBuf::from("icon.png")),
        script_player_ips: true,
        ..ServerConfig::default()
    }
}

/// One HTTP request; the server (and the player, if any) keep running while it is answered.
fn get(
    server: &mut Server,
    mut client: Option<&mut ClientTransport>,
    addr: SocketAddr,
    path: &str,
    headers: &str,
) -> String {
    let mut conn = TcpStream::connect(addr).expect("connect");
    conn.set_nonblocking(true).expect("non-blocking");
    conn.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}\r\n").as_bytes())
        .expect("send");
    let (mut out, started) = (Vec::new(), Instant::now());
    let mut buf = [0u8; 4096];
    while started.elapsed() < Duration::from_secs(5) {
        server.step(Instant::now());
        if let Some(c) = client.as_deref_mut() {
            let _ = c.poll();
        }
        match conn.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("read: {e}"),
        }
    }
    String::from_utf8(out).expect("utf-8 response")
}

fn join(server: &mut Server) -> ClientTransport {
    let mut client = ClientTransport::new();
    client.set_identity(PlayerIdentity::generate().expect("identity"));
    client
        .connect(&server.local_addr().to_string(), "Ann \"A\"", 0x1001)
        .expect("connect");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && client.status() != ConnectionStatus::Connected {
        server.step(Instant::now());
        let _ = client.poll();
        std::thread::sleep(Duration::from_millis(4));
    }
    assert_eq!(client.status(), ConnectionStatus::Connected);
    client
}

fn body(resp: &str) -> &str {
    resp.split_once("\r\n\r\n").map_or("", |(_, b)| b)
}

fn base64(data: &[u8]) -> String {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= chunk.len() {
                B64[(n >> shift) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

#[test]
fn the_three_endpoints_answer_on_both_ports_with_their_shapes() {
    let port = free_port();
    let mut server = Server::bind(config(port, "shapes")).expect("bind server");
    let mut client = join(&mut server);
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let assets = server.asset_http_addr().expect("asset http");
    let token = format!("X-Players-Token: {TOKEN}\r\n");

    for addr in [game, assets] {
        let mut get =
            |path: &str, headers: &str| get(&mut server, Some(&mut client), addr, path, headers);

        let info = get("/info.json", "");
        assert!(info.starts_with("HTTP/1.1 200 OK\r\n"), "{info}");
        for header in [
            "Content-Type: application/json; charset=utf-8\r\n",
            "Cache-Control: no-store\r\n",
            "Access-Control-Allow-Origin: *\r\n",
        ] {
            assert!(info.contains(header), "{header} missing: {info}");
        }
        let info_body = body(&info);
        assert!(
            info_body.starts_with(&format!("{{\"icon\":\"{}\",\"resources\":[", base64(ICON))),
            "{info_body}"
        );
        assert!(
            info_body.contains(&format!(
                "\"server\":\"AmericasM {}\"",
                env!("CARGO_PKG_VERSION")
            )),
            "{info_body}"
        );
        // ConVar names come out lowercased.
        assert!(
            info_body.contains("\"sv_projectname\":\"Harbor \\\"\\u003cCity\\u003e\\\"\""),
            "{info_body}"
        );
        assert!(
            info_body.contains("\"sync_mode\":\"vehicles\""),
            "{info_body}"
        );
        assert!(!info_body.contains("enforced_game_build"), "{info_body}");
        assert!(info_body.contains("},\"version\":"), "{info_body}");

        let dynamic = get("/dynamic.json", "");
        assert!(dynamic.contains("Access-Control-Allow-Origin: *\r\n"));
        let dynamic_body = body(&dynamic);
        assert!(
            dynamic_body
                .starts_with("{\"clients\":1,\"gametype\":\"\",\"hostname\":\"Harbor\",\"iv\":\""),
            "{dynamic_body}"
        );
        assert!(
            dynamic_body.ends_with("\",\"mapname\":\"\",\"sv_maxclients\":\"48\"}"),
            "{dynamic_body}"
        );
        assert!(
            !dynamic_body.contains("\"iv\":\"0\""),
            "an icon is set: {dynamic_body}"
        );

        // The token gate: none, wrong, in the URL, right.
        let placeholder = "[{\"id\":0,\"name\":\"\",\"ping\":0}]";
        let anonymous = get("/players.json", "");
        assert!(anonymous.contains("Access-Control-Allow-Origin: *\r\n"));
        assert_eq!(body(&anonymous), placeholder);
        let wrong = get(
            "/players.json",
            "X-Players-Token: not-the-token-0123456789\r\n",
        );
        assert_eq!(body(&wrong), placeholder);
        let in_url = get(&format!("/players.json?token={TOKEN}"), "");
        assert_eq!(body(&in_url), placeholder);
        let full = get("/players.json", &token);
        assert!(full.starts_with("HTTP/1.1 200 OK\r\n"), "{full}");
        assert!(full.contains("Cache-Control: no-store\r\n"));
        assert!(!full.contains("Access-Control-Allow-Origin"), "{full}");
        let full_body = body(&full);
        assert!(full_body.starts_with("[{\"id\":"), "{full_body}");
        assert!(
            full_body.contains(",\"name\":\"Ann \\\"A\\\"\",\"ping\":"),
            "{full_body}"
        );
        assert!(!full_body.contains("\"id\":0,"), "{full_body}");

        // Script player IPs are on; still no address, identifier, token or private ConVar.
        for resp in [&info, &dynamic, &anonymous, &wrong, &in_url, &full] {
            assert!(!body(resp).contains("127.0.0.1"), "{resp}");
            assert!(!body(resp).contains("ip:"), "{resp}");
            assert!(!body(resp).contains("cta:"), "{resp}");
            assert!(!resp.contains("SECRET_"), "{resp}");
            assert!(!resp.contains(TOKEN), "{resp}");
        }

        // The connect page still answers next to the JSON.
        assert!(get("/", "").contains("href=\"americasm://connect/127.0.0.1:"));
    }
}

#[test]
fn repeated_wrong_tokens_end_in_429_even_for_the_right_one() {
    let port = free_port();
    let mut server = Server::bind(config(port, "wrong")).expect("bind server");
    let mut client = join(&mut server);
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let wrong = "X-Players-Token: not-the-token-0123456789\r\n";
    for _ in 0..5 {
        let resp = get(&mut server, Some(&mut client), game, "/players.json", wrong);
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        assert!(!resp.contains("Ann"), "{resp}");
    }
    let right = format!("X-Players-Token: {TOKEN}\r\n");
    let resp = get(
        &mut server,
        Some(&mut client),
        game,
        "/players.json",
        &right,
    );
    assert!(resp.starts_with("HTTP/1.1 429"), "{resp}");
    assert!(!resp.contains("Ann"));
}

#[test]
fn one_address_runs_out_of_requests() {
    let port = free_port();
    let mut server = Server::bind(config(port, "rate")).expect("bind server");
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let mut limited = false;
    // 20 at once are allowed, then 2 a second; the loop takes far less than the refill.
    for _ in 0..30 {
        let resp = get(&mut server, None, game, "/dynamic.json", "");
        if resp.starts_with("HTTP/1.1 429") {
            assert!(!resp.contains("Access-Control-Allow-Origin"), "{resp}");
            limited = true;
            break;
        }
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
    }
    assert!(
        limited,
        "30 quick requests from one address were all answered"
    );
}

#[test]
fn each_switch_turns_its_endpoint_into_a_404() {
    for (info, players, dynamic) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        let port = free_port();
        let mut server = Server::bind(ServerConfig {
            webapi_info: info,
            webapi_players: players,
            webapi_dynamic: dynamic,
            ..config(port, "switch")
        })
        .expect("bind server");
        let game = SocketAddr::from(([127, 0, 0, 1], port));
        for (path, on) in [
            ("/info.json", info),
            ("/players.json", players),
            ("/dynamic.json", dynamic),
        ] {
            let resp = get(&mut server, None, game, path, "");
            let want = if on {
                "HTTP/1.1 200 OK"
            } else {
                "HTTP/1.1 404"
            };
            assert!(resp.starts_with(want), "{path} on={on}: {resp}");
        }
    }
}

#[test]
fn the_web_api_keeps_the_game_port_open_without_the_connect_page() {
    let port = free_port();
    let mut server = Server::bind(ServerConfig {
        connect_page: false,
        ..config(port, "nopage")
    })
    .expect("bind server");
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    assert!(get(&mut server, None, game, "/info.json", "").starts_with("HTTP/1.1 200 OK"));
    assert!(get(&mut server, None, game, "/", "").starts_with("HTTP/1.1 404"));
}

#[test]
fn all_off_leaves_the_game_port_closed() {
    let port = free_port();
    let mut server = Server::bind(ServerConfig {
        connect_page: false,
        webapi_info: false,
        webapi_players: false,
        webapi_dynamic: false,
        ..config(port, "off")
    })
    .expect("bind server");
    assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    let assets = server.asset_http_addr().expect("asset http");
    for path in ["/info.json", "/players.json", "/dynamic.json"] {
        assert!(get(&mut server, None, assets, path, "").starts_with("HTTP/1.1 404"));
    }
}

#[test]
fn a_bad_icon_file_is_left_out() {
    let port = free_port();
    let cfg = config(port, "badicon");
    let dir = cfg
        .config_path
        .as_ref()
        .and_then(|p| p.parent())
        .unwrap()
        .to_path_buf();
    fs::write(dir.join("icon.png"), b"GIF89a").expect("icon");
    let mut server = Server::bind(cfg).expect("bind server");
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let info = get(&mut server, None, game, "/info.json", "");
    assert!(body(&info).starts_with("{\"resources\":["), "{info}");
    let dynamic = get(&mut server, None, game, "/dynamic.json", "");
    assert!(body(&dynamic).contains("\"iv\":\"0\""), "{dynamic}");
}

#[test]
fn enforced_game_builds_are_listed() {
    let port = free_port();
    let mut server = Server::bind(ServerConfig {
        allowed_client_builds: vec!["retail-1.0".to_owned(), "steam-1.0".to_owned()],
        ..config(port, "builds")
    })
    .expect("bind server");
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let info = get(&mut server, None, game, "/info.json", "");
    assert!(
        body(&info).contains("\"enforced_game_build\":\"retail-1.0,steam-1.0\""),
        "{info}"
    );
}

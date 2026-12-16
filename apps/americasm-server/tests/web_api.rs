//! `/info.json`, `/players.json` and `/dynamic.json` on the game port (TCP) and the asset port,
//! with a connected player: what an anonymous caller sees, what the players token adds, and
//! that no IP address or private ConVar ever leaves the server.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use americasm_proto::{ClientTransport, ConnectionStatus, PlayerIdentity};
use americasm_server::{Server, ServerConfig};

const TOKEN: &str = "players-token-0123456789";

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
    let _ = fs::create_dir_all(&dir);
    dir
}

fn config(port: u16, tag: &str) -> ServerConfig {
    let tmp = temp_dir(tag);
    let mut server_info = BTreeMap::new();
    server_info.insert("sv_projectName".to_owned(), "Harbor \"<City>\"".to_owned());
    server_info.insert("sv_playersToken".to_owned(), "SECRET_SETS_TOKEN".to_owned());
    server_info.insert("discord_webhook".to_owned(), "SECRET_SETS_WEBHOOK".to_owned());
    let mut convars = BTreeMap::new();
    convars.insert("plain_set".to_owned(), "SECRET_SET_VALUE".to_owned());
    let mut replicated = BTreeMap::new();
    replicated.insert("plain_setr".to_owned(), "SECRET_SETR_VALUE".to_owned());
    ServerConfig {
        name: "Harbor".to_owned(),
        bind: format!("127.0.0.1:{port}"),
        asset_http_bind: Some("127.0.0.1:0".to_owned()),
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

#[test]
fn json_endpoints_answer_on_both_ports_and_hide_players_without_the_token() {
    let port = free_port();
    let mut server = Server::bind(config(port, "on")).expect("bind server");
    let mut client = join(&mut server);
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let assets = server.asset_http_addr().expect("asset http");
    let token = format!("X-Players-Token: {TOKEN}\r\n");

    for addr in [game, assets] {
        let mut get = |path: &str, headers: &str| {
            get(&mut server, Some(&mut client), addr, path, headers)
        };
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
        assert!(info_body.contains("\"server\":\"AmericasM "), "{info_body}");
        assert!(
            // ConVar names come out lowercased.
            info_body.contains("\"sv_projectname\":\"Harbor \\\"\\u003cCity\\u003e\\\"\""),
            "{info_body}"
        );
        assert!(info_body.contains("\"onesync\":\"vehicles\""), "{info_body}");
        assert!(info_body.contains("\"version\":"));
        assert!(!info_body.contains("\"icon\""));

        let dynamic = get("/dynamic.json", "");
        assert!(dynamic.contains("Access-Control-Allow-Origin: *\r\n"));
        assert_eq!(
            body(&dynamic),
            "{\"clients\":1,\"gametype\":\"\",\"hostname\":\"Harbor\",\"iv\":\"0\",\
             \"mapname\":\"\",\"sv_maxclients\":\"48\"}"
        );

        let anonymous = get("/players.json", "");
        assert!(anonymous.contains("Access-Control-Allow-Origin: *\r\n"));
        // Without the token: names and pings, but no identifiers.
        let anonymous_body = body(&anonymous);
        assert!(anonymous_body.contains("\"identifiers\":[],\"name\":\"Ann \\\"A\\\"\""), "{anonymous_body}");
        assert!(!anonymous_body.contains("cta:"), "{anonymous_body}");

        let full = get("/players.json", &token);
        assert!(full.starts_with("HTTP/1.1 200 OK\r\n"), "{full}");
        assert!(full.contains("Cache-Control: no-store\r\n"));
        assert!(!full.contains("Access-Control-Allow-Origin"), "{full}");
        let full_body = body(&full);
        assert!(full_body.contains("\"name\":\"Ann \\\"A\\\"\""), "{full_body}");
        assert!(full_body.contains("\"identifiers\":[\"cta:"), "{full_body}");
        assert!(full_body.contains("\"endpoint\":\"hidden\",\"id\":"));

        // The URL token counts for nothing; only the header does.
        let in_url = get(&format!("/players.json?token={TOKEN}"), "");
        assert_eq!(body(&in_url), body(&anonymous));

        // Script player IPs are on, still no address anywhere, and no private ConVar.
        for resp in [&info, &dynamic, &anonymous, &full, &in_url] {
            assert!(!body(resp).contains("127.0.0.1"), "{resp}");
            assert!(!body(resp).contains("ip:"), "{resp}");
            assert!(!resp.contains("SECRET_"), "{resp}");
        }

        // The connect page still answers next to the JSON.
        assert!(get("/", "").contains("href=\"americasm://connect/127.0.0.1:"));
    }
}

#[test]
fn wrong_players_tokens_get_nothing_and_then_429() {
    let port = free_port();
    let mut server = Server::bind(config(port, "wrong")).expect("bind server");
    let mut client = join(&mut server);
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let wrong = "X-Players-Token: not-the-token-0123456789\r\n";
    for _ in 0..5 {
        let resp = get(&mut server, Some(&mut client), game, "/players.json", wrong);
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        assert!(body(&resp).contains("\"identifiers\":[]") && !resp.contains("cta:"), "{resp}");
    }
    let right = format!("X-Players-Token: {TOKEN}\r\n");
    let resp = get(&mut server, Some(&mut client), game, "/players.json", &right);
    assert!(resp.starts_with("HTTP/1.1 429"), "{resp}");
    assert!(!resp.contains("Ann"));
}

#[test]
fn private_player_names_show_as_player_without_the_token() {
    let port = free_port();
    let mut server = Server::bind(ServerConfig {
        privacy_player: true,
        ..config(port, "privnames")
    })
    .expect("bind server");
    let mut client = join(&mut server);
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let public = get(&mut server, Some(&mut client), game, "/players.json", "");
    let public_body = body(&public);
    assert!(public_body.contains("\"name\":\"Player\""), "{public_body}");
    assert!(!public_body.contains("Ann"), "{public_body}");
    assert!(public_body.contains("\"id\":1,"), "{public_body}");
    // Staff with the token still see who is on.
    let right = format!("X-Players-Token: {TOKEN}\r\n");
    let full = get(&mut server, Some(&mut client), game, "/players.json", &right);
    assert!(body(&full).contains("Ann"), "{full}");
}

#[test]
fn each_toggle_turns_its_endpoint_into_a_404() {
    for (info, players, dynamic) in [(false, true, true), (true, false, true), (true, true, false)]
    {
        let port = free_port();
        let mut server = Server::bind(ServerConfig {
            webapi_info: info,
            webapi_players: players,
            webapi_dynamic: dynamic,
            ..config(port, "toggle")
        })
        .expect("bind server");
        let game = SocketAddr::from(([127, 0, 0, 1], port));
        for (path, on) in [
            ("/info.json", info),
            ("/players.json", players),
            ("/dynamic.json", dynamic),
        ] {
            let resp = get(&mut server, None, game, path, "");
            let want = if on { "HTTP/1.1 200 OK" } else { "HTTP/1.1 404" };
            assert!(resp.starts_with(want), "{path} on={on}: {resp}");
        }
    }
}

#[test]
fn the_json_endpoints_keep_the_game_port_open_without_the_connect_page() {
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
    assert!(get(&mut server, None, assets, "/info.json", "").starts_with("HTTP/1.1 404"));
}

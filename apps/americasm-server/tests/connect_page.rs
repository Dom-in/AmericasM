//! `http://<server>:<game port>/` in a browser: the connect page, and nothing else on that port.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use americasm_server::{Server, ServerConfig};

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

fn server(port: u16, connect_page: bool) -> Server {
    Server::bind(ServerConfig {
        name: "Harbor <City>".to_owned(),
        bind: format!("127.0.0.1:{port}"),
        asset_http_bind: Some("127.0.0.1:0".to_owned()),
        connect_page,
        // The JSON endpoints keep the game port open on their own (tests/web_api.rs).
        webapi_info: connect_page,
        webapi_players: connect_page,
        webapi_dynamic: connect_page,
        max_players: 48,
        ..ServerConfig::default()
    })
    .expect("bind server")
}

fn get(server: &mut Server, addr: SocketAddr, path: &str) -> String {
    let mut conn = TcpStream::connect(addr).expect("connect");
    conn.set_nonblocking(true).expect("non-blocking");
    conn.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
        .expect("send");
    let (mut out, started) = (Vec::new(), Instant::now());
    let mut buf = [0u8; 4096];
    while started.elapsed() < Duration::from_secs(5) {
        server.step(Instant::now());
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

#[test]
fn the_game_port_answers_browsers_with_the_connect_page_only() {
    let port = free_port();
    let mut server = server(port, true);
    let game = SocketAddr::from(([127, 0, 0, 1], port));
    let assets = server.asset_http_addr().expect("asset http");

    for addr in [game, assets] {
        let page = get(&mut server, addr, "/");
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains("Harbor &lt;City&gt;") && page.contains("0 / 48 players"));
        assert!(page.contains(&format!("href=\"americasm://connect/127.0.0.1:{port}\"")));
        assert!(get(&mut server, addr, "/connect.js").contains("window.location.href"));
    }

    assert!(get(&mut server, assets, "/manifest").starts_with("HTTP/1.1 200 OK"));
    assert!(get(&mut server, game, "/manifest").starts_with("HTTP/1.1 404"));
}

#[test]
fn connect_page_false_leaves_the_game_port_closed() {
    let port = free_port();
    let mut server = server(port, false);
    assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    let assets = server.asset_http_addr().expect("asset http");
    assert!(get(&mut server, assets, "/").starts_with("HTTP/1.1 404"));
}

#[test]
fn a_taken_tcp_port_does_not_stop_the_server() {
    let port = free_port();
    let _other = TcpListener::bind(("127.0.0.1", port)).expect("other program");
    let mut server = server(port, true);
    let assets = server.asset_http_addr().expect("asset http");
    assert!(get(&mut server, assets, "/").contains("0 / 48 players"));
}

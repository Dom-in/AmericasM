//! The check the server browser runs before it joins a server: does the server answer a join,
//! which version does it speak, and is there room. Blocking; run it on a worker thread.
//!
//! The join request is the first packet of a real join (the server answers it without keeping
//! any state), sent a few times within the timeout. The status request runs beside it for the
//! player count; servers on the internet often keep that private, so a missing status is fine.

use std::io::ErrorKind;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use americasm_proto::{
    CryptoError, Lmp2Frame, PlayerIdentity, encode_client_hello, generate_random_8,
    generate_x25519_keypair, parse_lmp2_frame,
};

use crate::direct::{ServerPingResult, ping_server_udp};

/// How long a server may take to answer before the check calls it unanswered.
pub const SERVER_ANSWER_TIMEOUT: Duration = Duration::from_secs(4);
/// How long looking up a server name may take.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(6);
/// Join requests sent within the timeout. A server allows a burst of 12 per address, so the
/// game's own requests right after the check still get through.
const HELLO_TRIES: u32 = 4;
/// Extra wait for the player count once the server has answered the join request.
const STATUS_GRACE: Duration = Duration::from_millis(300);

/// A server that answers join requests. `status` is missing when it keeps its player count
/// private.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerAnswer {
    pub rtt_ms: u32,
    pub status: Option<ServerPingResult>,
}

impl ServerAnswer {
    /// The status says every player slot is taken.
    pub fn is_full(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|s| s.max_players > 0 && s.players >= s.max_players)
    }
}

/// Why the check could not confirm that a server takes joins.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ServerProblem {
    /// The name has no address (or this PC is offline).
    Lookup(String),
    /// Nothing came back. `refused`: the machine said nothing listens on that port.
    NoAnswer { refused: bool },
    /// The status was answered but the join request was not.
    JoinUnanswered(ServerPingResult),
    /// The server speaks another connection version.
    Version { theirs: u8 },
    /// This PC could not send the request.
    Local(String),
    /// The check was cancelled.
    Cancelled,
}

/// What the player sees for a failed check: a title, what they can do, the details to copy,
/// and whether joining anyway can still work.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProblemText {
    pub title: &'static str,
    pub advice: &'static [&'static str],
    pub details: String,
    pub join_anyway: bool,
}

impl ServerProblem {
    pub fn text(&self) -> ProblemText {
        match self {
            Self::Lookup(e) => ProblemText {
                title: "That server address wasn't found",
                advice: &[
                    "Check the address for typing mistakes.",
                    "Check that this PC is online.",
                    "Ask the server's owner if the address has changed.",
                ],
                details: format!("Looking up the address failed: {e}"),
                join_anyway: false,
            },
            Self::NoAnswer { refused } => ProblemText {
                title: "The server didn't answer",
                advice: &[
                    "The server may be offline or restarting. Wait a minute, then reconnect.",
                    "Check the address and the port.",
                    "If other servers work, ask the server's owner if it is running.",
                ],
                details: if *refused {
                    "The computer at that address says nothing is listening on this port."
                        .to_owned()
                } else {
                    "No reply to the join request or the status request in time (UDP).".to_owned()
                },
                join_anyway: !refused,
            },
            Self::JoinUnanswered(s) => ProblemText {
                title: "The server is up, but didn't answer the join",
                advice: &[
                    "It may run another AmericasM version. Update AmericasM, then reconnect.",
                    "Wait a minute, then reconnect.",
                    "If it keeps happening, ask the server's owner.",
                ],
                details: format!(
                    "Status answered in {} ms ({} of {} players), but no reply to the join request.",
                    s.rtt_ms, s.players, s.max_players
                ),
                join_anyway: true,
            },
            Self::Version { theirs } => ProblemText {
                title: "The server runs a different version",
                advice: &[
                    "Restart AmericasM so it updates, then reconnect.",
                    "If you are up to date, the server needs the update. Tell its owner.",
                ],
                details: format!(
                    "The server uses connection version {theirs}, this game uses {}.",
                    americasm_proto::LMP2_VERSION
                ),
                join_anyway: false,
            },
            Self::Local(e) => ProblemText {
                title: "This PC couldn't ask the server",
                advice: &[
                    "Check that this PC is online and no firewall blocks the game.",
                    "Reconnect to run the check again.",
                ],
                details: format!("This PC couldn't send the request: {e}"),
                join_anyway: true,
            },
            Self::Cancelled => ProblemText {
                title: "The join check stopped",
                advice: &["Reconnect to run the check again."],
                details: "The check ended without a result.".to_owned(),
                join_anyway: false,
            },
        }
    }
}

/// What the player sees when the server is full.
pub fn full_text(status: &ServerPingResult) -> ProblemText {
    ProblemText {
        title: "The server is full",
        advice: &[
            "Wait for someone to leave, then reconnect.",
            "Join anyway if you expect a free place by the time the game has loaded.",
        ],
        details: format!(
            "The server reports {} of {} players.",
            status.players, status.max_players
        ),
        join_anyway: true,
    }
}

/// Asks `endpoint` (`host:port`) whether it takes joins, within `timeout`. `cancel` stops the
/// check early.
pub fn check_server(
    endpoint: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<ServerAnswer, ServerProblem> {
    let addr = resolve(endpoint, cancel)?;
    let (status_tx, status_rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("join-check-status".to_owned())
        .spawn(move || {
            let _ = status_tx.send(ping_server_udp(&addr.to_string(), timeout / 2).ok());
        });
    match ask_to_join(addr, timeout, cancel) {
        Ok(rtt_ms) => Ok(ServerAnswer {
            rtt_ms,
            status: status_rx.recv_timeout(STATUS_GRACE).ok().flatten(),
        }),
        Err(problem @ ServerProblem::NoAnswer { .. }) => {
            match status_rx.recv_timeout(STATUS_GRACE).ok().flatten() {
                Some(status) => Err(ServerProblem::JoinUnanswered(status)),
                None => Err(problem),
            }
        }
        Err(problem) => Err(problem),
    }
}

fn resolve(endpoint: &str, cancel: &AtomicBool) -> Result<SocketAddr, ServerProblem> {
    let (tx, rx) = mpsc::channel();
    let name = endpoint.to_owned();
    thread::Builder::new()
        .name("join-check-lookup".to_owned())
        .spawn(move || {
            let found = name
                .to_socket_addrs()
                .map_err(|e| e.to_string())
                .and_then(|mut a| a.next().ok_or_else(|| "the name has no address".to_owned()));
            let _ = tx.send(found);
        })
        .map_err(|e| ServerProblem::Local(e.to_string()))?;
    let deadline = Instant::now() + LOOKUP_TIMEOUT;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ServerProblem::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(found) => return found.map_err(ServerProblem::Lookup),
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(_) => {
                return Err(ServerProblem::Lookup(
                    "looking up the name took too long".to_owned(),
                ));
            }
        }
    }
}

fn ask_to_join(
    addr: SocketAddr,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<u32, ServerProblem> {
    let local = |e: &dyn std::fmt::Display| ServerProblem::Local(e.to_string());
    let bind = if addr.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let sock = UdpSocket::bind(bind).map_err(|e| local(&e))?;
    let (_, eph_pub) = generate_x25519_keypair().map_err(|e| local(&e))?;
    // A throwaway identity: the server answers the first packet the same for anyone.
    let id = PlayerIdentity::generate().map_err(|e| local(&e))?;
    let mut sent: Vec<([u8; 8], Instant)> = Vec::new();
    let mut refused = false;
    let mut buf = [0u8; 512];
    for _ in 0..HELLO_TRIES {
        let random = generate_random_8().map_err(|e| local(&e))?;
        let hello = encode_client_hello(random, eph_pub, id.verifying_key_bytes());
        let at = Instant::now();
        sock.send_to(&hello, addr).map_err(|e| local(&e))?;
        sent.push((random, at));
        let until = at + timeout / HELLO_TRIES;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(ServerProblem::Cancelled);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let slice = left.clamp(Duration::from_millis(1), Duration::from_millis(50));
            sock.set_read_timeout(Some(slice)).map_err(|e| local(&e))?;
            match sock.recv_from(&mut buf) {
                Ok((len, src)) if src == addr => match parse_lmp2_frame(&buf[..len]) {
                    Ok(Lmp2Frame::ServerChallenge { client_random, .. }) => {
                        if let Some((_, at)) = sent.iter().find(|(r, _)| *r == client_random) {
                            return Ok(at.elapsed().as_millis().min(u128::from(u32::MAX)) as u32);
                        }
                    }
                    Err(CryptoError::UnsupportedVersion(theirs)) => {
                        return Err(ServerProblem::Version { theirs });
                    }
                    _ => {}
                },
                // Windows reports an ICMP "port unreachable" on the next receive.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => refused = true,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                _ => thread::sleep(Duration::from_millis(1)),
            }
        }
    }
    Err(ServerProblem::NoAnswer { refused })
}

#[cfg(test)]
mod tests {
    use super::*;
    use americasm_proto::{ServerProfile, encode_discover_response, encode_server_challenge};

    /// A fake server on 127.0.0.1: answers joins, the status request (with `players` of 64),
    /// and can claim another connection version.
    fn server(joins: bool, players: Option<u16>, version: Option<u8>) -> String {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = sock.local_addr().unwrap().to_string();
        sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        thread::spawn(move || {
            let mut buf = [0u8; 512];
            while let Ok((n, src)) = sock.recv_from(&mut buf) {
                match parse_lmp2_frame(&buf[..n]) {
                    Ok(Lmp2Frame::ClientHello { client_random, .. }) if joins => {
                        let mut f =
                            encode_server_challenge(client_random, 1, [2; 32], [3; 32], [4; 32]);
                        if let Some(v) = version {
                            f[5] = v;
                        }
                        let _ = sock.send_to(&f, src);
                    }
                    Ok(Lmp2Frame::Discover { nonce }) => {
                        if let Some(p) = players {
                            let f = encode_discover_response(nonce, ServerProfile::High, p, 64, "Bay");
                            let _ = sock.send_to(&f, src);
                        }
                    }
                    _ => {}
                }
            }
        });
        addr
    }

    fn check(ep: &str) -> Result<ServerAnswer, ServerProblem> {
        check_server(ep, Duration::from_millis(800), &AtomicBool::new(false))
    }

    #[test]
    fn a_server_that_keeps_its_status_private_still_counts_as_answering() {
        let a = check(&server(true, None, None)).unwrap();
        assert_eq!(a.status, None);
        assert!(!a.is_full());
        let a = check(&server(true, Some(7), None)).unwrap();
        assert_eq!(a.status.as_ref().unwrap().players, 7);
        assert!(!a.is_full());
        assert!(check(&server(true, Some(64), None)).unwrap().is_full());
    }

    #[test]
    fn each_problem_is_told_apart_and_explained() {
        let none = check(&server(false, None, None)).unwrap_err();
        assert_eq!(none, ServerProblem::NoAnswer { refused: false });
        assert!(none.text().join_anyway);
        let up = check(&server(false, Some(3), None)).unwrap_err();
        assert!(matches!(&up, ServerProblem::JoinUnanswered(s) if s.max_players == 64));
        assert!(up.text().details.contains("3 of 64 players"));
        let other = check(&server(true, None, Some(9))).unwrap_err();
        assert_eq!(other, ServerProblem::Version { theirs: 9 });
        assert!(!other.text().join_anyway);
        assert!(matches!(
            check("no-such-host.invalid:30120"),
            Err(ServerProblem::Lookup(_))
        ));
    }

    #[test]
    fn cancelling_stops_the_check_early() {
        let ep = server(false, None, None);
        let t = Instant::now();
        let r = check_server(&ep, Duration::from_secs(30), &AtomicBool::new(true));
        assert_eq!(r, Err(ServerProblem::Cancelled));
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}

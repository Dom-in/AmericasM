//! Ed25519-signed server information reports (`POST /v1/server-info` on `americasm-masterlist`).
//!
//! A dedicated server sends one report whenever its resources start/stop or players join/leave
//! (and at least every [`SERVER_INFO_REFRESH_SECS`] so the directory knows the data is current).
//! The report is signed with the same identity as the server's heartbeat, so one server can never
//! publish or overwrite another server's resource or player list.
//!
//! A server puts real player names in the report only when its owner set `sv_privacy_player
//! false`. Otherwise every entry is already `"Player"` before signing, so names never leave the
//! server. When the heartbeat also sets `privacy_players`, the masterlist replaces names too.

use crate::browser::{
    HEARTBEAT_MAX_SKEW_SECS, JsonReader, decode_hex_fixed, encode_hex, push_json_str, push_kv_str,
};
use crate::identity::{PlayerIdentity, PlayerIdentityId, verify_ed25519_strict};

/// Maximum resources accepted in one report.
pub const MAX_SERVER_INFO_RESOURCES: usize = 1024;
/// Maximum connected players accepted in one report.
pub const MAX_SERVER_INFO_PLAYERS: usize = 2048;
/// Maximum resource name length in bytes.
pub const MAX_SERVER_INFO_RESOURCE_NAME_LEN: usize = 64;
/// Maximum player name length in bytes.
pub const MAX_SERVER_INFO_PLAYER_NAME_LEN: usize = 64;
/// How often a server should re-send its report even when nothing changed.
pub const SERVER_INFO_REFRESH_SECS: u64 = 60;
/// Minimum seconds between two accepted reports from one server.
pub const SERVER_INFO_MIN_INTERVAL_SECS: u64 = 2;

/// State of one resource as reported by the server.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReportedResource {
    pub name: String,
    pub started: bool,
}

/// Signed snapshot of a server's active resources and connected players.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerInfoReport {
    pub server_id: String,
    pub ed25519_pub_hex: String,
    pub timestamp_unix: u64,
    pub resources: Vec<ReportedResource>,
    /// Usernames of every connected player, one entry per player.
    pub players: Vec<String>,
    pub signature_hex: String,
}

impl ServerInfoReport {
    /// Builds and signs a report with the server's Ed25519 identity.
    pub fn sign(
        identity: &PlayerIdentity,
        resources: Vec<ReportedResource>,
        players: Vec<String>,
        timestamp_unix: u64,
    ) -> Self {
        let pubkey = identity.verifying_key_bytes();
        let server_id = identity.id().as_str().to_owned();
        let digest = report_digest(&server_id, &pubkey, timestamp_unix, &resources, &players);
        let sig = identity.sign(&digest);
        Self {
            server_id,
            ed25519_pub_hex: encode_hex(&pubkey),
            timestamp_unix,
            resources,
            players,
            signature_hex: encode_hex(&sig),
        }
    }

    /// Checks limits, the `cta:` ID derivation, timestamp skew and the Ed25519 signature.
    pub fn verify(&self, now_unix: u64) -> Result<(), &'static str> {
        if self.resources.len() > MAX_SERVER_INFO_RESOURCES {
            return Err("too many resources");
        }
        if self.players.len() > MAX_SERVER_INFO_PLAYERS {
            return Err("too many players");
        }
        if self
            .resources
            .iter()
            .any(|r| !is_valid_resource_name(&r.name))
        {
            return Err("invalid resource name");
        }
        if self
            .players
            .iter()
            .any(|p| p.len() > MAX_SERVER_INFO_PLAYER_NAME_LEN)
        {
            return Err("player name too long");
        }
        if now_unix.abs_diff(self.timestamp_unix) > HEARTBEAT_MAX_SKEW_SECS {
            return Err("report timestamp outside allowed skew window");
        }
        let pubkey =
            decode_hex_fixed::<32>(&self.ed25519_pub_hex).ok_or("invalid ed25519_pub_hex")?;
        let sig = decode_hex_fixed::<64>(&self.signature_hex).ok_or("invalid signature_hex")?;
        let derived_id = PlayerIdentityId::from_pubkey(&pubkey);
        if !derived_id.as_str().eq_ignore_ascii_case(&self.server_id) {
            return Err("server_id does not match ed25519 public key");
        }
        let digest = report_digest(
            derived_id.as_str(),
            &pubkey,
            self.timestamp_unix,
            &self.resources,
            &self.players,
        );
        if !verify_ed25519_strict(&pubkey, &digest, &sig) {
            return Err("invalid Ed25519 report signature");
        }
        Ok(())
    }

    /// Serializes this report to compact JSON.
    pub fn to_json(&self) -> String {
        let mut out =
            String::with_capacity(256 + self.resources.len() * 40 + self.players.len() * 24);
        out.push('{');
        push_kv_str(&mut out, "server_id", &self.server_id, true);
        push_kv_str(&mut out, "ed25519_pub_hex", &self.ed25519_pub_hex, false);
        out.push_str(&format!(
            ",\"timestamp_unix\":{},\"resources\":[",
            self.timestamp_unix
        ));
        for (i, r) in self.resources.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push('{');
            push_kv_str(&mut out, "name", &r.name, true);
            push_kv_str(
                &mut out,
                "state",
                if r.started { "started" } else { "stopped" },
                false,
            );
            out.push('}');
        }
        out.push_str("],\"players\":[");
        for (i, p) in self.players.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            push_json_str(&mut out, p);
        }
        out.push(']');
        push_kv_str(&mut out, "signature_hex", &self.signature_hex, false);
        out.push('}');
        out
    }

    /// Parses a report from JSON. Unknown keys are ignored for forward compatibility.
    pub fn parse_json(text: &str) -> Result<Self, String> {
        let mut p = JsonReader::new(text);
        let mut server_id = String::new();
        let mut ed25519_pub_hex = String::new();
        let mut timestamp_unix = 0u64;
        let mut resources = Vec::new();
        let mut players = Vec::new();
        let mut signature_hex = String::new();
        p.skip_ws();
        p.expect('{')?;
        p.skip_ws();
        if p.peek() != Some('}') {
            loop {
                p.skip_ws();
                let key = p.read_string()?;
                p.skip_ws();
                p.expect(':')?;
                p.skip_ws();
                match key.as_str() {
                    "server_id" => server_id = p.read_string()?,
                    "ed25519_pub_hex" => ed25519_pub_hex = p.read_string()?,
                    "timestamp_unix" => timestamp_unix = p.read_u64()?,
                    "resources" => resources = parse_resources(&mut p)?,
                    "players" => players = parse_players(&mut p)?,
                    "signature_hex" => signature_hex = p.read_string()?,
                    _ => p.skip_value()?,
                }
                p.skip_ws();
                match p.peek() {
                    Some(',') => p.advance(),
                    Some('}') => break,
                    other => return Err(format!("expected ',' or '}}', got {other:?}")),
                }
            }
        }
        p.expect('}')?;
        Ok(Self {
            server_id,
            ed25519_pub_hex,
            timestamp_unix,
            resources,
            players,
            signature_hex,
        })
    }
}

/// Resource names: 1..=64 bytes of `A-Z a-z 0-9 _ - . [ ] /` (resource folder names,
/// including bracketed category paths such as `[core]/chat`).
pub fn is_valid_resource_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SERVER_INFO_RESOURCE_NAME_LEN
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'[' | b']' | b'/')
        })
}

fn parse_resources(p: &mut JsonReader<'_>) -> Result<Vec<ReportedResource>, String> {
    let mut out = Vec::new();
    p.expect('[')?;
    p.skip_ws();
    if p.peek() == Some(']') {
        p.advance();
        return Ok(out);
    }
    loop {
        if out.len() >= MAX_SERVER_INFO_RESOURCES {
            return Err("too many resources".to_owned());
        }
        p.skip_ws();
        p.expect('{')?;
        let mut name = String::new();
        let mut started = true;
        p.skip_ws();
        if p.peek() != Some('}') {
            loop {
                p.skip_ws();
                let key = p.read_string()?;
                p.skip_ws();
                p.expect(':')?;
                p.skip_ws();
                match key.as_str() {
                    "name" => name = p.read_string()?,
                    "state" => {
                        started = match p.read_string()?.to_ascii_lowercase().as_str() {
                            "started" | "starting" => true,
                            "stopped" | "stopping" => false,
                            _ => return Err("resource state must be started or stopped".to_owned()),
                        }
                    }
                    _ => p.skip_value()?,
                }
                p.skip_ws();
                match p.peek() {
                    Some(',') => p.advance(),
                    Some('}') => break,
                    other => return Err(format!("expected ',' or '}}', got {other:?}")),
                }
            }
        }
        p.expect('}')?;
        out.push(ReportedResource { name, started });
        p.skip_ws();
        match p.peek() {
            Some(',') => p.advance(),
            Some(']') => {
                p.advance();
                return Ok(out);
            }
            other => return Err(format!("expected ',' or ']', got {other:?}")),
        }
    }
}

fn parse_players(p: &mut JsonReader<'_>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    p.expect('[')?;
    p.skip_ws();
    if p.peek() == Some(']') {
        p.advance();
        return Ok(out);
    }
    loop {
        if out.len() >= MAX_SERVER_INFO_PLAYERS {
            return Err("too many players".to_owned());
        }
        p.skip_ws();
        out.push(p.read_string()?);
        p.skip_ws();
        match p.peek() {
            Some(',') => p.advance(),
            Some(']') => {
                p.advance();
                return Ok(out);
            }
            other => return Err(format!("expected ',' or ']', got {other:?}")),
        }
    }
}

fn report_digest(
    server_id: &str,
    pubkey: &[u8; 32],
    timestamp_unix: u64,
    resources: &[ReportedResource],
    players: &[String],
) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(b"LMP2-masterlist-server-info-v1");
    h.update(server_id.as_bytes());
    h.update(pubkey);
    h.update(&timestamp_unix.to_le_bytes());
    h.update(&(resources.len() as u32).to_le_bytes());
    for r in resources {
        h.update(&(r.name.len() as u16).to_le_bytes());
        h.update(r.name.as_bytes());
        h.update(&[u8::from(r.started)]);
    }
    h.update(&(players.len() as u32).to_le_bytes());
    for name in players {
        h.update(&(name.len() as u16).to_le_bytes());
        h.update(name.as_bytes());
    }
    *h.finalize().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn res(name: &str, started: bool) -> ReportedResource {
        ReportedResource {
            name: name.to_owned(),
            started,
        }
    }

    #[test]
    fn report_round_trips_and_verifies() {
        let id = PlayerIdentity::generate().unwrap();
        let report = ServerInfoReport::sign(
            &id,
            vec![res("chat", true), res("[core]/spawn", false)],
            vec!["Dominik".to_owned(), "Al\"ex".to_owned()],
            1_000,
        );
        let parsed = ServerInfoReport::parse_json(&report.to_json()).unwrap();
        assert_eq!(parsed, report);
        parsed.verify(1_010).unwrap();
    }

    #[test]
    fn tampered_or_foreign_report_is_rejected() {
        let id = PlayerIdentity::generate().unwrap();
        let other = PlayerIdentity::generate().unwrap();
        let mut report = ServerInfoReport::sign(&id, vec![res("chat", true)], vec![], 1_000);
        report.players.push("Injected".to_owned());
        assert_eq!(
            report.verify(1_000),
            Err("invalid Ed25519 report signature")
        );

        let mut foreign = ServerInfoReport::sign(&other, vec![], vec![], 1_000);
        foreign.server_id = id.id().as_str().to_owned();
        assert_eq!(
            foreign.verify(1_000),
            Err("server_id does not match ed25519 public key")
        );

        let stale = ServerInfoReport::sign(&id, vec![], vec![], 1_000);
        assert!(stale.verify(1_000 + HEARTBEAT_MAX_SKEW_SECS + 1).is_err());
    }

    #[test]
    fn resource_names_are_restricted() {
        assert!(is_valid_resource_name("es_extended"));
        assert!(is_valid_resource_name("[qb]/qb-core"));
        assert!(!is_valid_resource_name(""));
        assert!(!is_valid_resource_name("<script>"));
        assert!(!is_valid_resource_name(&"a".repeat(65)));
    }
}

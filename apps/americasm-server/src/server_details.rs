//! Signed server details for the masterlist: every resource with its state, the player list and
//! the privacy settings. Sent next to the heartbeat as `POST <masterlist>/v1/server-details`.
//!
//! The body is JSON (see [`details_json`]); the `X-AmericasM-Signature` header holds the
//! hex Ed25519 signature, by the same key as the heartbeat, of
//! `BLAKE3("LMP2-masterlist-details-v1" || body)`. The masterlist checks it against the
//! `ed25519_pub_hex` it already knows for `server_id`. `docs/MASTERLIST_API.md` describes it.
//!
//! What it holds:
//! - `resources`: every resource the server found, each `started` or `stopped`. Always sent: a
//!   server can't hide its resources.
//! - `players`: id and name of each connected player; every name is "Player" with
//!   `privacy_player`.
//! - `privacy`: `hide_endpoint` (`privacy`) tells the site not to show the address it got in
//!   the heartbeat, `hide_player_names` (`privacy_player`) that the names are placeholders.

use americasm_proto::PlayerIdentity;

use crate::web_api::{PRIVATE_PLAYER_NAME, push_json_str};

/// Path below the masterlist base URL.
pub const DETAILS_PATH: &str = "/v1/server-details";
/// Header carrying the signature.
pub const SIGNATURE_HEADER: &str = "X-AmericasM-Signature";
/// Domain separation for the signed digest.
pub const SIGNING_DOMAIN: &[u8] = b"LMP2-masterlist-details-v1";
/// Most resources and players listed (the counts stay exact).
pub const MAX_LISTED_RESOURCES: usize = 1024;
pub const MAX_LISTED_PLAYERS: usize = 1024;
/// Longest resource or player name sent; longer ones are cut at a character boundary.
pub const MAX_NAME_LEN: usize = 64;

/// One resource the server found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceState {
    pub name: String,
    pub started: bool,
}

/// What the details report says, read from the running server.
#[derive(Clone, Debug, Default)]
pub struct ServerDetails {
    pub server_id: String,
    pub ed25519_pub_hex: String,
    pub timestamp_unix: u64,
    pub hide_endpoint: bool,
    pub hide_player_names: bool,
    pub resources: Vec<ResourceState>,
    /// `(player id, name)` of each connected player.
    pub players: Vec<(u32, String)>,
    pub max_players: u16,
}

/// A body and its signature, ready to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedDetails {
    pub body: String,
    pub signature_hex: String,
}

fn cut(name: &str) -> &str {
    if name.len() <= MAX_NAME_LEN {
        return name;
    }
    let mut end = MAX_NAME_LEN;
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// The JSON body. Resources are sorted by name and players by id, so the same state always gives
/// the same bytes.
pub fn details_json(d: &ServerDetails) -> String {
    let mut resources: Vec<&ResourceState> = d.resources.iter().collect();
    resources.sort_by(|a, b| a.name.cmp(&b.name));
    let mut players: Vec<&(u32, String)> = d.players.iter().collect();
    players.sort_by_key(|(id, _)| *id);

    let mut out = String::with_capacity(256 + resources.len() * 48 + players.len() * 40);
    out.push_str("{\"server_id\":");
    push_json_str(&mut out, &d.server_id);
    out.push_str(",\"ed25519_pub_hex\":");
    push_json_str(&mut out, &d.ed25519_pub_hex);
    out.push_str(&format!(",\"timestamp_unix\":{}", d.timestamp_unix));
    out.push_str(&format!(
        ",\"privacy\":{{\"hide_endpoint\":{},\"hide_player_names\":{}}}",
        d.hide_endpoint, d.hide_player_names
    ));
    out.push_str(&format!(
        ",\"resource_count\":{},\"resources\":[",
        resources.len()
    ));
    for (i, r) in resources.iter().take(MAX_LISTED_RESOURCES).enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"name\":");
        push_json_str(&mut out, cut(&r.name));
        out.push_str(if r.started {
            ",\"state\":\"started\"}"
        } else {
            ",\"state\":\"stopped\"}"
        });
    }
    out.push_str(&format!(
        "],\"player_count\":{},\"max_players\":{},\"players\":[",
        players.len(),
        d.max_players
    ));
    for (i, (id, name)) in players.iter().take(MAX_LISTED_PLAYERS).enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("{{\"id\":{id},\"name\":"));
        let shown = if d.hide_player_names {
            PRIVATE_PLAYER_NAME
        } else {
            cut(name)
        };
        push_json_str(&mut out, shown);
        out.push('}');
    }
    out.push_str("]}");
    out
}

/// What the signature covers.
pub fn signing_digest(body: &[u8]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(SIGNING_DOMAIN);
    h.update(body);
    *h.finalize().as_bytes()
}

/// Builds the body and signs it with the server's identity.
pub fn sign(identity: &PlayerIdentity, details: &ServerDetails) -> SignedDetails {
    let body = details_json(details);
    let signature = identity.sign(&signing_digest(body.as_bytes()));
    SignedDetails {
        body,
        signature_hex: signature.iter().map(|b| format!("{b:02x}")).collect(),
    }
}

/// Checks a received body against its signature, as the masterlist does.
pub fn verify(pubkey: &[u8; 32], body: &[u8], signature_hex: &str) -> bool {
    let Some(sig) = decode_hex_64(signature_hex) else {
        return false;
    };
    americasm_proto::verify_ed25519_strict(pubkey, &signing_digest(body), &sig)
}

fn decode_hex_64(s: &str) -> Option<[u8; 64]> {
    if s.len() != 128 {
        return None;
    }
    let mut out = [0u8; 64];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(hide_names: bool) -> ServerDetails {
        ServerDetails {
            server_id: "cta:abc".to_owned(),
            ed25519_pub_hex: "00ff".to_owned(),
            timestamp_unix: 1_700_000_000,
            hide_endpoint: true,
            hide_player_names: hide_names,
            resources: vec![
                ResourceState {
                    name: "zeta".to_owned(),
                    started: false,
                },
                ResourceState {
                    name: "alpha \"q\"".to_owned(),
                    started: true,
                },
            ],
            players: vec![(7, "Ann".to_owned()), (3, "Bob".to_owned())],
            max_players: 48,
        }
    }

    #[test]
    fn the_body_is_sorted_and_hides_names_only_when_asked() {
        assert_eq!(
            details_json(&sample(false)),
            "{\"server_id\":\"cta:abc\",\"ed25519_pub_hex\":\"00ff\",\"timestamp_unix\":1700000000,\
             \"privacy\":{\"hide_endpoint\":true,\"hide_player_names\":false},\
             \"resource_count\":2,\"resources\":[{\"name\":\"alpha \\\"q\\\"\",\"state\":\"started\"},\
             {\"name\":\"zeta\",\"state\":\"stopped\"}],\"player_count\":2,\"max_players\":48,\
             \"players\":[{\"id\":3,\"name\":\"Bob\"},{\"id\":7,\"name\":\"Ann\"}]}"
        );
        let hidden = details_json(&sample(true));
        assert!(hidden.contains(
            "\"players\":[{\"id\":3,\"name\":\"Player\"},{\"id\":7,\"name\":\"Player\"}]"
        ));
        assert!(!hidden.contains("Bob") && !hidden.contains("Ann"));
        // Resources are listed whatever the privacy settings.
        assert!(hidden.contains("\"resource_count\":2"));
    }

    #[test]
    fn long_names_are_cut_and_long_lists_keep_their_count() {
        let mut d = sample(false);
        d.players = (0..(MAX_LISTED_PLAYERS as u32 + 5))
            .map(|i| (i, "é".repeat(40)))
            .collect();
        let body = details_json(&d);
        assert!(body.contains(&format!("\"player_count\":{}", MAX_LISTED_PLAYERS + 5)));
        assert_eq!(body.matches("{\"id\":").count(), MAX_LISTED_PLAYERS);
        assert!(body.contains(&format!("\"name\":\"{}\"", "é".repeat(32))));
    }

    #[test]
    fn a_signed_body_verifies_and_any_change_breaks_it() {
        let identity = PlayerIdentity::generate().unwrap();
        let signed = sign(&identity, &sample(false));
        let key = identity.verifying_key_bytes();
        assert!(verify(&key, signed.body.as_bytes(), &signed.signature_hex));
        let tampered = signed.body.replace("Bob", "Bot");
        assert!(!verify(&key, tampered.as_bytes(), &signed.signature_hex));
        assert!(!verify(&key, signed.body.as_bytes(), "00"));
        let other = PlayerIdentity::generate().unwrap();
        assert!(!verify(
            &other.verifying_key_bytes(),
            signed.body.as_bytes(),
            &signed.signature_hex
        ));
    }
}

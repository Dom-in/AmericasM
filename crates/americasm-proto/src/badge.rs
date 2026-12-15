//! Platform badges: a mark next to a player's name that no server or script can grant,
//! copy or remove from another player.
//!
//! A badge is a certificate from the AmericasM badge authority. The authority signs the
//! holder's identity hash (`blake3(pubkey)[0..16]`), the badge kind and an expiry. The
//! certificate itself names nobody: it only works together with the holder's identity key.
//!
//! On every server the holder signs a short proof that binds the certificate to that server's
//! authenticated Ed25519 key, the holder's current `PlayerId` and the current time. The server
//! relays the proof as an engine event that scripts never see. Every client checks the
//! authority signature, the holder signature, the server key, the player id and the age itself,
//! so a server can only drop a badge, never put one on someone else.
//!
//! ```text
//! cert  = sign_authority("americasm.badge.cert.v1"  || id_hash[16] || kind || expires_le64)
//! proof = sign_holder   ("americasm.badge.proof.v1" || server_pub[32] || player_id_le16
//!                          || issued_at_le64 || kind || expires_le64 || cert_sig[64])
//! ```

use crate::identity::{PlayerIdentity, verify_ed25519_strict};
use crate::types::PlayerId;

/// Engine `NetEvent` carrying a badge proof (client -> server, then server -> clients).
pub const EVENT_PLAYER_BADGE: &str = "__americasm:badge";

/// Public key of the AmericasM badge authority. Only certificates it signed are shown.
pub const BADGE_AUTHORITY_PUBKEY: [u8; 32] = [
    0xc2, 0xcb, 0x37, 0xd7, 0x3c, 0xd0, 0x94, 0xa9, 0xa6, 0x83, 0x2d, 0x22, 0x16, 0x0c, 0xb4, 0x6e,
    0x53, 0x62, 0x6d, 0xbe, 0xff, 0xd9, 0xc9, 0x04, 0xee, 0xb2, 0xe3, 0x75, 0x31, 0x90, 0xbd, 0x8f,
];

/// File next to `identity.key` that holds the hex certificate, if this player has a badge.
pub const BADGE_CERT_FILE: &str = "badge.cert";

/// The holder re-signs the proof this often so a recorded proof soon goes stale.
pub const BADGE_PROOF_REFRESH_SECS: u64 = 300;
/// Oldest proof a client still accepts (covers one missed refresh and clock drift).
pub const BADGE_PROOF_MAX_AGE_SECS: u64 = 900;
/// How far in the future a proof may be dated (the viewer's clock may run slow).
pub const BADGE_PROOF_MAX_FUTURE_SECS: u64 = 300;

const CERT_DOMAIN: &[u8] = b"americasm.badge.cert.v1";
const PROOF_DOMAIN: &[u8] = b"americasm.badge.proof.v1";
const WIRE_VERSION: u8 = 1;
const CERT_LEN: usize = 1 + 8 + 64;
/// Encoded proof size in bytes.
pub const BADGE_PROOF_LEN: usize = 1 + 2 + 8 + 32 + CERT_LEN + 64;

/// Which badge a player carries. Labels are fixed here, never taken from the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum BadgeKind {
    /// The AmericasM project owner.
    Owner,
    /// AmericasM team member.
    Team,
}

impl BadgeKind {
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::Owner),
            2 => Some(Self::Team),
            _ => None,
        }
    }

    fn to_byte(self) -> u8 {
        match self {
            Self::Owner => 1,
            Self::Team => 2,
        }
    }

    /// Short upper-case name of the badge (logs and tools; never drawn).
    pub fn label(self) -> &'static str {
        match self {
            Self::Owner => "OWNER",
            Self::Team => "TEAM",
        }
    }
}

/// An authority-signed badge certificate (the holder's identity is implied, not stored).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BadgeCert {
    pub kind: BadgeKind,
    pub expires_unix: u64,
    pub authority_sig: [u8; 64],
}

fn cert_message(id_hash: &[u8; 16], kind: u8, expires: u64) -> Vec<u8> {
    let mut m = Vec::with_capacity(CERT_DOMAIN.len() + 16 + 1 + 8);
    m.extend_from_slice(CERT_DOMAIN);
    m.extend_from_slice(id_hash);
    m.push(kind);
    m.extend_from_slice(&expires.to_le_bytes());
    m
}

fn id_hash(pubkey: &[u8; 32]) -> [u8; 16] {
    let mut out = [0u8; 16];
    out.copy_from_slice(&blake3::hash(pubkey).as_bytes()[..16]);
    out
}

impl BadgeCert {
    fn to_bytes(&self) -> [u8; CERT_LEN] {
        let mut out = [0u8; CERT_LEN];
        out[0] = self.kind.to_byte();
        out[1..9].copy_from_slice(&self.expires_unix.to_le_bytes());
        out[9..].copy_from_slice(&self.authority_sig);
        out
    }

    fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() != CERT_LEN {
            return None;
        }
        let kind = BadgeKind::from_byte(b[0])?;
        let expires_unix = u64::from_le_bytes(b[1..9].try_into().ok()?);
        let authority_sig: [u8; 64] = b[9..].try_into().ok()?;
        Some(Self {
            kind,
            expires_unix,
            authority_sig,
        })
    }

    /// Parses the hex text of a `badge.cert` file.
    pub fn from_hex(text: &str) -> Option<Self> {
        let hex = text.trim();
        if hex.len() != CERT_LEN * 2 {
            return None;
        }
        let mut bytes = [0u8; CERT_LEN];
        for (i, out) in bytes.iter_mut().enumerate() {
            *out = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        Self::from_bytes(&bytes)
    }

    /// `true` when the authority issued this certificate to the owner of `holder_pub` and it
    /// has not expired.
    pub fn is_valid_for(&self, holder_pub: &[u8; 32], now_unix: u64) -> bool {
        self.is_valid_under(&BADGE_AUTHORITY_PUBKEY, holder_pub, now_unix)
    }

    fn is_valid_under(&self, authority: &[u8; 32], holder_pub: &[u8; 32], now_unix: u64) -> bool {
        now_unix < self.expires_unix
            && verify_ed25519_strict(
                authority,
                &cert_message(&id_hash(holder_pub), self.kind.to_byte(), self.expires_unix),
                &self.authority_sig,
            )
    }
}

fn proof_message(
    server_pub: &[u8; 32],
    player_id: PlayerId,
    issued_at: u64,
    cert: &BadgeCert,
) -> Vec<u8> {
    let mut m = Vec::with_capacity(PROOF_DOMAIN.len() + 32 + 2 + 8 + CERT_LEN);
    m.extend_from_slice(PROOF_DOMAIN);
    m.extend_from_slice(server_pub);
    m.extend_from_slice(&player_id.raw().to_le_bytes());
    m.extend_from_slice(&issued_at.to_le_bytes());
    m.extend_from_slice(&cert.to_bytes());
    m
}

/// Builds the wire proof for `cert` on the server with key `server_pub`, as `player_id`.
pub fn encode_badge_proof(
    identity: &PlayerIdentity,
    cert: &BadgeCert,
    server_pub: &[u8; 32],
    player_id: PlayerId,
    issued_at: u64,
) -> Vec<u8> {
    let holder_pub = identity.verifying_key_bytes();
    let sig = identity.sign(&proof_message(server_pub, player_id, issued_at, cert));
    let mut out = Vec::with_capacity(BADGE_PROOF_LEN);
    out.push(WIRE_VERSION);
    out.extend_from_slice(&player_id.raw().to_le_bytes());
    out.extend_from_slice(&issued_at.to_le_bytes());
    out.extend_from_slice(&holder_pub);
    out.extend_from_slice(&cert.to_bytes());
    out.extend_from_slice(&sig);
    out
}

/// A proof that passed every check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerifiedBadge {
    pub player_id: PlayerId,
    pub kind: BadgeKind,
    pub issued_at: u64,
}

/// Checks a wire proof against this server's key and the local clock. Returns the player it
/// belongs to and the badge, or `None` for anything forged, replayed elsewhere or stale.
pub fn verify_badge_proof(
    payload: &[u8],
    server_pub: &[u8; 32],
    now_unix: u64,
) -> Option<VerifiedBadge> {
    verify_proof_under(&BADGE_AUTHORITY_PUBKEY, payload, server_pub, now_unix)
}

fn verify_proof_under(
    authority: &[u8; 32],
    payload: &[u8],
    server_pub: &[u8; 32],
    now_unix: u64,
) -> Option<VerifiedBadge> {
    if payload.len() != BADGE_PROOF_LEN || payload[0] != WIRE_VERSION {
        return None;
    }
    let player_id = PlayerId(u16::from_le_bytes(payload[1..3].try_into().ok()?));
    let issued_at = u64::from_le_bytes(payload[3..11].try_into().ok()?);
    let holder_pub: [u8; 32] = payload[11..43].try_into().ok()?;
    let cert = BadgeCert::from_bytes(&payload[43..43 + CERT_LEN])?;
    let sig: [u8; 64] = payload[43 + CERT_LEN..].try_into().ok()?;
    if !player_id.is_valid()
        || issued_at > now_unix.saturating_add(BADGE_PROOF_MAX_FUTURE_SECS)
        || now_unix.saturating_sub(issued_at) > BADGE_PROOF_MAX_AGE_SECS
        || !cert.is_valid_under(authority, &holder_pub, now_unix)
        || !verify_ed25519_strict(
            &holder_pub,
            &proof_message(server_pub, player_id, issued_at, &cert),
            &sig,
        )
    {
        return None;
    }
    Some(VerifiedBadge {
        player_id,
        kind: cert.kind,
        issued_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const NOW: u64 = 1_800_000_000;
    const SERVER: [u8; 32] = [7u8; 32];

    fn authority() -> (SigningKey, [u8; 32]) {
        let key = SigningKey::from_bytes(&[2u8; 32]);
        let public = key.verifying_key().to_bytes();
        (key, public)
    }

    fn cert_for(authority: &SigningKey, holder: &PlayerIdentity, expires: u64) -> BadgeCert {
        let kind = BadgeKind::Owner;
        let msg = cert_message(
            &id_hash(&holder.verifying_key_bytes()),
            kind.to_byte(),
            expires,
        );
        BadgeCert {
            kind,
            expires_unix: expires,
            authority_sig: authority.sign(&msg).to_bytes(),
        }
    }

    #[test]
    fn valid_proof_is_accepted_for_its_player_only() {
        let (key, public) = authority();
        let holder = PlayerIdentity::from_secret_bytes([1u8; 32]);
        let cert = cert_for(&key, &holder, NOW + 86_400);
        let proof = encode_badge_proof(&holder, &cert, &SERVER, PlayerId(3), NOW);
        assert_eq!(proof.len(), BADGE_PROOF_LEN);
        let ok = verify_proof_under(&public, &proof, &SERVER, NOW + 60).expect("valid proof");
        assert_eq!((ok.player_id, ok.kind), (PlayerId(3), BadgeKind::Owner));
        // The shipped authority did not sign this test certificate.
        assert!(verify_badge_proof(&proof, &SERVER, NOW).is_none());
    }

    #[test]
    fn forged_replayed_stale_or_copied_proofs_are_rejected() {
        let (key, public) = authority();
        let holder = PlayerIdentity::from_secret_bytes([1u8; 32]);
        let thief = PlayerIdentity::from_secret_bytes([9u8; 32]);
        let cert = cert_for(&key, &holder, NOW + 86_400);
        let proof = encode_badge_proof(&holder, &cert, &SERVER, PlayerId(3), NOW);
        // Recorded on one server, replayed on another.
        assert!(verify_proof_under(&public, &proof, &[8u8; 32], NOW).is_none());
        // Moved onto another player id.
        let mut moved = proof.clone();
        moved[1..3].copy_from_slice(&4u16.to_le_bytes());
        assert!(verify_proof_under(&public, &moved, &SERVER, NOW).is_none());
        // Too old, or dated too far ahead.
        assert!(
            verify_proof_under(&public, &proof, &SERVER, NOW + BADGE_PROOF_MAX_AGE_SECS + 1)
                .is_none()
        );
        assert!(
            verify_proof_under(
                &public,
                &proof,
                &SERVER,
                NOW - BADGE_PROOF_MAX_FUTURE_SECS - 1
            )
            .is_none()
        );
        // Someone else's key with the owner's certificate.
        let copied = encode_badge_proof(&thief, &cert, &SERVER, PlayerId(3), NOW);
        assert!(verify_proof_under(&public, &copied, &SERVER, NOW).is_none());
        // A certificate from any other key.
        let fake = cert_for(&SigningKey::from_bytes(&[5u8; 32]), &thief, NOW + 86_400);
        let forged = encode_badge_proof(&thief, &fake, &SERVER, PlayerId(3), NOW);
        assert!(verify_proof_under(&public, &forged, &SERVER, NOW).is_none());
        // Expired certificate.
        let old = cert_for(&key, &holder, NOW - 1);
        let expired = encode_badge_proof(&holder, &old, &SERVER, PlayerId(3), NOW);
        assert!(verify_proof_under(&public, &expired, &SERVER, NOW).is_none());
        // Truncated, wrong version, or any flipped byte.
        assert!(verify_proof_under(&public, &proof[..BADGE_PROOF_LEN - 1], &SERVER, NOW).is_none());
        for i in 0..BADGE_PROOF_LEN {
            let mut bad = proof.clone();
            bad[i] ^= 0x01;
            assert!(
                verify_proof_under(&public, &bad, &SERVER, NOW).is_none(),
                "byte {i}"
            );
        }
    }
}

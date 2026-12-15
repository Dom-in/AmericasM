//! Shared NPC (`V3_SHARED_NPCS`, capability bit `1 << 18`) wire types and compact binary codecs.
//!
//! Each client owns up to [`MAX_OWNED_NPCS_PER_PLAYER`] (24) nearest on-foot NPCs within
//! [`SHARED_NPC_SCOPE_RADIUS_M`] (120 m) and streams compact quantized batches to the server.
//! The server enforces monotonic `owner_epoch` fencing (reusing T-008 `EntityAuthority` epochs),
//! migrates ownership on disconnect or out-of-range movement, relays compact quantized snapshots
//! to nearby `V3_SHARED_NPCS` viewers, and routes remote copy damage (`attacker -> server -> owner`).

use crate::codec::CodecError;
use crate::types::{MAX_EVENT_PAYLOAD_LEN, NetEntityId, PlayerId};

/// Maximum on-foot NPCs a single player may simultaneously own and replicate.
pub const MAX_OWNED_NPCS_PER_PLAYER: usize = 24;

/// Maximum spatial replication radius (meters) for shared on-foot NPCs.
pub const SHARED_NPC_SCOPE_RADIUS_M: f32 = 120.0;

/// Distance hysteresis (meters) beyond [`SHARED_NPC_SCOPE_RADIUS_M`] before migrating ownership.
pub const SHARED_NPC_MIGRATION_HYSTERESIS_M: f32 = 15.0;

/// Seconds without an owner update before the server hands a shared NPC to another player or
/// removes it. Clients must forget an NPC they stopped reporting well before this runs out, so
/// they never go back to reporting an id the server has already dropped.
pub const SHARED_NPC_OWNER_STALE_SECS: u64 = 6;

/// Maximum NPC records per unreliable `LocalNpcBatch` packet (fits comfortably within 1200 B MTU).
pub const MAX_NPCS_PER_LOCAL_BATCH: usize = 24;

/// Maximum NPC records per unreliable `CompactNpcSnapshot` packet (fits within 1200 B MTU even
/// when every entry carries full late-join metadata: `12 + 24 * 37 = 900 B <= 1200 B`).
pub const MAX_NPCS_PER_SNAPSHOT_PACKET: usize = 24;

/// Maximum absolute world coordinate accepted for shared NPCs.
pub const MAX_NPC_COORD_ABS: f32 = 16_384.0;

/// Maximum speed (m/s) accepted for on-foot shared NPCs (clamped on quantization).
pub const MAX_NPC_SPEED_MPS: f32 = 40.0;

/// Built-in reliable NetEvent (`server -> owner`) returning server-assigned `NetEntityId` and
/// initial `owner_epoch` for newly discovered local NPCs.
pub const EVENT_LMP3_NPC_ASSIGN: &str = "__americasm:lmp3:npc_assign";

/// Built-in reliable NetEvent (`server -> viewer`) notifying that one or more shared NPCs left
/// scope or were despawned.
pub const EVENT_LMP3_NPC_DESPAWN: &str = "__americasm:lmp3:npc_despawn";

/// Built-in reliable NetEvent (`attacker -> server -> owner`) routing damage dealt to a remote
/// NPC copy so the authoritative owner applies it locally and replicates health/death.
pub const EVENT_LMP3_NPC_DAMAGE: &str = "__americasm:lmp3:npc_dmg";

/// Maximum assignment entries packed into one [`EVENT_LMP3_NPC_ASSIGN`] payload (`2 + 24 * 12 = 290 B`).
pub const MAX_NPC_ASSIGNS_PER_EVENT: usize = 24;

/// Maximum despawn IDs packed into one [`EVENT_LMP3_NPC_DESPAWN`] payload (`2 + 128 * 4 = 514 B`).
pub const MAX_NPC_DESPAWNS_PER_EVENT: usize = 128;

/// 5-bit locomotion & status flags packed into shared NPC wire records.
pub mod npc_flags {
    pub const WALKING: u8 = 1 << 0;
    pub const RUNNING: u8 = 1 << 1;
    pub const RAGDOLL: u8 = 1 << 2;
    pub const DEAD: u8 = 1 << 3;
    pub const COMBAT: u8 = 1 << 4;

    pub const ALL_KNOWN: u8 = WALKING | RUNNING | RAGDOLL | DEAD | COMBAT;
}

/// One owned on-foot NPC reported by a client inside [`LocalNpcBatch`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LocalNpcEntry {
    /// Client-local stable handle/slot identifier (used to bind server-assigned `NetEntityId`).
    pub local_id: u32,
    /// Server-assigned `NetEntityId` (`NetEntityId::NONE` until confirmed by [`EVENT_LMP3_NPC_ASSIGN`]).
    pub net_id: NetEntityId,
    /// Monotonic ownership epoch known by the reporting client (`0` when unassigned).
    pub owner_epoch: u32,
    /// RAGE9 64-bit ped archetype hash (`0` may be omitted on steady updates once assigned).
    pub model: u64,
    /// World position `[x, y, z]` in meters.
    pub pos: [f32; 3],
    /// Facing heading in radians (`-PI..=PI`).
    pub heading: f32,
    /// World velocity `[vx, vy, vz]` in m/s.
    pub vel: [f32; 3],
    /// Normalized ped health (`0..=100`, where `0` = dead).
    pub health: u8,
    /// [`npc_flags`] bitmask (lower 5 bits).
    pub flags: u8,
}

impl Default for LocalNpcEntry {
    fn default() -> Self {
        Self {
            local_id: 0,
            net_id: NetEntityId::NONE,
            owner_epoch: 0,
            model: 0,
            pos: [0.0; 3],
            heading: 0.0,
            vel: [0.0; 3],
            health: 100,
            flags: 0,
        }
    }
}

/// Client -> server unreliable batch of up to [`MAX_NPCS_PER_LOCAL_BATCH`] owned on-foot NPCs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalNpcBatch {
    /// Sender monotonic capture timestamp in milliseconds.
    pub tick_ms: u32,
    pub npcs: Vec<LocalNpcEntry>,
}

/// Server-replicated shared NPC state carried inside `CompactNpcSnapshot`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SharedNpcState {
    pub net_id: NetEntityId,
    /// Current authoritative owner (`PlayerId::NONE` when omitted on compact steady updates).
    pub owner: PlayerId,
    /// Current monotonic ownership epoch (`0` when omitted on compact steady updates).
    pub owner_epoch: u32,
    /// RAGE9 64-bit ped archetype hash (`0` when omitted on compact steady updates).
    pub model: u64,
    pub pos: [f32; 3],
    pub heading: f32,
    pub vel: [f32; 3],
    /// Normalized ped health (`0..=100`).
    pub health: u8,
    /// [`npc_flags`] bitmask (lower 5 bits).
    pub flags: u8,
}

impl Default for SharedNpcState {
    fn default() -> Self {
        Self {
            net_id: NetEntityId::NONE,
            owner: PlayerId::NONE,
            owner_epoch: 0,
            model: 0,
            pos: [0.0; 3],
            heading: 0.0,
            vel: [0.0; 3],
            health: 100,
            flags: 0,
        }
    }
}

/// Server -> owner confirmation binding a client's `local_id` to an authoritative `net_id` + `owner_epoch`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct NpcAssignment {
    pub local_id: u32,
    pub net_id: NetEntityId,
    pub owner_epoch: u32,
}

/// Encodes up to [`MAX_NPC_ASSIGNS_PER_EVENT`] assignments into a reliable [`EVENT_LMP3_NPC_ASSIGN`] payload.
pub fn encode_npc_assignments(items: &[NpcAssignment]) -> Vec<Vec<u8>> {
    if items.is_empty() {
        return Vec::new();
    }
    items
        .chunks(MAX_NPC_ASSIGNS_PER_EVENT)
        .map(|chunk| {
            let mut out = Vec::with_capacity(2 + chunk.len() * 12);
            out.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
            for item in chunk {
                out.extend_from_slice(&item.local_id.to_le_bytes());
                out.extend_from_slice(&item.net_id.raw().to_le_bytes());
                out.extend_from_slice(&item.owner_epoch.to_le_bytes());
            }
            out
        })
        .collect()
}

/// Decodes an [`EVENT_LMP3_NPC_ASSIGN`] payload back into [`NpcAssignment`] records.
pub fn decode_npc_assignments(bytes: &[u8]) -> Option<Vec<NpcAssignment>> {
    if bytes.len() < 2 {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
    if count > MAX_NPC_ASSIGNS_PER_EVENT || bytes.len() != 2 + count * 12 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = 2 + i * 12;
        let local_id = u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?);
        let net_id = NetEntityId(u32::from_le_bytes(bytes[off + 4..off + 8].try_into().ok()?));
        let owner_epoch = u32::from_le_bytes(bytes[off + 8..off + 12].try_into().ok()?);
        if net_id.is_valid() {
            out.push(NpcAssignment {
                local_id,
                net_id,
                owner_epoch,
            });
        }
    }
    Some(out)
}

/// Encodes despawned shared NPC IDs into MTU-safe [`EVENT_LMP3_NPC_DESPAWN`] payloads.
pub fn encode_npc_despawns(ids: &[NetEntityId]) -> Vec<Vec<u8>> {
    if ids.is_empty() {
        return Vec::new();
    }
    ids.chunks(MAX_NPC_DESPAWNS_PER_EVENT)
        .map(|chunk| {
            let mut out = Vec::with_capacity(2 + chunk.len() * 4);
            out.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
            for id in chunk {
                out.extend_from_slice(&id.raw().to_le_bytes());
            }
            out
        })
        .collect()
}

/// Decodes an [`EVENT_LMP3_NPC_DESPAWN`] payload into `NetEntityId`s.
pub fn decode_npc_despawns(bytes: &[u8]) -> Option<Vec<NetEntityId>> {
    if bytes.len() < 2 {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
    if count > MAX_NPC_DESPAWNS_PER_EVENT || bytes.len() != 2 + count * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = 2 + i * 4;
        let id = NetEntityId(u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?));
        if id.is_valid() {
            out.push(id);
        }
    }
    Some(out)
}

/// Reliable damage report (`attacker -> server`) and authoritative forward (`server -> owner`)
/// carried on [`EVENT_LMP3_NPC_DAMAGE`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct NpcDamageWire {
    pub net_id: NetEntityId,
    /// Server-stamped monotonic `owner_epoch` (`0` when sent by attacker; checked by owner).
    pub owner_epoch: u32,
    /// Attacking player ID (populated/verified by server before forwarding to owner).
    pub attacker: PlayerId,
    /// Damage points on the `0..=100` normalized ped health scale (clamped `1..=100` on server).
    pub damage: u8,
    /// RAGE9 weapon / damage cause hash (`0` if unknown / melee).
    pub weapon_hash: u32,
    /// World hit position for server range validation.
    pub hit_pos: [f32; 3],
}

impl NpcDamageWire {
    /// Fixed binary payload length (`4 + 4 + 2 + 1 + 4 + 12 = 27 B`).
    pub const WIRE_LEN: usize = 27;

    pub fn encode(&self) -> Option<Vec<u8>> {
        if !self.net_id.is_valid()
            || !self
                .hit_pos
                .iter()
                .all(|v| v.is_finite() && v.abs() <= MAX_NPC_COORD_ABS)
        {
            return None;
        }
        let mut out = Vec::with_capacity(Self::WIRE_LEN);
        out.extend_from_slice(&self.net_id.raw().to_le_bytes());
        out.extend_from_slice(&self.owner_epoch.to_le_bytes());
        out.extend_from_slice(&self.attacker.raw().to_le_bytes());
        out.push(self.damage);
        out.extend_from_slice(&self.weapon_hash.to_le_bytes());
        for c in self.hit_pos {
            out.extend_from_slice(&c.to_le_bytes());
        }
        debug_assert!(out.len() <= MAX_EVENT_PAYLOAD_LEN);
        Some(out)
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::WIRE_LEN {
            return None;
        }
        let net_id = NetEntityId(u32::from_le_bytes(bytes[0..4].try_into().ok()?));
        if !net_id.is_valid() {
            return None;
        }
        let owner_epoch = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
        let attacker = PlayerId(u16::from_le_bytes(bytes[8..10].try_into().ok()?));
        let damage = bytes[10];
        let weapon_hash = u32::from_le_bytes(bytes[11..15].try_into().ok()?);
        let hit_pos = [
            f32::from_le_bytes(bytes[15..19].try_into().ok()?),
            f32::from_le_bytes(bytes[19..23].try_into().ok()?),
            f32::from_le_bytes(bytes[23..27].try_into().ok()?),
        ];
        if !hit_pos
            .iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_NPC_COORD_ABS)
        {
            return None;
        }
        Some(Self {
            net_id,
            owner_epoch,
            attacker,
            damage,
            weapon_hash,
            hit_pos,
        })
    }
}

// ---------------------------------------------------------------------------
// Quantization Helpers (shared by `codec.rs` for `LocalNpcBatch` & `CompactNpcSnapshot`)
// ---------------------------------------------------------------------------

const POS_XY_OFFSET_M: f32 = 16_384.0;
const POS_Z_OFFSET_M: f32 = 2_048.0;
const POS_SCALE: f32 = 512.0; // 1/512 m ≈ 1.95 mm precision across 32,768 m span
const U24_MAX_F32: f32 = 16_777_215.0;
const VEL_SCALE: f32 = 256.0; // 1/256 m/s ≈ 0.004 m/s precision across ±128 m/s
const VEL_ZERO_EPS_SQ: f32 = 0.05 * 0.05;

/// Packs `[x, y, z]` into 9 bytes (3 × 24-bit unsigned fixed-point @ `1/512 m ≈ 1.95 mm`).
pub fn pack_npc_pos_9b(pos: [f32; 3]) -> Result<[u8; 9], CodecError> {
    if !pos.iter().all(|v| v.is_finite()) {
        return Err(CodecError::NonFiniteFloat);
    }
    let qx = ((pos[0] + POS_XY_OFFSET_M) * POS_SCALE)
        .round()
        .clamp(0.0, U24_MAX_F32) as u32;
    let qy = ((pos[1] + POS_XY_OFFSET_M) * POS_SCALE)
        .round()
        .clamp(0.0, U24_MAX_F32) as u32;
    let qz = ((pos[2] + POS_Z_OFFSET_M) * POS_SCALE)
        .round()
        .clamp(0.0, U24_MAX_F32) as u32;
    Ok([
        (qx & 0xFF) as u8,
        ((qx >> 8) & 0xFF) as u8,
        ((qx >> 16) & 0xFF) as u8,
        (qy & 0xFF) as u8,
        ((qy >> 8) & 0xFF) as u8,
        ((qy >> 16) & 0xFF) as u8,
        (qz & 0xFF) as u8,
        ((qz >> 8) & 0xFF) as u8,
        ((qz >> 16) & 0xFF) as u8,
    ])
}

/// Unpacks 9 bytes produced by [`pack_npc_pos_9b`] back to `[x, y, z]` meters.
pub fn unpack_npc_pos_9b(b: [u8; 9]) -> [f32; 3] {
    let qx = u32::from(b[0]) | (u32::from(b[1]) << 8) | (u32::from(b[2]) << 16);
    let qy = u32::from(b[3]) | (u32::from(b[4]) << 8) | (u32::from(b[5]) << 16);
    let qz = u32::from(b[6]) | (u32::from(b[7]) << 8) | (u32::from(b[8]) << 16);
    [
        (qx as f32) / POS_SCALE - POS_XY_OFFSET_M,
        (qy as f32) / POS_SCALE - POS_XY_OFFSET_M,
        (qz as f32) / POS_SCALE - POS_Z_OFFSET_M,
    ]
}

/// Packs heading in radians into a signed 16-bit integer (`0.0055°` precision).
pub fn pack_npc_heading_i16(rad: f32) -> Result<i16, CodecError> {
    if !rad.is_finite() {
        return Err(CodecError::NonFiniteFloat);
    }
    let mut a = rad % std::f32::consts::TAU;
    if a > std::f32::consts::PI {
        a -= std::f32::consts::TAU;
    } else if a < -std::f32::consts::PI {
        a += std::f32::consts::TAU;
    }
    Ok((a / std::f32::consts::PI * 32_767.0)
        .round()
        .clamp(-32_767.0, 32_767.0) as i16)
}

/// Unpacks a heading quantized by [`pack_npc_heading_i16`] back to radians.
#[inline]
pub fn unpack_npc_heading_i16(q: i16) -> f32 {
    (f32::from(q) / 32_767.0) * std::f32::consts::PI
}

/// Returns `true` when `vel` exceeds the stationary deadband and should be encoded on the wire.
#[inline]
pub fn npc_vel_is_nonzero(vel: [f32; 3]) -> bool {
    vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2] >= VEL_ZERO_EPS_SQ
}

/// Packs velocity `[vx, vy, vz]` into 3 × `i16` (`1/256 m/s` precision, clamped to `±MAX_NPC_SPEED_MPS`).
pub fn pack_npc_vel_6b(vel: [f32; 3]) -> Result<[i16; 3], CodecError> {
    if !vel.iter().all(|v| v.is_finite()) {
        return Err(CodecError::NonFiniteFloat);
    }
    let q = |v: f32| {
        (v.clamp(-MAX_NPC_SPEED_MPS, MAX_NPC_SPEED_MPS) * VEL_SCALE)
            .round()
            .clamp(-32_767.0, 32_767.0) as i16
    };
    Ok([q(vel[0]), q(vel[1]), q(vel[2])])
}

/// Unpacks `[i16; 3]` produced by [`pack_npc_vel_6b`] back to m/s.
#[inline]
pub fn unpack_npc_vel_6b(q: [i16; 3]) -> [f32; 3] {
    [
        f32::from(q[0]) / VEL_SCALE,
        f32::from(q[1]) / VEL_SCALE,
        f32::from(q[2]) / VEL_SCALE,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantized_pos_heading_vel_roundtrip_within_tolerance() {
        let pos = [-4321.125, 8192.375, 42.625];
        let packed = pack_npc_pos_9b(pos).expect("pack pos");
        let unpacked = unpack_npc_pos_9b(packed);
        for i in 0..3 {
            assert!(
                (unpacked[i] - pos[i]).abs() < 0.0025,
                "axis {i}: got {} expected {}",
                unpacked[i],
                pos[i]
            );
        }

        for h in [
            -std::f32::consts::PI,
            -1.234,
            0.0,
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ] {
            let q = pack_npc_heading_i16(h).expect("pack heading");
            let u = unpack_npc_heading_i16(q);
            assert!((u - h).abs() < 0.001, "heading {h} -> {u}");
        }

        let vel = [1.75, -5.25, 0.125];
        let qv = pack_npc_vel_6b(vel).expect("pack vel");
        let uv = unpack_npc_vel_6b(qv);
        for i in 0..3 {
            assert!((uv[i] - vel[i]).abs() < 0.01);
        }
    }

    #[test]
    fn npc_assignments_despawns_and_damage_wire_roundtrip() {
        let assigns = vec![
            NpcAssignment {
                local_id: 101,
                net_id: NetEntityId(500),
                owner_epoch: 1,
            },
            NpcAssignment {
                local_id: 202,
                net_id: NetEntityId(501),
                owner_epoch: 3,
            },
        ];
        let chunks = encode_npc_assignments(&assigns);
        assert_eq!(chunks.len(), 1);
        assert_eq!(decode_npc_assignments(&chunks[0]), Some(assigns));

        let despawns = vec![NetEntityId(500), NetEntityId(501), NetEntityId(502)];
        let dchunks = encode_npc_despawns(&despawns);
        assert_eq!(dchunks.len(), 1);
        assert_eq!(decode_npc_despawns(&dchunks[0]), Some(despawns));

        let dmg = NpcDamageWire {
            net_id: NetEntityId(500),
            owner_epoch: 2,
            attacker: PlayerId(7),
            damage: 35,
            weapon_hash: 0x1B06_D571,
            hit_pos: [12.5, -45.0, 20.25],
        };
        let encoded = dmg.encode().expect("encode dmg");
        assert_eq!(encoded.len(), NpcDamageWire::WIRE_LEN);
        assert_eq!(NpcDamageWire::decode(&encoded), Some(dmg));
    }

    #[test]
    fn reject_invalid_or_non_finite_damage_and_pos() {
        assert!(pack_npc_pos_9b([f32::NAN, 0.0, 0.0]).is_err());
        assert!(pack_npc_heading_i16(f32::INFINITY).is_err());
        let bad = NpcDamageWire {
            net_id: NetEntityId::NONE,
            owner_epoch: 1,
            attacker: PlayerId(1),
            damage: 20,
            weapon_hash: 0,
            hit_pos: [0.0; 3],
        };
        assert!(bad.encode().is_none());
        let nan_dmg = NpcDamageWire {
            net_id: NetEntityId(1),
            hit_pos: [f32::NAN, 0.0, 0.0],
            ..bad
        };
        assert!(nan_dmg.encode().is_none());
    }
}

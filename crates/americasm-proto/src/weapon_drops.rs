//! Server-authoritative ground weapon drops and pickups wire payloads.
//!
//! # Backward-Compatibility & Wire Safety (`_COMMON.md` — Zero Wire Changes)
//!
//! All six `__americasm:weapon_drop:*` messages travel inside standard `ReliableMsg::NetEvent`
//! frames with zero new packet tags, zero schema changes, and zero altered framing:
//! - **New server -> old client** (`spawn`, `remove`, `sync`, `pickup_denied`): old clients decode the
//!   `ReliableMsg::NetEvent` normally, do not match `__americasm:weapon_drop:*` in
//!   `handle_client_events`, and fall through to `ClientResources::dispatch_server_net_event`
//!   where `decode_script_args` safely wraps binary payloads as `ScriptValue::Bytes` and no
//!   script listens for them (zero parse errors, zero crashes, zero disconnects). Initial joins
//!   into buckets with no active drops send zero `sync` frames.
//! - **New client -> old server** (`drop_req`, `pickup_req`): both use `target = EventTarget::Server`
//!   under `__americasm:weapon_drop:*` (NOT `__am:` or `__lmp3:`, so old servers'
//!   `validate_net_event_envelope` never issues `ReservedNamespaceSpoof` strikes or kicks).
//!   `pickup_req` is furthermore never sent unless the server first pushed a drop record.
//! - **New server hardening**: any unexpected client-originated `__americasm:weapon_drop:*` event
//!   (such as spoofed `spawn`/`remove`/`sync` or broadcast targets) is dropped before relay or Lua.

use crate::PlayerId;

/// Client -> server: request to drop the player's currently held weapon onto the ground.
pub const EVENT_WEAPON_DROP_REQUEST: &str = "__americasm:weapon_drop:drop_req";

/// Client -> server: request to pick up a ground weapon drop (`E` pressed within 1.5 m).
pub const EVENT_WEAPON_PICKUP_REQUEST: &str = "__americasm:weapon_drop:pickup_req";

/// Server -> client: one ground weapon drop appeared in the player's routing bucket.
pub const EVENT_WEAPON_DROP_SPAWN: &str = "__americasm:weapon_drop:spawn";

/// Server -> client: one ground weapon drop was picked up, expired, or cleared.
pub const EVENT_WEAPON_DROP_REMOVE: &str = "__americasm:weapon_drop:remove";

/// Server -> client: chunked full active ground-drop list (sent on late join or bucket switch).
pub const EVENT_WEAPON_DROP_SYNC: &str = "__americasm:weapon_drop:sync";

/// Server -> one client: its pickup request was refused and the weapon is still on the ground.
pub const EVENT_WEAPON_PICKUP_DENIED: &str = "__americasm:weapon_drop:pickup_denied";

/// Maximum 3D distance in metres from which a player may pick up a ground weapon drop.
pub const WEAPON_PICKUP_RANGE_M: f32 = 1.5;

/// Maximum distance in metres at which clients draw the small 3D ground tag above a drop.
pub const WEAPON_DROP_TAG_DIST_M: f32 = 12.0;

/// Maximum attachment component hashes attached to a single weapon drop (DoS cap).
pub const MAX_WEAPON_DROP_ATTACHMENTS: usize = 16;

/// Maximum ammo value accepted on a weapon drop.
pub const MAX_WEAPON_DROP_AMMO: u32 = 9_999;

/// Default ground-drop expiry lifetime in seconds (5 minutes).
pub const DEFAULT_WEAPON_DROP_EXPIRY_SECS: u64 = 300;

/// Minimum configurable ground-drop expiry lifetime in seconds.
pub const MIN_WEAPON_DROP_EXPIRY_SECS: u64 = 5;

/// Maximum wire bytes per [`EVENT_WEAPON_DROP_SYNC`] chunk (MTU-safe under `MAX_EVENT_PAYLOAD_LEN`).
pub const MAX_WEAPON_DROP_SYNC_CHUNK_BYTES: usize = 850;

/// Current wire format version for weapon-drop events.
pub const WEAPON_DROP_WIRE_VERSION: u8 = 1;

/// Canonical fallback world prop model name used for ground weapon drops (`prop_cs_box_clothes`,
/// matching the bundled inventory drop prop; clients render it through `EnginePropMirror`).
pub const DEFAULT_WEAPON_DROP_PROP_MODEL_NAME: &str = "prop_cs_box_clothes";

/// Computes the RAGE9 64-bit model key (low 64 bits of MurmurHash3_x64_128, seed 0, lowercase).
#[must_use]
pub fn rage9_model_key_u64(name: &str) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    #[inline]
    fn fmix64(mut k: u64) -> u64 {
        k ^= k >> 33;
        k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^= k >> 33;
        k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    }
    let bytes = name.as_bytes();
    let len = bytes.len();
    let blocks = len / 16;
    let mut h1: u64 = 0;
    let mut h2: u64 = 0;
    let lc = |i: usize| -> u64 { u64::from(bytes[i].to_ascii_lowercase()) };
    for b in 0..blocks {
        let base = b * 16;
        let mut k1 = 0u64;
        let mut k2 = 0u64;
        for j in 0..8 {
            k1 |= lc(base + j) << (j * 8);
            k2 |= lc(base + 8 + j) << (j * 8);
        }
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let tail_base = blocks * 16;
    let rem = len - tail_base;
    let mut k1 = 0u64;
    let mut k2 = 0u64;
    if rem > 8 {
        for j in (8..rem).rev() {
            k2 = (k2 << 8) | lc(tail_base + j);
        }
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
    }
    if rem > 0 {
        for j in (0..rem.min(8)).rev() {
            k1 = (k1 << 8) | lc(tail_base + j);
        }
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
    }
    h1 ^= len as u64;
    h2 ^= len as u64;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix64(h1);
    h2 = fmix64(h2);
    h1.wrapping_add(h2)
}

/// Returns the default 64-bit world prop model key for a dropped weapon.
#[must_use]
pub fn default_weapon_drop_prop_model(_weapon_hash: u32) -> u64 {
    rage9_model_key_u64(DEFAULT_WEAPON_DROP_PROP_MODEL_NAME)
}

/// Sanitizes an attachment hash list: removes zeros, deduplicates preserving order, caps length.
#[must_use]
pub fn sanitize_attachments(raw: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(raw.len().min(MAX_WEAPON_DROP_ATTACHMENTS));
    for &h in raw {
        if h == 0 || out.contains(&h) {
            continue;
        }
        out.push(h);
        if out.len() >= MAX_WEAPON_DROP_ATTACHMENTS {
            break;
        }
    }
    out
}

/// 3D Euclidean distance between two world coordinates, or `f32::INFINITY` if non-finite.
#[must_use]
pub fn distance_3d(a: [f32; 3], b: [f32; 3]) -> f32 {
    if !a.iter().chain(b.iter()).all(|v| v.is_finite()) {
        return f32::INFINITY;
    }
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Returns `true` when `player_pos` is within [`WEAPON_PICKUP_RANGE_M`] (`1.5 m`) of `drop_pos`.
#[must_use]
pub fn is_within_pickup_range(player_pos: [f32; 3], drop_pos: [f32; 3]) -> bool {
    distance_3d(player_pos, drop_pos) <= WEAPON_PICKUP_RANGE_M
}

/// Replicated ground weapon drop record shared between server and clients.
#[derive(Clone, Debug, PartialEq)]
pub struct WeaponDrop {
    /// Server-assigned monotonic drop ID (`>= 1`).
    pub id: u32,
    /// Canonical weapon item/spec hash.
    pub weapon_hash: u32,
    /// Ammo carried by the dropped weapon (`0..=MAX_WEAPON_DROP_AMMO`).
    pub ammo: u32,
    /// Weapon attachment component hashes (at most [`MAX_WEAPON_DROP_ATTACHMENTS`]).
    pub attachments: Vec<u32>,
    /// Authoritative ground position `[x, y, z]`.
    pub position: [f32; 3],
    /// Player who originally dropped this weapon (`PlayerId::NONE` for world/script drops).
    pub owner: PlayerId,
    /// Remaining lifetime in milliseconds at the instant the server sent this record.
    pub ttl_ms: u32,
    /// 64-bit world prop model key rendered by clients via `EnginePropMirror`.
    pub prop_model_hash: u64,
}

impl WeaponDrop {
    /// Fixed byte size of one drop entry excluding attachments (`4+4+4+12+2+4+8+1 = 39 B`).
    const RECORD_BASE_LEN: usize = 39;

    /// Exact encoded byte size of this record inside a sync chunk (without event version header).
    #[must_use]
    pub fn record_wire_len(&self) -> usize {
        Self::RECORD_BASE_LEN + self.attachments.len().min(MAX_WEAPON_DROP_ATTACHMENTS) * 4
    }

    fn encode_record_into(&self, out: &mut Vec<u8>) {
        let attachments = sanitize_attachments(&self.attachments);
        out.extend_from_slice(&self.id.to_le_bytes());
        out.extend_from_slice(&self.weapon_hash.to_le_bytes());
        out.extend_from_slice(&self.ammo.min(MAX_WEAPON_DROP_AMMO).to_le_bytes());
        for c in self.position {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&self.owner.raw().to_le_bytes());
        out.extend_from_slice(&self.ttl_ms.to_le_bytes());
        out.extend_from_slice(&self.prop_model_hash.to_le_bytes());
        out.push(attachments.len() as u8);
        for h in attachments {
            out.extend_from_slice(&h.to_le_bytes());
        }
    }

    fn decode_record(bytes: &[u8]) -> Option<(Self, usize)> {
        if bytes.len() < Self::RECORD_BASE_LEN {
            return None;
        }
        let id = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let weapon_hash = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let ammo = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let f = |at: usize| {
            f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let position = [f(12), f(16), f(20)];
        let owner = PlayerId(u16::from_le_bytes([bytes[24], bytes[25]]));
        let ttl_ms = u32::from_le_bytes([bytes[26], bytes[27], bytes[28], bytes[29]]);
        let prop_model_hash = u64::from_le_bytes([
            bytes[30], bytes[31], bytes[32], bytes[33], bytes[34], bytes[35], bytes[36], bytes[37],
        ]);
        let att_count = usize::from(bytes[38]);
        if id == 0
            || weapon_hash == 0
            || ammo > MAX_WEAPON_DROP_AMMO
            || !position.iter().all(|v| v.is_finite())
            || att_count > MAX_WEAPON_DROP_ATTACHMENTS
        {
            return None;
        }
        let total = Self::RECORD_BASE_LEN + att_count * 4;
        if bytes.len() < total {
            return None;
        }
        let mut attachments = Vec::with_capacity(att_count);
        for i in 0..att_count {
            let off = Self::RECORD_BASE_LEN + i * 4;
            let h = u32::from_le_bytes([
                bytes[off],
                bytes[off + 1],
                bytes[off + 2],
                bytes[off + 3],
            ]);
            if h != 0 {
                attachments.push(h);
            }
        }
        Some((
            Self {
                id,
                weapon_hash,
                ammo,
                attachments,
                position,
                owner,
                ttl_ms,
                prop_model_hash,
            },
            total,
        ))
    }

    /// Encodes a standalone [`EVENT_WEAPON_DROP_SPAWN`] payload.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(1 + self.record_wire_len());
        out.push(WEAPON_DROP_WIRE_VERSION);
        self.encode_record_into(&mut out);
        out
    }

    /// Decodes a standalone [`EVENT_WEAPON_DROP_SPAWN`] payload, rejecting malformed/trailing data.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.first().copied() != Some(WEAPON_DROP_WIRE_VERSION) {
            return None;
        }
        let (drop, consumed) = Self::decode_record(&bytes[1..])?;
        (1 + consumed == bytes.len()).then_some(drop)
    }
}

/// Client -> server request to drop the player's currently held weapon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeaponDropRequest {
    pub weapon_hash: u32,
    pub ammo: u32,
    pub attachments: Vec<u32>,
}

impl WeaponDropRequest {
    const BASE_LEN: usize = 1 + 4 + 4 + 1;

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let attachments = sanitize_attachments(&self.attachments);
        let mut out = Vec::with_capacity(Self::BASE_LEN + attachments.len() * 4);
        out.push(WEAPON_DROP_WIRE_VERSION);
        out.extend_from_slice(&self.weapon_hash.to_le_bytes());
        out.extend_from_slice(&self.ammo.min(MAX_WEAPON_DROP_AMMO).to_le_bytes());
        out.push(attachments.len() as u8);
        for h in attachments {
            out.extend_from_slice(&h.to_le_bytes());
        }
        out
    }

    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < Self::BASE_LEN || bytes[0] != WEAPON_DROP_WIRE_VERSION {
            return None;
        }
        let weapon_hash = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        let ammo = u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]);
        let att_count = usize::from(bytes[9]);
        if weapon_hash == 0
            || ammo > MAX_WEAPON_DROP_AMMO
            || att_count > MAX_WEAPON_DROP_ATTACHMENTS
            || bytes.len() != Self::BASE_LEN + att_count * 4
        {
            return None;
        }
        let mut attachments = Vec::with_capacity(att_count);
        for i in 0..att_count {
            let off = Self::BASE_LEN + i * 4;
            let h = u32::from_le_bytes([
                bytes[off],
                bytes[off + 1],
                bytes[off + 2],
                bytes[off + 3],
            ]);
            if h != 0 {
                attachments.push(h);
            }
        }
        Some(Self {
            weapon_hash,
            ammo,
            attachments,
        })
    }
}

/// Client -> server request to pick up a ground weapon drop (`E` pressed within 1.5 m).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct WeaponPickupRequest {
    pub drop_id: u32,
}

impl WeaponPickupRequest {
    const WIRE_LEN: usize = 1 + 4;

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::WIRE_LEN);
        out.push(WEAPON_DROP_WIRE_VERSION);
        out.extend_from_slice(&self.drop_id.to_le_bytes());
        out
    }

    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::WIRE_LEN || bytes[0] != WEAPON_DROP_WIRE_VERSION {
            return None;
        }
        let drop_id = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        (drop_id != 0).then_some(Self { drop_id })
    }
}

/// Reason a ground weapon drop was removed on the server.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WeaponDropRemoveReason {
    PickedUp = 1,
    Expired = 2,
    Cleared = 3,
}

impl WeaponDropRemoveReason {
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            1 => Some(Self::PickedUp),
            2 => Some(Self::Expired),
            3 => Some(Self::Cleared),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PickedUp => "picked_up",
            Self::Expired => "expired",
            Self::Cleared => "cleared",
        }
    }
}

/// Server -> client notification that a ground weapon drop has been removed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct WeaponDropRemove {
    pub drop_id: u32,
    pub reason: WeaponDropRemoveReason,
    /// Player who won the pickup when `reason == PickedUp`, otherwise `PlayerId::NONE`.
    pub picker_id: PlayerId,
}

impl WeaponDropRemove {
    const WIRE_LEN: usize = 1 + 4 + 1 + 2;

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::WIRE_LEN);
        out.push(WEAPON_DROP_WIRE_VERSION);
        out.extend_from_slice(&self.drop_id.to_le_bytes());
        out.push(self.reason as u8);
        out.extend_from_slice(&self.picker_id.raw().to_le_bytes());
        out
    }

    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::WIRE_LEN || bytes[0] != WEAPON_DROP_WIRE_VERSION {
            return None;
        }
        let drop_id = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        let reason = WeaponDropRemoveReason::from_u8(bytes[5])?;
        let picker_id = PlayerId(u16::from_le_bytes([bytes[6], bytes[7]]));
        (drop_id != 0).then_some(Self {
            drop_id,
            reason,
            picker_id,
        })
    }
}

/// Why the server refused a pickup although the weapon is still there to take.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WeaponPickupDeniedReason {
    /// The server could not save the weapon to the player, so it did not hand it over.
    NotSaved = 1,
    /// The player sits in a vehicle. Weapons are picked up on foot.
    InVehicle = 2,
}

impl WeaponPickupDeniedReason {
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            1 => Some(Self::NotSaved),
            2 => Some(Self::InVehicle),
            _ => None,
        }
    }
}

/// Server -> client notice that a pickup was refused and the drop stays on the ground.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct WeaponPickupDenied {
    pub drop_id: u32,
    pub reason: WeaponPickupDeniedReason,
}

impl WeaponPickupDenied {
    const WIRE_LEN: usize = 1 + 4 + 1;

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::WIRE_LEN);
        out.push(WEAPON_DROP_WIRE_VERSION);
        out.extend_from_slice(&self.drop_id.to_le_bytes());
        out.push(self.reason as u8);
        out
    }

    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::WIRE_LEN || bytes[0] != WEAPON_DROP_WIRE_VERSION {
            return None;
        }
        let drop_id = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        let reason = WeaponPickupDeniedReason::from_u8(bytes[5])?;
        (drop_id != 0).then_some(Self { drop_id, reason })
    }
}

/// One MTU-safe chunk of [`EVENT_WEAPON_DROP_SYNC`] sent to late joiners or on bucket switch.
#[derive(Clone, Debug, PartialEq)]
pub struct WeaponDropSyncChunk {
    /// When `true` (always set on chunk 0), the client replaces its existing ground-drop list.
    pub clear_existing: bool,
    pub drops: Vec<WeaponDrop>,
}

impl WeaponDropSyncChunk {
    const HEADER_LEN: usize = 1 + 1 + 2;

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::HEADER_LEN + self.drops.len() * 48);
        out.push(WEAPON_DROP_WIRE_VERSION);
        out.push(u8::from(self.clear_existing));
        let count = u16::try_from(self.drops.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&count.to_le_bytes());
        for drop in self.drops.iter().take(usize::from(count)) {
            drop.encode_record_into(&mut out);
        }
        out
    }

    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < Self::HEADER_LEN || bytes[0] != WEAPON_DROP_WIRE_VERSION {
            return None;
        }
        let clear_existing = match bytes[1] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let count = usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
        let mut pos = Self::HEADER_LEN;
        let mut drops = Vec::with_capacity(count.min(64));
        for _ in 0..count {
            let (drop, consumed) = WeaponDrop::decode_record(&bytes[pos..])?;
            pos += consumed;
            drops.push(drop);
        }
        (pos == bytes.len()).then_some(Self {
            clear_existing,
            drops,
        })
    }
}

/// Encodes a full ground-drop snapshot into one or more MTU-safe [`EVENT_WEAPON_DROP_SYNC`]
/// payloads (`<= MAX_WEAPON_DROP_SYNC_CHUNK_BYTES` each). Always produces at least one chunk
/// with `clear_existing = true` so empty snapshots still clear stale client drops on bucket switch.
#[must_use]
pub fn encode_weapon_drop_sync_chunks(drops: &[WeaponDrop]) -> Vec<Vec<u8>> {
    if drops.is_empty() {
        return vec![
            WeaponDropSyncChunk {
                clear_existing: true,
                drops: Vec::new(),
            }
            .encode(),
        ];
    }
    let mut chunks = Vec::new();
    let mut current: Vec<WeaponDrop> = Vec::new();
    let mut current_bytes = WeaponDropSyncChunk::HEADER_LEN;
    let mut is_first = true;

    for drop in drops {
        let rec_len = drop.record_wire_len();
        if !current.is_empty() && current_bytes + rec_len > MAX_WEAPON_DROP_SYNC_CHUNK_BYTES {
            chunks.push(
                WeaponDropSyncChunk {
                    clear_existing: is_first,
                    drops: std::mem::take(&mut current),
                }
                .encode(),
            );
            is_first = false;
            current_bytes = WeaponDropSyncChunk::HEADER_LEN;
        }
        current.push(drop.clone());
        current_bytes += rec_len;
    }
    if !current.is_empty() {
        chunks.push(
            WeaponDropSyncChunk {
                clear_existing: is_first,
                drops: current,
            }
            .encode(),
        );
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_weapons::DEFAULT_PISTOL_ITEM;

    fn sample_drop(id: u32) -> WeaponDrop {
        WeaponDrop {
            id,
            weapon_hash: DEFAULT_PISTOL_ITEM,
            ammo: 36,
            attachments: vec![0x1111_2222, 0x3333_4444],
            position: [-5351.25, 3492.75, 66.8],
            owner: PlayerId(7),
            ttl_ms: 295_000,
            prop_model_hash: default_weapon_drop_prop_model(DEFAULT_PISTOL_ITEM),
        }
    }

    #[test]
    fn weapon_drop_spawn_roundtrips_and_rejects_corrupt_payloads() {
        let drop = sample_drop(42);
        let wire = drop.encode();
        assert_eq!(WeaponDrop::decode(&wire), Some(drop.clone()));

        // Wrong version, truncated, trailing bytes, zero id, non-finite pos all rejected.
        let mut bad_ver = wire.clone();
        bad_ver[0] = 99;
        assert_eq!(WeaponDrop::decode(&bad_ver), None);
        assert_eq!(WeaponDrop::decode(&wire[..wire.len() - 1]), None);
        let mut trailing = wire.clone();
        trailing.push(0);
        assert_eq!(WeaponDrop::decode(&trailing), None);

        let mut zero_id = drop.clone();
        zero_id.id = 0;
        assert_eq!(WeaponDrop::decode(&zero_id.encode()), None);

        let mut nan_pos = drop;
        nan_pos.position[1] = f32::NAN;
        assert_eq!(WeaponDrop::decode(&nan_pos.encode()), None);
    }

    #[test]
    fn drop_and_pickup_requests_roundtrip_and_sanitize() {
        let req = WeaponDropRequest {
            weapon_hash: DEFAULT_PISTOL_ITEM,
            ammo: 120,
            attachments: vec![0xAA, 0, 0xAA, 0xBB],
        };
        let decoded = WeaponDropRequest::decode(&req.encode()).expect("valid drop req");
        assert_eq!(decoded.weapon_hash, DEFAULT_PISTOL_ITEM);
        assert_eq!(decoded.ammo, 120);
        assert_eq!(decoded.attachments, vec![0xAA, 0xBB]);

        let zero_req = WeaponDropRequest {
            weapon_hash: 0,
            ammo: 10,
            attachments: Vec::new(),
        };
        assert_eq!(WeaponDropRequest::decode(&zero_req.encode()), None);

        let pickup = WeaponPickupRequest { drop_id: 9 };
        assert_eq!(WeaponPickupRequest::decode(&pickup.encode()), Some(pickup));
        assert_eq!(
            WeaponPickupRequest::decode(&WeaponPickupRequest { drop_id: 0 }.encode()),
            None
        );

        let rem = WeaponDropRemove {
            drop_id: 9,
            reason: WeaponDropRemoveReason::PickedUp,
            picker_id: PlayerId(3),
        };
        assert_eq!(WeaponDropRemove::decode(&rem.encode()), Some(rem));
    }

    #[test]
    fn sync_chunks_stay_mtu_safe_and_reconstruct_full_list() {
        let empty = encode_weapon_drop_sync_chunks(&[]);
        assert_eq!(empty.len(), 1);
        let c0 = WeaponDropSyncChunk::decode(&empty[0]).expect("empty chunk");
        assert!(c0.clear_existing);
        assert!(c0.drops.is_empty());

        let drops: Vec<WeaponDrop> = (1..=45).map(sample_drop).collect();
        let chunks = encode_weapon_drop_sync_chunks(&drops);
        assert!(chunks.len() >= 2, "45 drops must span multiple MTU-safe chunks");
        let mut rebuilt = Vec::new();
        for (idx, raw) in chunks.iter().enumerate() {
            assert!(
                raw.len() <= MAX_WEAPON_DROP_SYNC_CHUNK_BYTES,
                "chunk {idx} exceeded MTU cap: {} bytes",
                raw.len()
            );
            let parsed = WeaponDropSyncChunk::decode(raw).expect("decode sync chunk");
            assert_eq!(parsed.clear_existing, idx == 0);
            rebuilt.extend(parsed.drops);
        }
        assert_eq!(rebuilt, drops);
    }

    #[test]
    fn pickup_range_enforces_exact_1_5_meter_threshold() {
        let origin = [10.0, 20.0, 5.0];
        assert!(is_within_pickup_range([11.5, 20.0, 5.0], origin));
        assert!(!is_within_pickup_range([11.51, 20.0, 5.0], origin));
        assert!(!is_within_pickup_range([f32::NAN, 20.0, 5.0], origin));
    }

    #[test]
    fn rage9_model_key_matches_verified_anchors() {
        assert_eq!(rage9_model_key_u64("tempesta"), 0xC5DF_EB18_0225_A12A);
        assert_eq!(rage9_model_key_u64("coquette4"), 0x96F7_9E5E_3405_B7E9);
        assert_ne!(default_weapon_drop_prop_model(DEFAULT_PISTOL_ITEM), 0);
    }

    #[test]
    fn pickup_denied_roundtrips_and_rejects_corrupt_payloads() {
        for reason in [
            WeaponPickupDeniedReason::NotSaved,
            WeaponPickupDeniedReason::InVehicle,
        ] {
            let denied = WeaponPickupDenied { drop_id: 9, reason };
            let wire = denied.encode();
            assert_eq!(wire.len(), 6);
            assert_eq!(WeaponPickupDenied::decode(&wire), Some(denied));
        }
        let wire = WeaponPickupDenied {
            drop_id: 9,
            reason: WeaponPickupDeniedReason::NotSaved,
        }
        .encode();
        let mut bad_ver = wire.clone();
        bad_ver[0] = 99;
        assert_eq!(WeaponPickupDenied::decode(&bad_ver), None);
        let mut bad_reason = wire.clone();
        bad_reason[5] = 0;
        assert_eq!(WeaponPickupDenied::decode(&bad_reason), None);
        let mut zero_id = wire.clone();
        zero_id[1..5].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(WeaponPickupDenied::decode(&zero_id), None);
        assert_eq!(WeaponPickupDenied::decode(&wire[..5]), None);
        let mut trailing = wire;
        trailing.push(0);
        assert_eq!(WeaponPickupDenied::decode(&trailing), None);
    }
}

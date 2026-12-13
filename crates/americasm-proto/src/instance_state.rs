//! Wire protocol types, capability gating, and client-side generation fencing for
//! independent instance environments (F09) and instance-scoped shared state (F10).
//!
//! # Wire Compatibility
//! - Legacy `LMP2` / older `LMP3` peers never advertise [`CAP_INSTANCE_STATE`].
//! - For F09, servers always deliver the effective per-bucket [`WorldEnvState`] over the
//!   existing [`crate::ReliableMsg::WorldEnvState`] message, so older peers receive accurate
//!   per-instance weather and clock synchronization with zero wire changes.
//! - Capable peers additionally accept [`EVENT_INSTANCE_ENV_SYNC`] carrying
//!   [`InstanceEnvSyncFrame`] (`routing_bucket`, monotonic `generation`, and `WorldEnvState`)
//!   so out-of-order packets from a prior bucket or recycled bucket generation are rejected.

use std::collections::BTreeMap;

use crate::lmp3::Lmp3Capabilities;
use crate::state_bag::{BagValue, MAX_BAG_BYTES_LEN, MAX_BAG_KEY_LEN, MAX_BAG_STR_LEN};
use crate::sync::WorldEnvState;
use crate::types::{EventTarget, PlayerId, ReliableMsg};

/// Raw LMP3 capability bit reserved for generation-fenced instance environments and
/// instance-scoped shared variables (`1 << 7`, next free bit after `COMBAT_SYNC = 1 << 6`).
pub const INSTANCE_STATE_CAP_BIT: u64 = 1 << 7;

/// Capability flag advertised by peers that understand generation-fenced instance env sync
/// and instance-scoped shared variable events.
pub const CAP_INSTANCE_STATE: Lmp3Capabilities =
    Lmp3Capabilities::from_raw(INSTANCE_STATE_CAP_BIT);

/// Server -> client capability-gated `NetEvent` carrying an [`InstanceEnvSyncFrame`].
pub const EVENT_INSTANCE_ENV_SYNC: &str = "__americasm:inst_env:sync";

/// Server -> client capability-gated `NetEvent` carrying an [`InstanceVarDeltaBatch`].
pub const EVENT_INSTANCE_VAR_DELTA: &str = "__americasm:inst_var:delta";

/// Server -> client capability-gated `NetEvent` carrying an [`InstanceVarSnapshotChunk`].
pub const EVENT_INSTANCE_VAR_SNAPSHOT: &str = "__americasm:inst_var:snap";

/// Server -> client capability-gated `NetEvent` carrying an [`InstanceVarClearFrame`].
pub const EVENT_INSTANCE_VAR_CLEAR: &str = "__americasm:inst_var:clear";

/// Client -> server capability-gated `NetEvent` carrying an [`InstanceVarWriteRequest`].
pub const EVENT_INSTANCE_VAR_WRITE: &str = "__americasm:inst_var:write";

/// Maximum wire payload length for a single F10 instance variable `NetEvent` (strictly below
/// `MAX_EVENT_PAYLOAD_LEN = 900` B so every packet fits cleanly in one UDP datagram).
pub const MAX_INSTANCE_VAR_WIRE_PAYLOAD: usize = 880;

/// Maximum entries encoded in a single [`InstanceVarDeltaBatch`] or [`InstanceVarSnapshotChunk`].
pub const MAX_INSTANCE_VARS_PER_FRAME: usize = 32;

/// Maximum instance variables retained client-side for the currently active routing bucket.
pub const MAX_CLIENT_INSTANCE_VARS: usize = 256;

/// Maximum delete tombstones retained client-side for the active routing bucket.
const MAX_CLIENT_INSTANCE_TOMBSTONES: usize = 256;

/// Hard upper bound for a single instance variable value payload in bytes.
pub const MAX_INSTANCE_VAR_VALUE_BYTES: usize = MAX_BAG_BYTES_LEN;

/// Canonical weather preset names accepted by instance environment APIs.
pub const CANONICAL_WEATHER_NAMES: &[&str] = &[
    "EXTRASUNNY",
    "CLEAR",
    "CLOUDS",
    "OVERCAST",
    "RAIN",
    "THUNDER",
    "CLEARING",
    "FOGGY",
    "SMOG",
    "SNOWLIGHT",
    "SNOW",
    "BLIZZARD",
    "XMAS",
    "HALLOWEEN",
    "NEUTRAL",
];

/// Wire format version for [`InstanceEnvSyncFrame`].
const INSTANCE_ENV_FRAME_VERSION: u8 = 1;

/// Exact encoded byte size of an [`InstanceEnvSyncFrame`] (`41` bytes).
pub const INSTANCE_ENV_FRAME_WIRE_LEN: usize = 1 + 4 + 8 + 8 + 3 + 4 + 4 + 4 + 1 + 4;

const ENV_FLAG_FREEZE_CLOCK: u8 = 1 << 0;
const ENV_FLAG_SERVER_POPULATION: u8 = 1 << 1;
const ENV_FLAG_WANTED_POLICE: u8 = 1 << 2;
const ENV_FLAGS_KNOWN_MASK: u8 =
    ENV_FLAG_FREEZE_CLOCK | ENV_FLAG_SERVER_POPULATION | ENV_FLAG_WANTED_POLICE;

/// Returns `true` when a negotiated session capability bitmask includes [`CAP_INSTANCE_STATE`].
#[inline]
pub const fn peer_supports_instance_state(active_caps: Lmp3Capabilities) -> bool {
    active_caps.contains(CAP_INSTANCE_STATE)
}

/// Returns `true` when both `client_caps` and `server_caps` advertise [`CAP_INSTANCE_STATE`].
#[inline]
pub const fn both_peers_support_instance_state(
    client_caps: Lmp3Capabilities,
    server_caps: Lmp3Capabilities,
) -> bool {
    client_caps.contains(CAP_INSTANCE_STATE) && server_caps.contains(CAP_INSTANCE_STATE)
}

/// Computes the canonical ASCII-lowercase Jenkins one-at-a-time (`joaat`) hash for a
/// weather preset name (e.g., `"CLEAR"` -> `0x36a8_3d84`).
#[inline]
pub fn weather_name_hash(name: &str) -> u32 {
    let mut hash: u32 = 0;
    for b in name.bytes() {
        hash = hash.wrapping_add(u32::from(b.to_ascii_lowercase()));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

/// Resolves a canonical weather preset name (case-insensitive, trimmed) to its `joaat` hash.
/// Returns `None` for empty or unknown weather preset names.
pub fn canonical_weather_hash(name: &str) -> Option<u32> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return None;
    }
    CANONICAL_WEATHER_NAMES
        .iter()
        .find(|&&preset| preset.eq_ignore_ascii_case(trimmed))
        .map(|preset| weather_name_hash(preset))
}

/// Normalizes a [`WorldEnvState`] so clock fields wrap cleanly and floats are finite and clamped.
#[inline]
pub fn sanitize_world_env(mut env: WorldEnvState) -> WorldEnvState {
    env.hour %= 24;
    env.minute %= 60;
    env.second %= 60;
    env.transition_pct = if env.transition_pct.is_finite() {
        env.transition_pct.clamp(0.0, 1.0)
    } else {
        0.0
    };
    env.population_density = if env.population_density.is_finite() {
        env.population_density.clamp(0.0, 2.0)
    } else {
        1.0
    };
    env
}

/// Normalizes a [`WorldEnvState`] for wire delivery to a peer, enforcing the 1.1.x crossplay
/// trailing-byte guard (`M2-F09-03` / `CROSSPLAY.md:67`): pre-2.0 strict-EOF decoders reject the
/// conditional 12th byte written when `enable_wanted_police == true`, so legacy peers MUST always
/// receive `enable_wanted_police = false`.
#[inline]
pub fn sanitize_world_env_for_peer(env: WorldEnvState, peer_supports_2_0_env: bool) -> WorldEnvState {
    let mut sanitized = sanitize_world_env(env);
    if !peer_supports_2_0_env {
        sanitized.enable_wanted_police = false;
    }
    sanitized
}

/// Generation- and epoch-fenced per-instance environment synchronization payload sent to
/// capable peers (`CAP_INSTANCE_STATE`).
///
/// - `routing_bucket` and `generation` identify the target bucket and its lifecycle incarnation.
/// - `transition_epoch` is monotonic per player across bucket transitions so a client can
///   atomically accept transitions to any bucket (including returning to lower-generation
///   bucket `0`) while rejecting stale in-flight frames from prior buckets or recycled buckets.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceEnvSyncFrame {
    pub routing_bucket: u32,
    pub generation: u64,
    pub transition_epoch: u64,
    pub env: WorldEnvState,
}

impl InstanceEnvSyncFrame {
    /// Encodes this frame into a new byte vector.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(INSTANCE_ENV_FRAME_WIRE_LEN);
        self.encode_into(&mut out);
        out
    }

    /// Builds a legacy [`ReliableMsg::WorldEnvState`] message with the 1.1.x trailing-byte guard
    /// (`enable_wanted_police = false` when `!peer_supports_2_0_env`).
    #[inline]
    pub fn to_legacy_world_env_msg(&self, peer_supports_2_0_env: bool) -> ReliableMsg {
        ReliableMsg::WorldEnvState(sanitize_world_env_for_peer(
            self.env.clone(),
            peer_supports_2_0_env,
        ))
    }

    /// Builds the wire-appropriate environment message for `player_id`:
    /// - Capable peers (`CAP_INSTANCE_STATE`) receive fenced `EVENT_INSTANCE_ENV_SYNC`.
    /// - Legacy / pre-LMP3 peers receive `ReliableMsg::WorldEnvState` guarded for 1.1.x EOF safety.
    #[inline]
    pub fn to_wire_msg(
        &self,
        player_id: PlayerId,
        negotiated_caps: Lmp3Capabilities,
        peer_supports_2_0_env: bool,
    ) -> ReliableMsg {
        if peer_supports_instance_state(negotiated_caps) {
            ReliableMsg::NetEvent {
                sender_id: PlayerId::SERVER,
                target: EventTarget::Player(player_id),
                name: EVENT_INSTANCE_ENV_SYNC.to_owned(),
                payload: self.encode(),
            }
        } else {
            self.to_legacy_world_env_msg(peer_supports_2_0_env)
        }
    }

    /// Encodes this frame into a caller-provided reusable buffer (zero allocations when
    /// `out.capacity() >= INSTANCE_ENV_FRAME_WIRE_LEN`).
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        let env = sanitize_world_env(self.env.clone());
        let mut flags = 0u8;
        if env.freeze_clock {
            flags |= ENV_FLAG_FREEZE_CLOCK;
        }
        if env.server_controls_population {
            flags |= ENV_FLAG_SERVER_POPULATION;
        }
        if env.enable_wanted_police {
            flags |= ENV_FLAG_WANTED_POLICE;
        }

        out.clear();
        out.reserve(INSTANCE_ENV_FRAME_WIRE_LEN);
        out.push(INSTANCE_ENV_FRAME_VERSION);
        out.extend_from_slice(&self.routing_bucket.to_le_bytes());
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&self.transition_epoch.to_le_bytes());
        out.push(env.hour);
        out.push(env.minute);
        out.push(env.second);
        out.extend_from_slice(&env.weather_hash.to_le_bytes());
        out.extend_from_slice(&env.next_weather_hash.to_le_bytes());
        out.extend_from_slice(&env.transition_pct.to_le_bytes());
        out.push(flags);
        out.extend_from_slice(&env.population_density.to_le_bytes());
    }

    /// Decodes a wire payload, returning `None` on wrong version/length, unknown flags,
    /// out-of-range clock values, or non-finite/out-of-range floats.
    pub fn decode(payload: &[u8]) -> Option<Self> {
        if payload.len() != INSTANCE_ENV_FRAME_WIRE_LEN || payload[0] != INSTANCE_ENV_FRAME_VERSION
        {
            return None;
        }
        let routing_bucket =
            u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
        let generation = u64::from_le_bytes([
            payload[5],
            payload[6],
            payload[7],
            payload[8],
            payload[9],
            payload[10],
            payload[11],
            payload[12],
        ]);
        let transition_epoch = u64::from_le_bytes([
            payload[13],
            payload[14],
            payload[15],
            payload[16],
            payload[17],
            payload[18],
            payload[19],
            payload[20],
        ]);
        let hour = payload[21];
        let minute = payload[22];
        let second = payload[23];
        if hour >= 24 || minute >= 60 || second >= 60 {
            return None;
        }
        let weather_hash =
            u32::from_le_bytes([payload[24], payload[25], payload[26], payload[27]]);
        let next_weather_hash =
            u32::from_le_bytes([payload[28], payload[29], payload[30], payload[31]]);
        let transition_pct =
            f32::from_le_bytes([payload[32], payload[33], payload[34], payload[35]]);
        if !transition_pct.is_finite() || !(0.0..=1.0).contains(&transition_pct) {
            return None;
        }
        let flags = payload[36];
        if (flags & !ENV_FLAGS_KNOWN_MASK) != 0 {
            return None;
        }
        let population_density =
            f32::from_le_bytes([payload[37], payload[38], payload[39], payload[40]]);
        if !population_density.is_finite() || !(0.0..=2.0).contains(&population_density) {
            return None;
        }

        Some(Self {
            routing_bucket,
            generation,
            transition_epoch,
            env: WorldEnvState {
                hour,
                minute,
                second,
                weather_hash,
                next_weather_hash,
                transition_pct,
                freeze_clock: (flags & ENV_FLAG_FREEZE_CLOCK) != 0,
                population_density,
                server_controls_population: (flags & ENV_FLAG_SERVER_POPULATION) != 0,
                enable_wanted_police: (flags & ENV_FLAG_WANTED_POLICE) != 0,
            },
        })
    }
}

/// Client-side generation fence for instance environment updates.
///
/// Ensures that late/in-flight environment updates belonging to an older routing bucket or
/// a recycled bucket's previous generation are dropped cleanly during rapid bucket transitions,
/// including round-trips back to a lower-generation bucket such as global bucket `0`.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientInstanceEnvFence {
    active_bucket: u32,
    active_generation: u64,
    transition_epoch: u64,
    effective_env: WorldEnvState,
    fenced: bool,
}

impl Default for ClientInstanceEnvFence {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientInstanceEnvFence {
    pub fn new() -> Self {
        Self {
            active_bucket: 0,
            active_generation: 0,
            transition_epoch: 0,
            effective_env: WorldEnvState::default(),
            fenced: false,
        }
    }

    /// Resets the fence to a fresh disconnected state.
    pub fn reset(&mut self) {
        self.active_bucket = 0;
        self.active_generation = 0;
        self.transition_epoch = 0;
        self.effective_env = WorldEnvState::default();
        self.fenced = false;
    }

    /// Current routing bucket accepted by the fence.
    #[inline]
    pub const fn active_bucket(&self) -> u32 {
        self.active_bucket
    }

    /// Current instance lifecycle generation accepted for [`Self::active_bucket`].
    #[inline]
    pub const fn active_generation(&self) -> u64 {
        self.active_generation
    }

    /// Monotonic per-player bucket transition epoch.
    #[inline]
    pub const fn transition_epoch(&self) -> u64 {
        self.transition_epoch
    }

    /// Returns `true` once at least one generation+epoch fenced frame has been applied.
    #[inline]
    pub const fn is_fenced(&self) -> bool {
        self.fenced
    }

    /// Most recently accepted effective [`WorldEnvState`].
    #[inline]
    pub const fn effective_env(&self) -> &WorldEnvState {
        &self.effective_env
    }

    /// Applies an authoritative bucket transition from the server (e.g. moving `0 -> 7` or
    /// returning `7 -> 0`). `transition_epoch` is monotonic per player so reordered transitions
    /// are ignored while valid returns to a lower-generation bucket (like bucket `0`) succeed.
    pub fn enter_bucket(
        &mut self,
        routing_bucket: u32,
        generation: u64,
        transition_epoch: u64,
    ) -> bool {
        if self.fenced {
            if transition_epoch < self.transition_epoch {
                return false;
            }
            if transition_epoch == self.transition_epoch
                && routing_bucket == self.active_bucket
                && generation < self.active_generation
            {
                return false;
            }
        }
        self.active_bucket = routing_bucket;
        self.active_generation = generation;
        self.transition_epoch = transition_epoch;
        self.fenced = true;
        true
    }

    /// Applies a capability-gated [`InstanceEnvSyncFrame`] atomically on the wire.
    ///
    /// - Before the first transition/frame (`!self.fenced`), initializes the fence to the frame.
    /// - If `frame.transition_epoch < self.transition_epoch`, rejects as a stale frame from a
    ///   previous bucket before a transition.
    /// - If `frame.transition_epoch > self.transition_epoch`, atomically transitions the fence
    ///   to `(frame.routing_bucket, frame.generation, frame.transition_epoch)` and applies
    ///   `frame.env` (supporting returns to lower-generation buckets such as global bucket `0`
    ///   with zero out-of-band messages required).
    /// - If `frame.transition_epoch == self.transition_epoch`, requires
    ///   `frame.routing_bucket == self.active_bucket` and
    ///   `frame.generation >= self.active_generation` (blocking wrong-bucket packets and
    ///   old-generation recycled bucket packets).
    ///
    /// Returns `Some(&WorldEnvState)` when accepted, or `None` when dropped as stale.
    pub fn apply_fenced_frame(&mut self, frame: InstanceEnvSyncFrame) -> Option<&WorldEnvState> {
        if self.fenced {
            if frame.transition_epoch < self.transition_epoch {
                return None;
            }
            if frame.transition_epoch == self.transition_epoch
                && (frame.routing_bucket != self.active_bucket
                    || frame.generation < self.active_generation)
            {
                return None;
            }
        }
        self.active_bucket = frame.routing_bucket;
        self.active_generation = frame.generation;
        self.transition_epoch = frame.transition_epoch;
        self.effective_env = sanitize_world_env(frame.env);
        self.fenced = true;
        Some(&self.effective_env)
    }

    /// Applies a legacy unfenced `ReliableMsg::WorldEnvState` (used when talking to servers
    /// that did not negotiate [`CAP_INSTANCE_STATE`]).
    pub fn apply_legacy_env(&mut self, env: WorldEnvState) -> &WorldEnvState {
        self.effective_env = sanitize_world_env(env);
        &self.effective_env
    }
}

/// Returns the byte payload size of a [`BagValue`] for quota and wire-limit enforcement.
/// Returns `None` if `value` is a non-finite `BagValue::Float`.
#[inline]
pub fn bag_value_payload_bytes(value: &BagValue) -> Option<usize> {
    match value {
        BagValue::Null => Some(0),
        BagValue::Bool(_) => Some(1),
        BagValue::Int(_) => Some(8),
        BagValue::Float(f) => f.is_finite().then_some(8),
        BagValue::Str(s) => Some(s.len()),
        BagValue::Bytes(b) => Some(b.len()),
    }
}

/// Wire format version for F10 instance variable frames.
const INSTANCE_VAR_WIRE_VERSION: u8 = 1;

const VAR_VAL_NULL: u8 = 0;
const VAR_VAL_BOOL: u8 = 1;
const VAR_VAL_INT: u8 = 2;
const VAR_VAL_FLOAT: u8 = 3;
const VAR_VAL_STR: u8 = 4;
const VAR_VAL_BYTES: u8 = 5;

/// Single instance-scoped key-value mutation with canonical monotonic revision.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceVarEntry {
    pub key: String,
    pub value: BagValue,
    pub revision: u64,
}

impl InstanceVarEntry {
    /// Exact encoded byte size of this entry inside a delta or snapshot frame.
    #[inline]
    pub fn wire_len(&self) -> usize {
        // key_len(2) + key + revision(8) + val_tag(1) + val_body
        let val_body = match &self.value {
            BagValue::Null => 0,
            BagValue::Bool(_) => 1,
            BagValue::Int(_) | BagValue::Float(_) => 8,
            BagValue::Str(s) => 2 + s.len(),
            BagValue::Bytes(b) => 2 + b.len(),
        };
        2 + self.key.len() + 8 + 1 + val_body
    }
}

/// Server -> client generation- and epoch-fenced batch of instance variable mutations.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceVarDeltaBatch {
    pub routing_bucket: u32,
    pub generation: u64,
    pub transition_epoch: u64,
    pub entries: Vec<InstanceVarEntry>,
}

/// Fixed header byte size of [`InstanceVarDeltaBatch`] (`version(1) + bucket(4) + gen(8) + epoch(8) + count(1)`).
pub const INSTANCE_VAR_DELTA_HEADER_LEN: usize = 22;

impl InstanceVarDeltaBatch {
    /// Encodes into a new byte vector, returning `None` if invalid or exceeding
    /// [`MAX_INSTANCE_VAR_WIRE_PAYLOAD`].
    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(64);
        self.encode_into(&mut out).then_some(out)
    }

    /// Encodes into a caller-provided reusable buffer. Returns `false` on validation/MTU failure.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        if self.entries.is_empty() || self.entries.len() > MAX_INSTANCE_VARS_PER_FRAME {
            return false;
        }
        out.clear();
        out.push(INSTANCE_VAR_WIRE_VERSION);
        out.extend_from_slice(&self.routing_bucket.to_le_bytes());
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&self.transition_epoch.to_le_bytes());
        out.push(self.entries.len() as u8);
        for entry in &self.entries {
            if !encode_var_entry(out, entry) || out.len() > MAX_INSTANCE_VAR_WIRE_PAYLOAD {
                out.clear();
                return false;
            }
        }
        true
    }

    /// Decodes a wire payload, returning `None` on malformed or out-of-bounds input.
    pub fn decode(payload: &[u8]) -> Option<Self> {
        if payload.len() < INSTANCE_VAR_DELTA_HEADER_LEN
            || payload.len() > MAX_INSTANCE_VAR_WIRE_PAYLOAD
            || payload[0] != INSTANCE_VAR_WIRE_VERSION
        {
            return None;
        }
        let routing_bucket =
            u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
        let generation = u64::from_le_bytes([
            payload[5],
            payload[6],
            payload[7],
            payload[8],
            payload[9],
            payload[10],
            payload[11],
            payload[12],
        ]);
        let transition_epoch = u64::from_le_bytes([
            payload[13],
            payload[14],
            payload[15],
            payload[16],
            payload[17],
            payload[18],
            payload[19],
            payload[20],
        ]);
        let count = usize::from(payload[21]);
        if count == 0 || count > MAX_INSTANCE_VARS_PER_FRAME {
            return None;
        }
        let mut cursor = INSTANCE_VAR_DELTA_HEADER_LEN;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            entries.push(decode_var_entry(payload, &mut cursor)?);
        }
        if cursor != payload.len() {
            return None;
        }
        Some(Self {
            routing_bucket,
            generation,
            transition_epoch,
            entries,
        })
    }
}

/// Server -> client chunked full snapshot for join or bucket transition synchronization.
///
/// An empty bucket still transmits `chunk_index = 0, total_chunks = 1, entries = []` so the
/// client atomically transitions its generation/epoch fence and clears prior bucket variables.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceVarSnapshotChunk {
    pub routing_bucket: u32,
    pub generation: u64,
    pub transition_epoch: u64,
    pub chunk_index: u16,
    pub total_chunks: u16,
    pub entries: Vec<InstanceVarEntry>,
}

/// Fixed header byte size of [`InstanceVarSnapshotChunk`] (`22 + chunk_index(2) + total_chunks(2)`).
pub const INSTANCE_VAR_SNAPSHOT_HEADER_LEN: usize = 26;

impl InstanceVarSnapshotChunk {
    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(64);
        self.encode_into(&mut out).then_some(out)
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        if self.total_chunks == 0
            || self.chunk_index >= self.total_chunks
            || self.entries.len() > MAX_INSTANCE_VARS_PER_FRAME
        {
            return false;
        }
        out.clear();
        out.push(INSTANCE_VAR_WIRE_VERSION);
        out.extend_from_slice(&self.routing_bucket.to_le_bytes());
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&self.transition_epoch.to_le_bytes());
        out.extend_from_slice(&self.chunk_index.to_le_bytes());
        out.extend_from_slice(&self.total_chunks.to_le_bytes());
        out.push(self.entries.len() as u8);
        for entry in &self.entries {
            if !encode_var_entry(out, entry) || out.len() > MAX_INSTANCE_VAR_WIRE_PAYLOAD {
                out.clear();
                return false;
            }
        }
        true
    }

    pub fn decode(payload: &[u8]) -> Option<Self> {
        if payload.len() < INSTANCE_VAR_SNAPSHOT_HEADER_LEN
            || payload.len() > MAX_INSTANCE_VAR_WIRE_PAYLOAD
            || payload[0] != INSTANCE_VAR_WIRE_VERSION
        {
            return None;
        }
        let routing_bucket =
            u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
        let generation = u64::from_le_bytes([
            payload[5],
            payload[6],
            payload[7],
            payload[8],
            payload[9],
            payload[10],
            payload[11],
            payload[12],
        ]);
        let transition_epoch = u64::from_le_bytes([
            payload[13],
            payload[14],
            payload[15],
            payload[16],
            payload[17],
            payload[18],
            payload[19],
            payload[20],
        ]);
        let chunk_index = u16::from_le_bytes([payload[21], payload[22]]);
        let total_chunks = u16::from_le_bytes([payload[23], payload[24]]);
        let count = usize::from(payload[25]);
        if total_chunks == 0 || chunk_index >= total_chunks || count > MAX_INSTANCE_VARS_PER_FRAME
        {
            return None;
        }
        let mut cursor = INSTANCE_VAR_SNAPSHOT_HEADER_LEN;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            entries.push(decode_var_entry(payload, &mut cursor)?);
        }
        if cursor != payload.len() {
            return None;
        }
        Some(Self {
            routing_bucket,
            generation,
            transition_epoch,
            chunk_index,
            total_chunks,
            entries,
        })
    }
}

/// Server -> client explicit clear/reset directive for an instance's shared variables.
///
/// `clear_revision` establishes a monotonic revision floor on the client so any delayed
/// in-flight delta with `revision <= clear_revision` cannot resurrect cleared keys.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct InstanceVarClearFrame {
    pub routing_bucket: u32,
    pub generation: u64,
    pub transition_epoch: u64,
    pub clear_revision: u64,
}

/// Exact encoded byte size of [`InstanceVarClearFrame`] (`29` bytes).
pub const INSTANCE_VAR_CLEAR_WIRE_LEN: usize = 1 + 4 + 8 + 8 + 8;

impl InstanceVarClearFrame {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(INSTANCE_VAR_CLEAR_WIRE_LEN);
        out.push(INSTANCE_VAR_WIRE_VERSION);
        out.extend_from_slice(&self.routing_bucket.to_le_bytes());
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&self.transition_epoch.to_le_bytes());
        out.extend_from_slice(&self.clear_revision.to_le_bytes());
        out
    }

    pub fn decode(payload: &[u8]) -> Option<Self> {
        if payload.len() != INSTANCE_VAR_CLEAR_WIRE_LEN || payload[0] != INSTANCE_VAR_WIRE_VERSION
        {
            return None;
        }
        Some(Self {
            routing_bucket: u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]),
            generation: u64::from_le_bytes([
                payload[5],
                payload[6],
                payload[7],
                payload[8],
                payload[9],
                payload[10],
                payload[11],
                payload[12],
            ]),
            transition_epoch: u64::from_le_bytes([
                payload[13],
                payload[14],
                payload[15],
                payload[16],
                payload[17],
                payload[18],
                payload[19],
                payload[20],
            ]),
            clear_revision: u64::from_le_bytes([
                payload[21],
                payload[22],
                payload[23],
                payload[24],
                payload[25],
                payload[26],
                payload[27],
                payload[28],
            ]),
        })
    }
}

/// Fixed header byte size of [`InstanceVarWriteRequest`] (`version(1) + bucket(4) + gen(8) + epoch(8)`).
const INSTANCE_VAR_WRITE_HEADER_LEN: usize = 21;

/// Client -> server generation- and epoch-fenced write request (rejected by default unless the
/// server explicitly allowlists the key for client writes).
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceVarWriteRequest {
    pub routing_bucket: u32,
    pub generation: u64,
    pub transition_epoch: u64,
    pub key: String,
    pub value: BagValue,
}

impl InstanceVarWriteRequest {
    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(64);
        self.encode_into(&mut out).then_some(out)
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        if self.key.is_empty() || self.key.len() > MAX_BAG_KEY_LEN {
            return false;
        }
        out.clear();
        out.push(INSTANCE_VAR_WIRE_VERSION);
        out.extend_from_slice(&self.routing_bucket.to_le_bytes());
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&self.transition_epoch.to_le_bytes());
        out.extend_from_slice(&(self.key.len() as u16).to_le_bytes());
        out.extend_from_slice(self.key.as_bytes());
        if !encode_bag_value(out, &self.value) || out.len() > MAX_INSTANCE_VAR_WIRE_PAYLOAD {
            out.clear();
            return false;
        }
        true
    }

    pub fn decode(payload: &[u8]) -> Option<Self> {
        if payload.len() < INSTANCE_VAR_WRITE_HEADER_LEN + 3
            || payload.len() > MAX_INSTANCE_VAR_WIRE_PAYLOAD
            || payload[0] != INSTANCE_VAR_WIRE_VERSION
        {
            return None;
        }
        let routing_bucket =
            u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
        let generation = u64::from_le_bytes([
            payload[5],
            payload[6],
            payload[7],
            payload[8],
            payload[9],
            payload[10],
            payload[11],
            payload[12],
        ]);
        let transition_epoch = u64::from_le_bytes([
            payload[13],
            payload[14],
            payload[15],
            payload[16],
            payload[17],
            payload[18],
            payload[19],
            payload[20],
        ]);
        let mut cursor = INSTANCE_VAR_WRITE_HEADER_LEN;
        let key = decode_str(payload, &mut cursor, MAX_BAG_KEY_LEN)?;
        if key.is_empty() {
            return None;
        }
        let value = decode_bag_value(payload, &mut cursor)?;
        if cursor != payload.len() {
            return None;
        }
        Some(Self {
            routing_bucket,
            generation,
            transition_epoch,
            key,
            value,
        })
    }
}

fn encode_var_entry(out: &mut Vec<u8>, entry: &InstanceVarEntry) -> bool {
    if entry.key.is_empty() || entry.key.len() > MAX_BAG_KEY_LEN {
        return false;
    }
    out.extend_from_slice(&(entry.key.len() as u16).to_le_bytes());
    out.extend_from_slice(entry.key.as_bytes());
    out.extend_from_slice(&entry.revision.to_le_bytes());
    encode_bag_value(out, &entry.value)
}

fn decode_var_entry(payload: &[u8], cursor: &mut usize) -> Option<InstanceVarEntry> {
    let key = decode_str(payload, cursor, MAX_BAG_KEY_LEN)?;
    if key.is_empty() {
        return None;
    }
    let rev_bytes = take_slice(payload, cursor, 8)?;
    let revision = u64::from_le_bytes([
        rev_bytes[0],
        rev_bytes[1],
        rev_bytes[2],
        rev_bytes[3],
        rev_bytes[4],
        rev_bytes[5],
        rev_bytes[6],
        rev_bytes[7],
    ]);
    let value = decode_bag_value(payload, cursor)?;
    Some(InstanceVarEntry {
        key,
        value,
        revision,
    })
}

fn encode_bag_value(out: &mut Vec<u8>, value: &BagValue) -> bool {
    match value {
        BagValue::Null => out.push(VAR_VAL_NULL),
        BagValue::Bool(b) => {
            out.push(VAR_VAL_BOOL);
            out.push(u8::from(*b));
        }
        BagValue::Int(i) => {
            out.push(VAR_VAL_INT);
            out.extend_from_slice(&i.to_le_bytes());
        }
        BagValue::Float(f) => {
            if !f.is_finite() {
                return false;
            }
            out.push(VAR_VAL_FLOAT);
            out.extend_from_slice(&f.to_le_bytes());
        }
        BagValue::Str(s) => {
            if s.len() > MAX_BAG_STR_LEN {
                return false;
            }
            out.push(VAR_VAL_STR);
            out.extend_from_slice(&(s.len() as u16).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        BagValue::Bytes(b) => {
            if b.len() > MAX_BAG_BYTES_LEN {
                return false;
            }
            out.push(VAR_VAL_BYTES);
            out.extend_from_slice(&(b.len() as u16).to_le_bytes());
            out.extend_from_slice(b);
        }
    }
    true
}

fn decode_bag_value(payload: &[u8], cursor: &mut usize) -> Option<BagValue> {
    let tag = take_slice(payload, cursor, 1)?[0];
    match tag {
        VAR_VAL_NULL => Some(BagValue::Null),
        VAR_VAL_BOOL => {
            let b = take_slice(payload, cursor, 1)?[0];
            if b > 1 {
                return None;
            }
            Some(BagValue::Bool(b != 0))
        }
        VAR_VAL_INT => {
            let bytes = take_slice(payload, cursor, 8)?;
            Some(BagValue::Int(i64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ])))
        }
        VAR_VAL_FLOAT => {
            let bytes = take_slice(payload, cursor, 8)?;
            let val = f64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            val.is_finite().then_some(BagValue::Float(val))
        }
        VAR_VAL_STR => Some(BagValue::Str(decode_str(payload, cursor, MAX_BAG_STR_LEN)?)),
        VAR_VAL_BYTES => {
            let len_bytes = take_slice(payload, cursor, 2)?;
            let len = usize::from(u16::from_le_bytes([len_bytes[0], len_bytes[1]]));
            if len > MAX_BAG_BYTES_LEN {
                return None;
            }
            Some(BagValue::Bytes(take_slice(payload, cursor, len)?.to_vec()))
        }
        _ => None,
    }
}

fn take_slice<'a>(payload: &'a [u8], cursor: &mut usize, len: usize) -> Option<&'a [u8]> {
    let end = cursor.checked_add(len)?;
    let slice = payload.get(*cursor..end)?;
    *cursor = end;
    Some(slice)
}

fn decode_str(payload: &[u8], cursor: &mut usize, max_len: usize) -> Option<String> {
    let len_bytes = take_slice(payload, cursor, 2)?;
    let len = usize::from(u16::from_le_bytes([len_bytes[0], len_bytes[1]]));
    if len > max_len {
        return None;
    }
    let raw = take_slice(payload, cursor, len)?;
    std::str::from_utf8(raw).ok().map(str::to_owned)
}

/// Change event emitted by [`ClientInstanceVarStore`] whenever an accepted delta, snapshot,
/// or clear mutates a key in the client's active routing bucket.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientInstanceVarChange {
    pub routing_bucket: u32,
    pub generation: u64,
    pub key: String,
    pub old_value: Option<BagValue>,
    pub new_value: BagValue,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct ClientStoredVar {
    value: BagValue,
    revision: u64,
}

/// Client-side generation- and epoch-fenced store for instance-scoped shared variables (F10).
///
/// Guarantees:
/// - Variables from a departed bucket are cleared immediately on bucket transition.
/// - Delayed in-flight deltas or snapshot chunks from an older `transition_epoch`, a different
///   bucket, or a previous incarnation (`generation < active_generation`) of a reused bucket
///   are strictly rejected.
/// - Per-key revisions apply monotonically with bounded delete tombstones to prevent stale
///   packet resurrection.
#[derive(Clone, Debug, Default)]
pub struct ClientInstanceVarStore {
    active_bucket: u32,
    active_generation: u64,
    transition_epoch: u64,
    min_revision_floor: u64,
    fenced: bool,
    entries: BTreeMap<String, ClientStoredVar>,
    tombstones: BTreeMap<String, u64>,
}

impl ClientInstanceVarStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all state on disconnect.
    pub fn reset(&mut self) {
        self.active_bucket = 0;
        self.active_generation = 0;
        self.transition_epoch = 0;
        self.min_revision_floor = 0;
        self.fenced = false;
        self.entries.clear();
        self.tombstones.clear();
    }

    #[inline]
    pub const fn active_bucket(&self) -> u32 {
        self.active_bucket
    }

    #[inline]
    pub const fn active_generation(&self) -> u64 {
        self.active_generation
    }

    #[inline]
    pub const fn transition_epoch(&self) -> u64 {
        self.transition_epoch
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Reads an instance variable in the currently active routing bucket. Zero heap allocations.
    #[inline]
    pub fn get(&self, key: &str) -> Option<&BagValue> {
        self.entries.get(key).map(|e| &e.value)
    }

    /// Reads `(value, revision)` for a key in the currently active routing bucket.
    #[inline]
    pub fn get_with_revision(&self, key: &str) -> Option<(&BagValue, u64)> {
        self.entries.get(key).map(|e| (&e.value, e.revision))
    }

    /// Iterates all live keys in the active routing bucket in sorted order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// Builds a generation- and epoch-fenced client write request bound to the currently active
    /// bucket incarnation. Returns `None` until the client has received at least one fenced sync.
    pub fn build_write_request(
        &self,
        key: impl Into<String>,
        value: BagValue,
    ) -> Option<InstanceVarWriteRequest> {
        if !self.fenced {
            return None;
        }
        Some(InstanceVarWriteRequest {
            routing_bucket: self.active_bucket,
            generation: self.active_generation,
            transition_epoch: self.transition_epoch,
            key: key.into(),
            value,
        })
    }

    /// Applies an [`InstanceVarSnapshotChunk`], advancing the fence on a newer epoch/generation
    /// (atomically clearing prior bucket variables) and appending accepted change events to `changes`.
    ///
    /// Returns `true` if the chunk was accepted by the fence, or `false` if rejected as stale.
    pub fn apply_snapshot_chunk(
        &mut self,
        chunk: InstanceVarSnapshotChunk,
        changes: &mut Vec<ClientInstanceVarChange>,
    ) -> bool {
        if !self.check_fence(
            chunk.routing_bucket,
            chunk.generation,
            chunk.transition_epoch,
        ) {
            return false;
        }
        let is_fence_advance = !self.fenced
            || chunk.transition_epoch > self.transition_epoch
            || chunk.generation > self.active_generation;

        if is_fence_advance {
            self.clear_entries_with_changes(changes);
            self.active_bucket = chunk.routing_bucket;
            self.active_generation = chunk.generation;
            self.transition_epoch = chunk.transition_epoch;
            self.min_revision_floor = 0;
            self.fenced = true;
        }

        for entry in chunk.entries {
            self.apply_entry(entry, changes);
        }
        true
    }

    /// Applies an [`InstanceVarDeltaBatch`] for the currently active bucket incarnation.
    pub fn apply_delta_batch(
        &mut self,
        batch: InstanceVarDeltaBatch,
        changes: &mut Vec<ClientInstanceVarChange>,
    ) -> bool {
        if !self.check_fence(
            batch.routing_bucket,
            batch.generation,
            batch.transition_epoch,
        ) {
            return false;
        }
        if !self.fenced
            || batch.transition_epoch > self.transition_epoch
            || batch.generation > self.active_generation
        {
            self.clear_entries_with_changes(changes);
            self.active_bucket = batch.routing_bucket;
            self.active_generation = batch.generation;
            self.transition_epoch = batch.transition_epoch;
            self.min_revision_floor = 0;
            self.fenced = true;
        }
        for entry in batch.entries {
            self.apply_entry(entry, changes);
        }
        true
    }

    /// Applies an [`InstanceVarClearFrame`], clearing all stored variables (or advancing the
    /// monotonic `min_revision_floor` to prevent delayed pre-clear deltas from resurrecting keys).
    pub fn apply_clear(
        &mut self,
        frame: InstanceVarClearFrame,
        changes: &mut Vec<ClientInstanceVarChange>,
    ) -> bool {
        if !self.check_fence(
            frame.routing_bucket,
            frame.generation,
            frame.transition_epoch,
        ) {
            return false;
        }
        let is_fence_advance = !self.fenced
            || frame.transition_epoch > self.transition_epoch
            || frame.generation > self.active_generation;
        if is_fence_advance {
            self.clear_entries_with_changes(changes);
            self.active_bucket = frame.routing_bucket;
            self.active_generation = frame.generation;
            self.transition_epoch = frame.transition_epoch;
            self.min_revision_floor = frame.clear_revision;
            self.fenced = true;
            return true;
        }
        // Same bucket/generation/epoch: only clear keys older than `clear_revision`.
        if frame.clear_revision <= self.min_revision_floor {
            return false;
        }
        self.min_revision_floor = frame.clear_revision;
        let active_bucket = self.active_bucket;
        let active_gen = self.active_generation;
        let mut to_remove = Vec::new();
        for (k, v) in &self.entries {
            if v.revision <= frame.clear_revision {
                to_remove.push(k.clone());
            }
        }
        for k in to_remove {
            if let Some(old) = self.entries.remove(&k) {
                changes.push(ClientInstanceVarChange {
                    routing_bucket: active_bucket,
                    generation: active_gen,
                    key: k,
                    old_value: Some(old.value),
                    new_value: BagValue::Null,
                    revision: frame.clear_revision,
                });
            }
        }
        true
    }

    #[inline]
    fn check_fence(&self, routing_bucket: u32, generation: u64, transition_epoch: u64) -> bool {
        if !self.fenced {
            return true;
        }
        if transition_epoch < self.transition_epoch {
            return false;
        }
        if transition_epoch == self.transition_epoch
            && (routing_bucket != self.active_bucket || generation < self.active_generation)
        {
            return false;
        }
        true
    }

    fn clear_entries_with_changes(&mut self, changes: &mut Vec<ClientInstanceVarChange>) {
        let old_bucket = self.active_bucket;
        let old_gen = self.active_generation;
        let prev = std::mem::take(&mut self.entries);
        for (key, stored) in prev {
            changes.push(ClientInstanceVarChange {
                routing_bucket: old_bucket,
                generation: old_gen,
                key,
                old_value: Some(stored.value),
                new_value: BagValue::Null,
                revision: stored.revision,
            });
        }
        self.tombstones.clear();
    }

    fn apply_entry(
        &mut self,
        entry: InstanceVarEntry,
        changes: &mut Vec<ClientInstanceVarChange>,
    ) {
        if entry.revision <= self.min_revision_floor {
            return;
        }
        if let Some(&tomb_rev) = self.tombstones.get(entry.key.as_str())
            && entry.revision <= tomb_rev
        {
            return;
        }
        if let Some(existing) = self.entries.get(entry.key.as_str())
            && entry.revision <= existing.revision
        {
            return;
        }

        if matches!(entry.value, BagValue::Null) {
            let old = self.entries.remove(entry.key.as_str()).map(|s| s.value);
            self.record_tombstone(entry.key.clone(), entry.revision);
            if old.is_some() {
                changes.push(ClientInstanceVarChange {
                    routing_bucket: self.active_bucket,
                    generation: self.active_generation,
                    key: entry.key,
                    old_value: old,
                    new_value: BagValue::Null,
                    revision: entry.revision,
                });
            }
            return;
        }

        if !self.entries.contains_key(entry.key.as_str())
            && self.entries.len() >= MAX_CLIENT_INSTANCE_VARS
        {
            return;
        }
        self.tombstones.remove(entry.key.as_str());
        let old = self
            .entries
            .insert(
                entry.key.clone(),
                ClientStoredVar {
                    value: entry.value.clone(),
                    revision: entry.revision,
                },
            )
            .map(|s| s.value);
        changes.push(ClientInstanceVarChange {
            routing_bucket: self.active_bucket,
            generation: self.active_generation,
            key: entry.key,
            old_value: old,
            new_value: entry.value,
            revision: entry.revision,
        });
    }

    fn record_tombstone(&mut self, key: String, revision: u64) {
        if let Some(prev) = self.tombstones.get_mut(&key) {
            if revision > *prev {
                *prev = revision;
            }
            return;
        }
        if self.tombstones.len() >= MAX_CLIENT_INSTANCE_TOMBSTONES
            && let Some(oldest) = self
                .tombstones
                .iter()
                .min_by_key(|&(_, &rev)| rev)
                .map(|(k, _)| k.clone())
        {
            self.tombstones.remove(&oldest);
        }
        self.tombstones.insert(key, revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_weather_hash_matches_world_env_default() {
        assert_eq!(weather_name_hash("CLEAR"), WorldEnvState::default().weather_hash);
        assert_eq!(canonical_weather_hash("  clear "), Some(0x36a8_3d84));
        assert_eq!(canonical_weather_hash("THUNDER"), Some(weather_name_hash("thunder")));
        assert_eq!(canonical_weather_hash("INVALID_WEATHER"), None);
        assert_eq!(canonical_weather_hash(""), None);
    }

    #[test]
    fn env_sync_frame_round_trips_and_rejects_corrupt_payloads() {
        let frame = InstanceEnvSyncFrame {
            routing_bucket: 42,
            generation: 9,
            transition_epoch: 3,
            env: WorldEnvState {
                hour: 23,
                minute: 45,
                second: 12,
                weather_hash: weather_name_hash("RAIN"),
                next_weather_hash: weather_name_hash("THUNDER"),
                transition_pct: 0.625,
                freeze_clock: true,
                population_density: 0.5,
                server_controls_population: true,
                enable_wanted_police: false,
            },
        };
        let bytes = frame.encode();
        assert_eq!(bytes.len(), INSTANCE_ENV_FRAME_WIRE_LEN);
        assert_eq!(InstanceEnvSyncFrame::decode(&bytes), Some(frame));

        // Corrupt version.
        let mut bad_ver = bytes.clone();
        bad_ver[0] = 99;
        assert_eq!(InstanceEnvSyncFrame::decode(&bad_ver), None);

        // Invalid hour (>= 24).
        let mut bad_hour = bytes.clone();
        bad_hour[21] = 24;
        assert_eq!(InstanceEnvSyncFrame::decode(&bad_hour), None);

        // NaN transition_pct.
        let mut bad_pct = bytes.clone();
        bad_pct[32..36].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(InstanceEnvSyncFrame::decode(&bad_pct), None);

        // Unknown flags bit.
        let mut bad_flags = bytes.clone();
        bad_flags[36] = 0x80;
        assert_eq!(InstanceEnvSyncFrame::decode(&bad_flags), None);

        // Truncated payload.
        assert_eq!(InstanceEnvSyncFrame::decode(&bytes[..bytes.len() - 1]), None);
    }

    #[test]
    fn client_env_fence_rejects_stale_bucket_and_old_generation() {
        let mut fence = ClientInstanceEnvFence::new();
        let stormy = WorldEnvState {
            hour: 2,
            minute: 15,
            weather_hash: weather_name_hash("THUNDER"),
            next_weather_hash: weather_name_hash("THUNDER"),
            ..WorldEnvState::default()
        };
        assert!(
            fence
                .apply_fenced_frame(InstanceEnvSyncFrame {
                    routing_bucket: 7,
                    generation: 5,
                    transition_epoch: 1,
                    env: stormy.clone(),
                })
                .is_some()
        );
        assert_eq!(fence.active_bucket(), 7);
        assert_eq!(fence.active_generation(), 5);
        assert_eq!(fence.transition_epoch(), 1);

        // Stale packet from older generation at same epoch is rejected.
        assert!(
            fence
                .apply_fenced_frame(InstanceEnvSyncFrame {
                    routing_bucket: 7,
                    generation: 4,
                    transition_epoch: 1,
                    env: WorldEnvState::default(),
                })
                .is_none()
        );
        assert_eq!(fence.effective_env(), &stormy);

        // Same epoch & generation but wrong bucket is rejected.
        assert!(
            fence
                .apply_fenced_frame(InstanceEnvSyncFrame {
                    routing_bucket: 8,
                    generation: 5,
                    transition_epoch: 1,
                    env: WorldEnvState::default(),
                })
                .is_none()
        );

        // Wire-only return to global bucket 0 (lower generation 1, newer epoch 2) succeeds
        // atomically without needing any out-of-band enter_bucket call.
        let sunny = WorldEnvState {
            hour: 14,
            minute: 0,
            weather_hash: weather_name_hash("EXTRASUNNY"),
            next_weather_hash: weather_name_hash("EXTRASUNNY"),
            ..WorldEnvState::default()
        };
        assert_eq!(
            fence.apply_fenced_frame(InstanceEnvSyncFrame {
                routing_bucket: 0,
                generation: 1,
                transition_epoch: 2,
                env: sunny.clone(),
            }),
            Some(&sunny)
        );
        assert_eq!(fence.active_bucket(), 0);
        assert_eq!(fence.active_generation(), 1);
        assert_eq!(fence.transition_epoch(), 2);

        // Stale packet from old bucket 7 (old epoch 1) is rejected even though gen 5 > gen 1.
        assert!(
            fence
                .apply_fenced_frame(InstanceEnvSyncFrame {
                    routing_bucket: 7,
                    generation: 5,
                    transition_epoch: 1,
                    env: stormy,
                })
                .is_none()
        );
        // Reordered older transition epoch is rejected.
        assert!(!fence.enter_bucket(7, 5, 1));
    }

    #[test]
    fn capability_gating_keeps_legacy_peers_isolated() {
        let early_2_0_implemented = Lmp3Capabilities::from_raw(0x51);
        let early_2_0_all_known = Lmp3Capabilities::from_raw(0x7F);
        assert!(!peer_supports_instance_state(Lmp3Capabilities::NONE));
        assert!(!peer_supports_instance_state(early_2_0_implemented));
        assert!(!peer_supports_instance_state(early_2_0_all_known));
        assert!(peer_supports_instance_state(Lmp3Capabilities::IMPLEMENTED));
        assert!(peer_supports_instance_state(Lmp3Capabilities::ALL_KNOWN));
        assert!(!both_peers_support_instance_state(
            Lmp3Capabilities::NONE,
            CAP_INSTANCE_STATE
        ));
        assert!(!both_peers_support_instance_state(
            early_2_0_all_known,
            Lmp3Capabilities::IMPLEMENTED
        ));
        assert!(both_peers_support_instance_state(
            CAP_INSTANCE_STATE,
            CAP_INSTANCE_STATE | Lmp3Capabilities::COMBAT_SYNC
        ));
    }

    #[test]
    fn f10_wire_frames_round_trip_and_reject_corrupt_inputs() {
        let delta = InstanceVarDeltaBatch {
            routing_bucket: 7,
            generation: 3,
            transition_epoch: 2,
            entries: vec![
                InstanceVarEntry {
                    key: "phase".into(),
                    value: BagValue::Str("combat".into()),
                    revision: 11,
                },
                InstanceVarEntry {
                    key: "score".into(),
                    value: BagValue::Int(42),
                    revision: 12,
                },
                InstanceVarEntry {
                    key: "removed".into(),
                    value: BagValue::Null,
                    revision: 13,
                },
            ],
        };
        let bytes = delta.encode().expect("valid delta batch");
        assert!(bytes.len() <= MAX_INSTANCE_VAR_WIRE_PAYLOAD);
        assert_eq!(InstanceVarDeltaBatch::decode(&bytes), Some(delta));
        assert_eq!(InstanceVarDeltaBatch::decode(&bytes[..bytes.len() - 1]), None);

        // Non-finite float rejected on encode.
        let bad_float = InstanceVarDeltaBatch {
            routing_bucket: 7,
            generation: 3,
            transition_epoch: 2,
            entries: vec![InstanceVarEntry {
                key: "nan".into(),
                value: BagValue::Float(f64::NAN),
                revision: 14,
            }],
        };
        assert!(bad_float.encode().is_none());

        // Snapshot chunk & clear frame & write request round-trips.
        let snap = InstanceVarSnapshotChunk {
            routing_bucket: 9,
            generation: 4,
            transition_epoch: 5,
            chunk_index: 0,
            total_chunks: 1,
            entries: vec![InstanceVarEntry {
                key: "flag".into(),
                value: BagValue::Bool(true),
                revision: 20,
            }],
        };
        let snap_bytes = snap.encode().expect("valid snapshot");
        assert_eq!(InstanceVarSnapshotChunk::decode(&snap_bytes), Some(snap));

        let clear = InstanceVarClearFrame {
            routing_bucket: 9,
            generation: 4,
            transition_epoch: 5,
            clear_revision: 25,
        };
        let clear_bytes = clear.encode();
        assert_eq!(clear_bytes.len(), INSTANCE_VAR_CLEAR_WIRE_LEN);
        assert_eq!(InstanceVarClearFrame::decode(&clear_bytes), Some(clear));

        let write_req = InstanceVarWriteRequest {
            routing_bucket: 9,
            generation: 4,
            transition_epoch: 5,
            key: "vote".into(),
            value: BagValue::Bytes(vec![1, 2, 3, 4]),
        };
        let req_bytes = write_req.encode().expect("valid write req");
        assert_eq!(InstanceVarWriteRequest::decode(&req_bytes), Some(write_req));
    }

    #[test]
    fn client_instance_var_store_enforces_fencing_and_clear_revision_floor() {
        let mut store = ClientInstanceVarStore::new();
        let mut changes = Vec::new();

        // Join bucket 7 (gen=2, epoch=1).
        assert!(store.apply_snapshot_chunk(
            InstanceVarSnapshotChunk {
                routing_bucket: 7,
                generation: 2,
                transition_epoch: 1,
                chunk_index: 0,
                total_chunks: 1,
                entries: vec![InstanceVarEntry {
                    key: "alarm".into(),
                    value: BagValue::Bool(true),
                    revision: 5,
                }],
            },
            &mut changes,
        ));
        assert_eq!(store.get("alarm"), Some(&BagValue::Bool(true)));
        assert_eq!(changes.len(), 1);

        // Explicit clear at rev 10 wipes "alarm" and sets revision floor to 10.
        changes.clear();
        assert!(store.apply_clear(
            InstanceVarClearFrame {
                routing_bucket: 7,
                generation: 2,
                transition_epoch: 1,
                clear_revision: 10,
            },
            &mut changes,
        ));
        assert!(store.is_empty());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].new_value, BagValue::Null);

        // Delayed pre-clear delta (rev 8 <= 10) cannot resurrect "alarm".
        changes.clear();
        assert!(store.apply_delta_batch(
            InstanceVarDeltaBatch {
                routing_bucket: 7,
                generation: 2,
                transition_epoch: 1,
                entries: vec![InstanceVarEntry {
                    key: "alarm".into(),
                    value: BagValue::Bool(true),
                    revision: 8,
                }],
            },
            &mut changes,
        ));
        assert!(store.is_empty());
        assert!(changes.is_empty());

        // Newer write (rev 11 > 10) is accepted.
        assert!(store.apply_delta_batch(
            InstanceVarDeltaBatch {
                routing_bucket: 7,
                generation: 2,
                transition_epoch: 1,
                entries: vec![InstanceVarEntry {
                    key: "alarm".into(),
                    value: BagValue::Bool(false),
                    revision: 11,
                }],
            },
            &mut changes,
        ));
        assert_eq!(store.get("alarm"), Some(&BagValue::Bool(false)));

        // Transition to bucket 0 (gen=1, epoch=2) wipes bucket 7's variables atomically.
        changes.clear();
        assert!(store.apply_snapshot_chunk(
            InstanceVarSnapshotChunk {
                routing_bucket: 0,
                generation: 1,
                transition_epoch: 2,
                chunk_index: 0,
                total_chunks: 1,
                entries: Vec::new(),
            },
            &mut changes,
        ));
        assert!(store.is_empty());
        assert_eq!((store.active_bucket(), store.transition_epoch()), (0, 2));

        // Stale delta from departed bucket 7 (epoch=1) is rejected.
        assert!(!store.apply_delta_batch(
            InstanceVarDeltaBatch {
                routing_bucket: 7,
                generation: 2,
                transition_epoch: 1,
                entries: vec![InstanceVarEntry {
                    key: "alarm".into(),
                    value: BagValue::Bool(true),
                    revision: 99,
                }],
            },
            &mut changes,
        ));
        assert!(store.is_empty());
    }
}

//! Privacy-preserving persistent player blocking protocol types, server-scoped opaque
//! identifiers, essential announcement classification, and MTU-safe binary codecs.
//!
//! # Privacy Model
//!
//! Clients **never** receive other players' raw Ed25519 public keys or global `cta:<32-hex>`
//! identities for blocking. Instead, each server holds a private 256-bit [`ServerBlockSecret`]
//! and derives a deterministic 128-bit [`OpaqueBlockId`] (`blk:<32-hex>`) per player using
//! domain-separated keyed BLAKE3:
//!
//! ```text
//! subkey    = BLAKE3-derive_key("americasm.player_block.token_key.v1", server_secret)
//! opaque_id = BLAKE3-keyed_hash(subkey, "americasm.player_block.subject.v1:" || canonical_cta_id)[0..16]
//! ```
//!
//! Because `server_secret` never leaves the server:
//! - The same player receives the **exact same** [`OpaqueBlockId`] across disconnects,
//!   reconnects, nickname/character renames, and numeric `PlayerId` reassignment on that server.
//! - The same player receives **unlinkable** [`OpaqueBlockId`]s on different servers.
//! - An unrelated player who inherits a departed player's numeric [`PlayerId`] has a completely
//!   different [`OpaqueBlockId`] and is never collateral-blocked.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};

use thiserror::Error;

use crate::identity::{PlayerIdentityId, zeroize_bytes};
use crate::types::{MAX_EVENT_PAYLOAD_LEN, PlayerId};

/// Wire format version for player-blocking `NetEvent` payloads.
pub const PLAYER_BLOCK_WIRE_VERSION: u8 = 1;

/// Engine `NetEvent` (server -> client): maps live `PlayerId`s to server-scoped [`OpaqueBlockId`]s
/// and current display names, alongside the server's public [`ServerBlockScope`].
pub const EVENT_PLAYER_BLOCK_ROSTER: &str = "__americasm:block_roster";

/// Engine `NetEvent` (client <-> server): chunked snapshot of a player's active blocklist
/// for the current server scope.
pub const EVENT_PLAYER_BLOCK_SYNC: &str = "__americasm:block_sync";

/// Engine `NetEvent` (client <-> server): single incremental block/unblock mutation.
pub const EVENT_PLAYER_BLOCK_UPDATE: &str = "__americasm:block_update";

/// Canonical ASCII prefix for server-scoped opaque player block IDs (`blk:<32-hex>`).
pub const OPAQUE_BLOCK_ID_PREFIX: &str = "blk:";

/// Byte width of an [`OpaqueBlockId`] (128-bit BLAKE3 keyed MAC tag).
pub const OPAQUE_BLOCK_ID_BYTES: usize = 16;

/// Canonical ASCII prefix for public server block scopes (`srv:<32-hex>`).
pub const SERVER_BLOCK_SCOPE_PREFIX: &str = "srv:";

/// Byte width of a [`ServerBlockScope`] (128-bit domain-separated server pubkey digest).
pub const SERVER_BLOCK_SCOPE_BYTES: usize = 16;

/// Hard upper bound on blocked players stored per user per server (memory & wire DoS cap).
pub const MAX_BLOCKED_PLAYERS_PER_SERVER: usize = 256;

/// Hard upper bound on distinct server scopes persisted in a client's local block store.
pub const MAX_TRACKED_SERVERS: usize = 128;

/// Hard upper bound on on-disk client block store size in bytes (512 KiB).
pub const MAX_BLOCK_STORE_BYTES: usize = 512 * 1024;

/// Maximum UTF-8 byte length of a stored display-name hint for a blocked player.
pub const MAX_BLOCK_DISPLAY_NAME_LEN: usize = 64;

/// Fixed wire size in bytes of [`BlockUpdatePacket`] (`ver(1) + opaque_id(16) + channels(1)`).
pub const BLOCK_UPDATE_WIRE_SIZE: usize = 18;

/// Header size in bytes of [`BlockRosterPacket`] (`ver(1) + flags(1) + scope(16) + count(2)`).
const BLOCK_ROSTER_HEADER_SIZE: usize = 20;

/// Header size in bytes of [`BlockSyncPacket`] (`ver(1) + flags(1) + chunk_idx(2) + count(2)`).
const BLOCK_SYNC_HEADER_SIZE: usize = 6;

/// Per-entry wire size in [`BlockSyncPacket`] (`opaque_id(16) + channels(1)`).
const BLOCK_SYNC_ENTRY_SIZE: usize = 17;

/// Maximum [`BlockSyncEntry`] records packed into a single MTU-safe `NetEvent` payload.
pub const MAX_BLOCK_SYNC_ENTRIES_PER_PACKET: usize =
    (MAX_EVENT_PAYLOAD_LEN - BLOCK_SYNC_HEADER_SIZE) / BLOCK_SYNC_ENTRY_SIZE;

/// Maximum [`BlockRosterPeer`] entries allowed in a single decoded roster packet.
pub const MAX_ROSTER_PEERS_PER_PACKET: usize =
    (MAX_EVENT_PAYLOAD_LEN - BLOCK_ROSTER_HEADER_SIZE) / (2 + OPAQUE_BLOCK_ID_BYTES + 1);

const ROSTER_FLAG_FULL_SNAPSHOT: u8 = 1 << 0;
const ROSTER_FLAGS_VALID: u8 = ROSTER_FLAG_FULL_SNAPSHOT;

const SYNC_FLAG_FULL_REPLACE: u8 = 1 << 0;
const SYNC_FLAG_FINAL_CHUNK: u8 = 1 << 1;
const SYNC_FLAGS_VALID: u8 = SYNC_FLAG_FULL_REPLACE | SYNC_FLAG_FINAL_CHUNK;

const SERVER_SCOPE_DOMAIN: &str = "americasm.player_block.server_scope.v1";
const TOKEN_KEY_DOMAIN: &str = "americasm.player_block.token_key.v1";
const TOKEN_SUBJECT_PREFIX: &[u8] = b"americasm.player_block.subject.v1:";

static TMP_SECRET_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Errors returned while decoding, validating, or mutating player block state.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum BlockError {
    #[error("unsupported player block wire version: {0}")]
    UnsupportedVersion(u8),
    #[error("truncated player block payload")]
    Truncated,
    #[error("unexpected trailing bytes in player block payload")]
    TrailingBytes,
    #[error("player block payload exceeds MTU limit ({0} > {MAX_EVENT_PAYLOAD_LEN})")]
    PayloadTooLarge(usize),
    #[error("invalid flags byte 0x{0:02x} in player block payload")]
    InvalidFlags(u8),
    #[error("invalid block channels bitmask: 0x{0:02x}")]
    InvalidChannels(u8),
    #[error("invalid player id (0 is reserved for server)")]
    InvalidPlayerId,
    #[error("invalid opaque block identifier")]
    InvalidOpaqueId,
    #[error("invalid server block scope")]
    InvalidServerScope,
    #[error("invalid UTF-8 or oversized display name in player block payload")]
    InvalidDisplayName,
    #[error("cannot block yourself")]
    CannotBlockSelf,
    #[error("player #{0} is not currently online or has no resolved block identity")]
    UnknownPlayer(PlayerId),
    #[error("block list is full (limit: {cap} players per server)")]
    BlockListFull { cap: usize },
    #[error("OS CSPRNG failure: {0}")]
    Random(String),
}

/// Per-player blocked communication channel bitmask (`VOICE`, `TEXT`, or `BOTH`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct BlockChannels(u8);

impl BlockChannels {
    /// No channels blocked (unblocked).
    pub const NONE: Self = Self(0);
    /// Block proximity and radio voice audio from this player.
    pub const VOICE: Self = Self(1 << 0);
    /// Block player-authored text chat (global, OOC, proximity `/me` & `/do`) from this player.
    pub const TEXT: Self = Self(1 << 1);
    /// Block both voice and text communication from this player.
    pub const BOTH: Self = Self((1 << 0) | (1 << 1));

    const VALID_MASK: u8 = Self::BOTH.0;

    /// Constructs [`BlockChannels`] from a raw bitmask, rejecting unknown bits.
    #[inline]
    pub const fn from_bits(bits: u8) -> Option<Self> {
        if (bits & !Self::VALID_MASK) != 0 {
            None
        } else {
            Some(Self(bits))
        }
    }

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn blocks_voice(self) -> bool {
        (self.0 & Self::VOICE.0) != 0
    }

    #[inline]
    pub const fn blocks_text(self) -> bool {
        (self.0 & Self::TEXT.0) != 0
    }

    #[inline]
    pub const fn blocks_both(self) -> bool {
        self.0 == Self::BOTH.0
    }

    #[inline]
    #[must_use]
    pub const fn with_voice(self, blocked: bool) -> Self {
        if blocked {
            Self(self.0 | Self::VOICE.0)
        } else {
            Self(self.0 & !Self::VOICE.0)
        }
    }

    #[inline]
    #[must_use]
    pub const fn with_text(self, blocked: bool) -> Self {
        if blocked {
            Self(self.0 | Self::TEXT.0)
        } else {
            Self(self.0 & !Self::TEXT.0)
        }
    }

    #[inline]
    #[must_use]
    pub const fn toggle_voice(self) -> Self {
        Self(self.0 ^ Self::VOICE.0)
    }

    #[inline]
    #[must_use]
    pub const fn toggle_text(self) -> Self {
        Self(self.0 ^ Self::TEXT.0)
    }

    #[inline]
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Canonical machine-readable identifier (`"none"`, `"voice"`, `"text"`, `"both"`).
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self.0 {
            0 => "none",
            1 => "voice",
            2 => "text",
            _ => "both",
        }
    }

    /// 100% English settings option label for UI dropdowns and settings lists.
    #[inline]
    pub const fn settings_label(self) -> &'static str {
        match self.0 {
            0 => "Unblock",
            1 => "Voice Only",
            2 => "Text Only",
            _ => "Voice & Text",
        }
    }

    /// Compact flat-industrial badge label for the scoreboard row (`""` when unblocked).
    #[inline]
    pub const fn scoreboard_badge(self) -> &'static str {
        match self.0 {
            0 => "",
            1 => "VOICE BLOCKED",
            2 => "TEXT BLOCKED",
            _ => "BLOCKED",
        }
    }

    /// Maps channel state to the 0..=3 index used by settings list controls.
    #[inline]
    pub const fn to_settings_index(self) -> u32 {
        self.0 as u32
    }

    /// Converts a 0..=3 settings list index back to [`BlockChannels`].
    #[inline]
    pub const fn from_settings_index(index: u32) -> Option<Self> {
        match index {
            0 => Some(Self::NONE),
            1 => Some(Self::VOICE),
            2 => Some(Self::TEXT),
            3 => Some(Self::BOTH),
            _ => None,
        }
    }
}

impl fmt::Display for BlockChannels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BlockChannels {
    type Err = BlockError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "unblock" | "off" | "0" => Ok(Self::NONE),
            "voice" | "audio" | "mute" | "1" => Ok(Self::VOICE),
            "text" | "chat" | "2" => Ok(Self::TEXT),
            "both" | "all" | "voice+text" | "text+voice" | "3" => Ok(Self::BOTH),
            _ => Err(BlockError::InvalidChannels(0xff)),
        }
    }
}

/// Server-scoped, privacy-preserving opaque stable identifier for a player (`blk:<32-hex>`).
///
/// Compact `Copy` 16-byte value for zero-allocation O(1) hash lookups. Never all-zero when
/// constructed via [`Self::from_bytes_checked`], [`Self::parse`], or [`ServerBlockSecret::derive_opaque_id`].
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct OpaqueBlockId([u8; OPAQUE_BLOCK_ID_BYTES]);

impl OpaqueBlockId {
    /// Constructs an [`OpaqueBlockId`] from 16 raw bytes, rejecting the all-zero sentinel.
    #[inline]
    pub fn from_bytes_checked(bytes: [u8; OPAQUE_BLOCK_ID_BYTES]) -> Option<Self> {
        if bytes.iter().all(|&b| b == 0) {
            None
        } else {
            Some(Self(bytes))
        }
    }

    /// Validates and parses a `"blk:<32-hex>"` string (case-insensitive hex, rejects all-zero).
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let hex = trimmed
            .strip_prefix(OPAQUE_BLOCK_ID_PREFIX)
            .or_else(|| trimmed.strip_prefix("BLK:"))?;
        let bytes = decode_hex_16(hex)?;
        Self::from_bytes_checked(bytes)
    }

    #[inline]
    pub const fn as_bytes(&self) -> &[u8; OPAQUE_BLOCK_ID_BYTES] {
        &self.0
    }

    /// Formats as canonical lowercase `"blk:<32-hex>"`.
    pub fn to_prefixed_string(&self) -> String {
        encode_prefixed_hex_16(OPAQUE_BLOCK_ID_PREFIX, &self.0)
    }
}

impl fmt::Display for OpaqueBlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_prefixed_string())
    }
}

impl fmt::Debug for OpaqueBlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OpaqueBlockId(\"{}\")", self.to_prefixed_string())
    }
}

impl FromStr for OpaqueBlockId {
    type Err = BlockError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or(BlockError::InvalidOpaqueId)
    }
}

/// Public per-server scope token (`srv:<32-hex>`) derived from the server's Ed25519 verifying key.
///
/// Clients partition their local block store by [`ServerBlockScope`] so blocks created on
/// Server A never affect Server B.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ServerBlockScope([u8; SERVER_BLOCK_SCOPE_BYTES]);

impl ServerBlockScope {
    /// Deterministically derives a public server block scope from a 32-byte server Ed25519 pubkey.
    pub fn from_server_pubkey(server_pubkey: &[u8; 32]) -> Self {
        let derived = blake3::derive_key(SERVER_SCOPE_DOMAIN, server_pubkey);
        let mut out = [0u8; SERVER_BLOCK_SCOPE_BYTES];
        out.copy_from_slice(&derived[..SERVER_BLOCK_SCOPE_BYTES]);
        if out.iter().all(|&b| b == 0) {
            out[0] = 1;
        }
        Self(out)
    }

    /// Constructs a [`ServerBlockScope`] from 16 raw bytes, rejecting the all-zero sentinel.
    #[inline]
    pub fn from_bytes_checked(bytes: [u8; SERVER_BLOCK_SCOPE_BYTES]) -> Option<Self> {
        if bytes.iter().all(|&b| b == 0) {
            None
        } else {
            Some(Self(bytes))
        }
    }

    /// Validates and parses a `"srv:<32-hex>"` string (case-insensitive hex, rejects all-zero).
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let hex = trimmed
            .strip_prefix(SERVER_BLOCK_SCOPE_PREFIX)
            .or_else(|| trimmed.strip_prefix("SRV:"))?;
        let bytes = decode_hex_16(hex)?;
        Self::from_bytes_checked(bytes)
    }

    #[inline]
    pub const fn as_bytes(&self) -> &[u8; SERVER_BLOCK_SCOPE_BYTES] {
        &self.0
    }

    /// Formats as canonical lowercase `"srv:<32-hex>"`.
    pub fn to_prefixed_string(&self) -> String {
        encode_prefixed_hex_16(SERVER_BLOCK_SCOPE_PREFIX, &self.0)
    }
}

impl fmt::Display for ServerBlockScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_prefixed_string())
    }
}

impl fmt::Debug for ServerBlockScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServerBlockScope(\"{}\")", self.to_prefixed_string())
    }
}

impl FromStr for ServerBlockScope {
    type Err = BlockError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or(BlockError::InvalidServerScope)
    }
}

/// Server-only 256-bit secret key used to derive privacy-preserving [`OpaqueBlockId`]s.
///
/// Scrubbed from memory on [`Drop`] and redacted in [`fmt::Debug`]. Must **never** be sent to
/// clients or derived solely from public values.
#[derive(Clone)]
pub struct ServerBlockSecret {
    token_key: [u8; 32],
}

impl Drop for ServerBlockSecret {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.token_key);
    }
}

impl fmt::Debug for ServerBlockSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerBlockSecret")
            .field("token_key", &"[REDACTED]")
            .finish()
    }
}

impl ServerBlockSecret {
    /// Generates a fresh 256-bit secret from the OS CSPRNG.
    pub fn generate() -> Result<Self, BlockError> {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|e| BlockError::Random(e.to_string()))?;
        Ok(Self::from_secret_bytes(raw))
    }

    /// Constructs a [`ServerBlockSecret`] from a 32-byte server secret, deriving a
    /// domain-separated BLAKE3 keyed-MAC subkey and scrubbing the stack copy.
    pub fn from_secret_bytes(mut secret: [u8; 32]) -> Self {
        let token_key = blake3::derive_key(TOKEN_KEY_DOMAIN, &secret);
        zeroize_bytes(&mut secret);
        Self { token_key }
    }

    /// Loads an existing 32-byte secret (64 hex chars or 32 raw bytes) from `path`, or atomically
    /// generates and saves one with restrictive owner-only permissions (`0o600` on Unix).
    pub fn load_or_generate(path: &Path) -> io::Result<Self> {
        if path.exists() {
            return Self::load(path);
        }
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|e| io::Error::other(e.to_string()))?;
        let secret = Self::from_secret_bytes(raw);

        let tmp = path.with_extension(format!(
            "tmp{}-{}",
            std::process::id(),
            TMP_SECRET_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let save_res = save_secret_hex(&tmp, &raw);
        zeroize_bytes(&mut raw);
        save_res?;

        let published = match fs::hard_link(&tmp, path) {
            Ok(()) => Ok(secret),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Self::load(path),
            Err(_) if path.exists() => Self::load(path),
            Err(_) => fs::rename(&tmp, path).map(|()| secret),
        };
        let _ = fs::remove_file(&tmp);
        published
    }

    /// Loads a [`ServerBlockSecret`] from `path` (64 hex chars or 32 raw bytes).
    pub fn load(path: &Path) -> io::Result<Self> {
        let mut raw = fs::read(path)?;
        let result = if raw.len() == 32 {
            let mut seed = [0u8; 32];
            seed.copy_from_slice(&raw);
            Ok(Self::from_secret_bytes(seed))
        } else {
            let parsed = std::str::from_utf8(&raw)
                .ok()
                .and_then(|text| {
                    text.lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty() && !l.starts_with('#'))
                })
                .and_then(decode_hex_32);
            match parsed {
                Some(seed) => Ok(Self::from_secret_bytes(seed)),
                None => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid server block secret format (expected 64 hex chars or 32 raw bytes)",
                )),
            }
        };
        zeroize_bytes(&mut raw);
        result
    }

    /// Derives the stable, server-scoped [`OpaqueBlockId`] for `identity`.
    ///
    /// Uses keyed BLAKE3 with domain separation so the output cannot be reversed to the player's
    /// Ed25519 identity and cannot be correlated across servers with different secrets.
    pub fn derive_opaque_id(&self, identity: &PlayerIdentityId) -> OpaqueBlockId {
        let mut hasher = blake3::Hasher::new_keyed(&self.token_key);
        hasher.update(TOKEN_SUBJECT_PREFIX);
        let canonical = identity.as_str().trim().to_ascii_lowercase();
        hasher.update(canonical.as_bytes());
        let digest = hasher.finalize();
        let mut out = [0u8; OPAQUE_BLOCK_ID_BYTES];
        out.copy_from_slice(&digest.as_bytes()[..OPAQUE_BLOCK_ID_BYTES]);
        if out.iter().all(|&b| b == 0) {
            out[0] = 1;
        }
        OpaqueBlockId(out)
    }
}

/// Origin classification for text/chat messages ensuring essential notices are never blocked.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum MessageOrigin {
    /// Regular player-authored chat (global chat, `/ooc`, proximity `/me` & `/do`, player DMs).
    Player(PlayerId),
    /// Server-originated system feedback or lifecycle notice.
    System,
    /// Administrative or moderation announcement (never blocked even if the admin's personal
    /// player account is on the recipient's blocklist).
    AdminAnnouncement,
    /// Essential server-wide broadcast (maintenance countdown, rules, emergency notice).
    EssentialBroadcast,
}

impl MessageOrigin {
    /// Returns `true` when this message is an essential system/admin/broadcast notice that must
    /// **never** be suppressed by personal player blocks.
    #[inline]
    pub const fn is_essential(self) -> bool {
        match self {
            Self::Player(pid) => !pid.is_valid(),
            Self::System | Self::AdminAnnouncement | Self::EssentialBroadcast => true,
        }
    }

    /// Returns the blockable player sender ID if this is non-essential player-authored text.
    #[inline]
    pub const fn blockable_player(self) -> Option<PlayerId> {
        match self {
            Self::Player(pid) if pid.is_valid() => Some(pid),
            _ => None,
        }
    }
}

/// Returns `true` if a chat channel prefix denotes an essential system/admin/broadcast notice.
pub fn is_essential_channel_label(label: &str) -> bool {
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "system"
            | "server"
            | "announcement"
            | "admin"
            | "adminmenu"
            | "broadcast"
            | "notice"
            | "maintenance"
            | "moderation"
            | "rp-lock"
    )
}

/// Classifies an incoming chat event or message into a [`MessageOrigin`].
///
/// Security rule: whenever `explicit_player_sender` is a valid non-zero [`PlayerId`] (e.g.,
/// player-authored `cta:chat:proximity` or `cta:ui:chatMessage` with sender metadata), or when
/// `wire_sender` is a valid non-zero [`PlayerId`], the message is **always** classified as
/// [`MessageOrigin::Player`] **before** inspecting `channel_label`. Because player chat puts the
/// player-chosen character name in `channel_label` (`args[0]`), this prevents a blocked player
/// named `"Admin"`, `"System"`, `"Notice"`, `"Broadcast"`, or `"Server"` from bypassing personal
/// text blocks.
///
/// Genuine server-originated system/admin/broadcast notices carry `wire_sender == PlayerId::SERVER`
/// and `explicit_player_sender == None`, and are classified as essential (never blocked).
pub fn classify_chat_origin(
    wire_sender: PlayerId,
    event_name: &str,
    channel_label: Option<&str>,
    explicit_player_sender: Option<PlayerId>,
) -> MessageOrigin {
    if let Some(pid) = explicit_player_sender
        && pid.is_valid()
    {
        return MessageOrigin::Player(pid);
    }

    if event_name == "cta:chat:proximity" {
        return MessageOrigin::System;
    }

    if wire_sender.is_valid() {
        return MessageOrigin::Player(wire_sender);
    }

    if let Some(label) = channel_label {
        match label.trim().to_ascii_lowercase().as_str() {
            "announcement" | "admin" | "adminmenu" | "moderation" => {
                return MessageOrigin::AdminAnnouncement;
            }
            "broadcast" | "maintenance" | "notice" => {
                return MessageOrigin::EssentialBroadcast;
            }
            _ => {}
        }
    }

    MessageOrigin::System
}

/// Classifies a server-emitted script chat event (`cta:ui:chatMessage` / `cta:chat:proximity`)
/// using both optional explicit 3rd-arg sender metadata and the active script dispatch context
/// (`context_origin_player`, closing `M2-F06-01`).
///
/// Attribution rules (evaluated in strict precedence order):
/// 1. `explicit_player_sender == Some(pid)` with `pid.is_valid()` -> ALWAYS
///    [`MessageOrigin::Player(pid)`] (defeats spoofed `"Admin"` / `"System"` display names).
/// 2. `explicit_player_sender == Some(PlayerId::SERVER)` (`PlayerId(0)`) -> explicit server system
///    announcement (`sendSystem` / `exports["americasm-chat"]:sendSystemMessage`), classified via
///    `channel_label` (`System` / `AdminAnnouncement` / `EssentialBroadcast`) and NEVER blocked.
/// 3. `explicit_player_sender == None` AND `context_origin_player == Some(pid)` with
///    `pid.is_valid()` -> third-party Lua/JS 2-arg `TriggerClientEvent("cta:ui:chatMessage", ...)`
///    invoked synchronously inside a player command/event; automatically attributed to
///    [`MessageOrigin::Player(pid)`] instead of defaulting to unblockable [`MessageOrigin::System`].
/// 4. Otherwise delegates to [`classify_chat_origin`].
pub fn classify_script_chat_origin(
    wire_sender: PlayerId,
    event_name: &str,
    channel_label: Option<&str>,
    explicit_player_sender: Option<PlayerId>,
    context_origin_player: Option<PlayerId>,
) -> MessageOrigin {
    if let Some(pid) = explicit_player_sender {
        if pid.is_valid() {
            return MessageOrigin::Player(pid);
        }
        // Explicit `PlayerId::SERVER` (`0`): genuine server system/admin notice even when
        // triggered inside a player command (e.g., `/ooc` usage help or `[DENIED] Slow down.`).
        return classify_chat_origin(PlayerId::SERVER, event_name, channel_label, None);
    }

    if let Some(ctx_pid) = context_origin_player
        && ctx_pid.is_valid()
    {
        return MessageOrigin::Player(ctx_pid);
    }

    classify_chat_origin(wire_sender, event_name, channel_label, None)
}

/// Sanitizes a player display name for storage and UI display (strips control chars and
/// truncates cleanly on a UTF-8 character boundary to [`MAX_BLOCK_DISPLAY_NAME_LEN`]).
pub fn sanitize_block_display_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if cleaned.len() <= MAX_BLOCK_DISPLAY_NAME_LEN {
        return cleaned;
    }
    let mut end = MAX_BLOCK_DISPLAY_NAME_LEN;
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    cleaned[..end].trim_end().to_owned()
}

/// Single peer identity mapping delivered in [`EVENT_PLAYER_BLOCK_ROSTER`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlockRosterPeer {
    pub player_id: PlayerId,
    pub opaque_id: OpaqueBlockId,
    pub display_name: String,
}

/// Decoded payload of [`EVENT_PLAYER_BLOCK_ROSTER`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlockRosterPacket {
    pub full_snapshot: bool,
    pub server_scope: ServerBlockScope,
    pub peers: Vec<BlockRosterPeer>,
}

/// Single block entry delivered in [`EVENT_PLAYER_BLOCK_SYNC`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct BlockSyncEntry {
    pub opaque_id: OpaqueBlockId,
    pub channels: BlockChannels,
}

/// Decoded payload of [`EVENT_PLAYER_BLOCK_SYNC`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlockSyncPacket {
    pub full_replace: bool,
    pub final_chunk: bool,
    pub chunk_index: u16,
    pub entries: Vec<BlockSyncEntry>,
}

/// Decoded payload of [`EVENT_PLAYER_BLOCK_UPDATE`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct BlockUpdatePacket {
    pub opaque_id: OpaqueBlockId,
    pub channels: BlockChannels,
}

/// Encodes `peers` into one or more MTU-safe [`EVENT_PLAYER_BLOCK_ROSTER`] payloads, each
/// strictly `<= MAX_EVENT_PAYLOAD_LEN`.
///
/// Always emits at least one packet when `full_snapshot` is `true` so newly joined clients learn
/// the server's [`ServerBlockScope`] even on an otherwise empty server.
pub fn encode_block_roster_chunks(
    full_snapshot: bool,
    server_scope: ServerBlockScope,
    peers: &[BlockRosterPeer],
) -> Vec<Vec<u8>> {
    let valid_peers: Vec<(PlayerId, OpaqueBlockId, String)> = peers
        .iter()
        .filter(|p| p.player_id.is_valid())
        .map(|p| {
            (
                p.player_id,
                p.opaque_id,
                sanitize_block_display_name(&p.display_name),
            )
        })
        .collect();

    if valid_peers.is_empty() {
        if !full_snapshot {
            return Vec::new();
        }
        let mut buf = Vec::with_capacity(BLOCK_ROSTER_HEADER_SIZE);
        buf.push(PLAYER_BLOCK_WIRE_VERSION);
        buf.push(ROSTER_FLAG_FULL_SNAPSHOT);
        buf.extend_from_slice(server_scope.as_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        return vec![buf];
    }

    let mut chunks = Vec::new();
    let mut idx = 0usize;
    let mut is_first = true;
    while idx < valid_peers.len() {
        let mut buf = Vec::with_capacity(MAX_EVENT_PAYLOAD_LEN);
        buf.push(PLAYER_BLOCK_WIRE_VERSION);
        let flags = if full_snapshot && is_first {
            ROSTER_FLAG_FULL_SNAPSHOT
        } else {
            0
        };
        buf.push(flags);
        buf.extend_from_slice(server_scope.as_bytes());
        let count_pos = buf.len();
        buf.extend_from_slice(&0u16.to_le_bytes());

        let mut count = 0u16;
        while idx < valid_peers.len() {
            let (pid, opaque_id, name) = &valid_peers[idx];
            let entry_len = 2 + OPAQUE_BLOCK_ID_BYTES + 1 + name.len();
            if count > 0 && buf.len() + entry_len > MAX_EVENT_PAYLOAD_LEN {
                break;
            }
            buf.extend_from_slice(&pid.raw().to_le_bytes());
            buf.extend_from_slice(opaque_id.as_bytes());
            buf.push(name.len() as u8);
            buf.extend_from_slice(name.as_bytes());
            count = count.saturating_add(1);
            idx += 1;
        }

        buf[count_pos..count_pos + 2].copy_from_slice(&count.to_le_bytes());
        chunks.push(buf);
        is_first = false;
    }

    chunks
}

/// Decodes a single [`EVENT_PLAYER_BLOCK_ROSTER`] payload with strict bounds validation.
pub fn decode_block_roster(payload: &[u8]) -> Result<BlockRosterPacket, BlockError> {
    if payload.len() > MAX_EVENT_PAYLOAD_LEN {
        return Err(BlockError::PayloadTooLarge(payload.len()));
    }
    if payload.len() < BLOCK_ROSTER_HEADER_SIZE {
        return Err(BlockError::Truncated);
    }
    let version = payload[0];
    if version != PLAYER_BLOCK_WIRE_VERSION {
        return Err(BlockError::UnsupportedVersion(version));
    }
    let flags = payload[1];
    if (flags & !ROSTER_FLAGS_VALID) != 0 {
        return Err(BlockError::InvalidFlags(flags));
    }
    let mut scope_bytes = [0u8; SERVER_BLOCK_SCOPE_BYTES];
    scope_bytes.copy_from_slice(&payload[2..18]);
    let server_scope =
        ServerBlockScope::from_bytes_checked(scope_bytes).ok_or(BlockError::InvalidServerScope)?;
    let count = usize::from(u16::from_le_bytes([payload[18], payload[19]]));
    if count > MAX_ROSTER_PEERS_PER_PACKET {
        return Err(BlockError::PayloadTooLarge(payload.len()));
    }

    let mut pos = BLOCK_ROSTER_HEADER_SIZE;
    let mut peers = Vec::with_capacity(count);
    for _ in 0..count {
        if pos + 2 + OPAQUE_BLOCK_ID_BYTES + 1 > payload.len() {
            return Err(BlockError::Truncated);
        }
        let pid = PlayerId(u16::from_le_bytes([payload[pos], payload[pos + 1]]));
        pos += 2;
        if !pid.is_valid() {
            return Err(BlockError::InvalidPlayerId);
        }
        let mut opaque_bytes = [0u8; OPAQUE_BLOCK_ID_BYTES];
        opaque_bytes.copy_from_slice(&payload[pos..pos + OPAQUE_BLOCK_ID_BYTES]);
        pos += OPAQUE_BLOCK_ID_BYTES;
        let opaque_id =
            OpaqueBlockId::from_bytes_checked(opaque_bytes).ok_or(BlockError::InvalidOpaqueId)?;
        let name_len = usize::from(payload[pos]);
        pos += 1;
        if name_len > MAX_BLOCK_DISPLAY_NAME_LEN {
            return Err(BlockError::InvalidDisplayName);
        }
        if pos + name_len > payload.len() {
            return Err(BlockError::Truncated);
        }
        let raw_name = std::str::from_utf8(&payload[pos..pos + name_len])
            .map_err(|_| BlockError::InvalidDisplayName)?;
        pos += name_len;
        peers.push(BlockRosterPeer {
            player_id: pid,
            opaque_id,
            display_name: sanitize_block_display_name(raw_name),
        });
    }

    if pos != payload.len() {
        return Err(BlockError::TrailingBytes);
    }

    Ok(BlockRosterPacket {
        full_snapshot: (flags & ROSTER_FLAG_FULL_SNAPSHOT) != 0,
        server_scope,
        peers,
    })
}

/// Encodes up to [`MAX_BLOCKED_PLAYERS_PER_SERVER`] active block entries into MTU-safe
/// [`EVENT_PLAYER_BLOCK_SYNC`] chunks.
///
/// Entries with [`BlockChannels::NONE`] are skipped. Always emits at least one chunk (with
/// `final_chunk = true`) so an empty `full_replace` cleanly clears remote state.
pub fn encode_block_sync_chunks(full_replace: bool, entries: &[BlockSyncEntry]) -> Vec<Vec<u8>> {
    let active: Vec<BlockSyncEntry> = entries
        .iter()
        .copied()
        .filter(|e| !e.channels.is_empty())
        .take(MAX_BLOCKED_PLAYERS_PER_SERVER)
        .collect();

    if active.is_empty() {
        let mut buf = Vec::with_capacity(BLOCK_SYNC_HEADER_SIZE);
        buf.push(PLAYER_BLOCK_WIRE_VERSION);
        let flags = SYNC_FLAG_FINAL_CHUNK | if full_replace { SYNC_FLAG_FULL_REPLACE } else { 0 };
        buf.push(flags);
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        return vec![buf];
    }

    let total_chunks = active.len().div_ceil(MAX_BLOCK_SYNC_ENTRIES_PER_PACKET);
    let mut out = Vec::with_capacity(total_chunks);
    for (chunk_idx, slice) in active
        .chunks(MAX_BLOCK_SYNC_ENTRIES_PER_PACKET)
        .enumerate()
    {
        let mut flags = 0u8;
        if full_replace && chunk_idx == 0 {
            flags |= SYNC_FLAG_FULL_REPLACE;
        }
        if chunk_idx + 1 == total_chunks {
            flags |= SYNC_FLAG_FINAL_CHUNK;
        }
        let mut buf = Vec::with_capacity(BLOCK_SYNC_HEADER_SIZE + slice.len() * BLOCK_SYNC_ENTRY_SIZE);
        buf.push(PLAYER_BLOCK_WIRE_VERSION);
        buf.push(flags);
        buf.extend_from_slice(&(chunk_idx as u16).to_le_bytes());
        buf.extend_from_slice(&(slice.len() as u16).to_le_bytes());
        for entry in slice {
            buf.extend_from_slice(entry.opaque_id.as_bytes());
            buf.push(entry.channels.bits());
        }
        out.push(buf);
    }
    out
}

/// Decodes a single [`EVENT_PLAYER_BLOCK_SYNC`] payload with strict bounds validation.
pub fn decode_block_sync(payload: &[u8]) -> Result<BlockSyncPacket, BlockError> {
    if payload.len() > MAX_EVENT_PAYLOAD_LEN {
        return Err(BlockError::PayloadTooLarge(payload.len()));
    }
    if payload.len() < BLOCK_SYNC_HEADER_SIZE {
        return Err(BlockError::Truncated);
    }
    let version = payload[0];
    if version != PLAYER_BLOCK_WIRE_VERSION {
        return Err(BlockError::UnsupportedVersion(version));
    }
    let flags = payload[1];
    if (flags & !SYNC_FLAGS_VALID) != 0 {
        return Err(BlockError::InvalidFlags(flags));
    }
    let chunk_index = u16::from_le_bytes([payload[2], payload[3]]);
    let count = usize::from(u16::from_le_bytes([payload[4], payload[5]]));
    if count > MAX_BLOCK_SYNC_ENTRIES_PER_PACKET {
        return Err(BlockError::PayloadTooLarge(payload.len()));
    }
    let expected_len = BLOCK_SYNC_HEADER_SIZE + count * BLOCK_SYNC_ENTRY_SIZE;
    if payload.len() < expected_len {
        return Err(BlockError::Truncated);
    }
    if payload.len() > expected_len {
        return Err(BlockError::TrailingBytes);
    }

    let mut pos = BLOCK_SYNC_HEADER_SIZE;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let mut opaque_bytes = [0u8; OPAQUE_BLOCK_ID_BYTES];
        opaque_bytes.copy_from_slice(&payload[pos..pos + OPAQUE_BLOCK_ID_BYTES]);
        pos += OPAQUE_BLOCK_ID_BYTES;
        let opaque_id =
            OpaqueBlockId::from_bytes_checked(opaque_bytes).ok_or(BlockError::InvalidOpaqueId)?;
        let raw_ch = payload[pos];
        pos += 1;
        let channels = BlockChannels::from_bits(raw_ch).ok_or(BlockError::InvalidChannels(raw_ch))?;
        entries.push(BlockSyncEntry {
            opaque_id,
            channels,
        });
    }

    Ok(BlockSyncPacket {
        full_replace: (flags & SYNC_FLAG_FULL_REPLACE) != 0,
        final_chunk: (flags & SYNC_FLAG_FINAL_CHUNK) != 0,
        chunk_index,
        entries,
    })
}

/// Encodes a fixed-size [`EVENT_PLAYER_BLOCK_UPDATE`] payload (18 bytes).
#[inline]
pub fn encode_block_update(update: BlockUpdatePacket) -> [u8; BLOCK_UPDATE_WIRE_SIZE] {
    let mut buf = [0u8; BLOCK_UPDATE_WIRE_SIZE];
    buf[0] = PLAYER_BLOCK_WIRE_VERSION;
    buf[1..17].copy_from_slice(update.opaque_id.as_bytes());
    buf[17] = update.channels.bits();
    buf
}

/// Decodes a fixed-size [`EVENT_PLAYER_BLOCK_UPDATE`] payload.
pub fn decode_block_update(payload: &[u8]) -> Result<BlockUpdatePacket, BlockError> {
    if payload.len() < BLOCK_UPDATE_WIRE_SIZE {
        return Err(BlockError::Truncated);
    }
    if payload.len() > BLOCK_UPDATE_WIRE_SIZE {
        return Err(BlockError::TrailingBytes);
    }
    if payload[0] != PLAYER_BLOCK_WIRE_VERSION {
        return Err(BlockError::UnsupportedVersion(payload[0]));
    }
    let mut opaque_bytes = [0u8; OPAQUE_BLOCK_ID_BYTES];
    opaque_bytes.copy_from_slice(&payload[1..17]);
    let opaque_id =
        OpaqueBlockId::from_bytes_checked(opaque_bytes).ok_or(BlockError::InvalidOpaqueId)?;
    let channels =
        BlockChannels::from_bits(payload[17]).ok_or(BlockError::InvalidChannels(payload[17]))?;
    Ok(BlockUpdatePacket {
        opaque_id,
        channels,
    })
}

fn save_secret_hex(path: &Path, secret: &[u8; 32]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut out = Vec::with_capacity(65);
    for &b in secret {
        out.push(hex_nibble(b >> 4) as u8);
        out.push(hex_nibble(b & 0x0f) as u8);
    }
    out.push(b'\n');

    let write_res: io::Result<()> = (|| {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        file.write_all(&out)?;
        file.flush()?;
        Ok(())
    })();
    zeroize_bytes(&mut out);
    write_res
}

#[inline]
fn hex_nibble(n: u8) -> char {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    HEX[(n & 0x0f) as usize] as char
}

#[inline]
fn from_hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_16(s: &str) -> Option<[u8; 16]> {
    if s.len() != 32 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = [0u8; 16];
    for i in 0..16 {
        let hi = from_hex_digit(bytes[i * 2])?;
        let lo = from_hex_digit(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn decode_hex_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = from_hex_digit(bytes[i * 2])?;
        let lo = from_hex_digit(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn encode_prefixed_hex_16(prefix: &str, bytes: &[u8; 16]) -> String {
    let mut s = String::with_capacity(prefix.len() + 32);
    s.push_str(prefix);
    for &b in bytes {
        s.push(hex_nibble(b >> 4));
        s.push(hex_nibble(b & 0x0f));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::PlayerIdentity;

    #[test]
    fn opaque_id_is_stable_per_server_and_unlinkable_across_servers() {
        let alice = PlayerIdentity::from_secret_bytes([0x11; 32]);
        let bob = PlayerIdentity::from_secret_bytes([0x22; 32]);
        let srv_a = ServerBlockSecret::from_secret_bytes([0xaa; 32]);
        let srv_b = ServerBlockSecret::from_secret_bytes([0xbb; 32]);

        let alice_a1 = srv_a.derive_opaque_id(alice.id());
        let alice_a2 = srv_a.derive_opaque_id(alice.id());
        let alice_b = srv_b.derive_opaque_id(alice.id());
        let bob_a = srv_a.derive_opaque_id(bob.id());

        assert_eq!(alice_a1, alice_a2, "same server + same player must be stable");
        assert_ne!(alice_a1, alice_b, "cross-server opaque IDs must be unlinkable");
        assert_ne!(alice_a1, bob_a, "distinct players must produce distinct opaque IDs");

        let rendered = alice_a1.to_prefixed_string();
        assert!(rendered.starts_with("blk:"));
        assert_eq!(rendered.len(), 36);
        assert_ne!(
            &rendered[4..],
            &alice.id().as_str()[4..],
            "opaque ID must never leak global cta: identity"
        );
        assert_eq!(OpaqueBlockId::parse(&rendered), Some(alice_a1));
        assert_eq!(
            OpaqueBlockId::parse(&rendered.to_ascii_uppercase()),
            Some(alice_a1)
        );
        assert_eq!(OpaqueBlockId::from_bytes_checked([0u8; 16]), None);
        assert_eq!(
            OpaqueBlockId::parse("blk:00000000000000000000000000000000"),
            None
        );
    }

    #[test]
    fn server_secret_debug_is_redacted_and_persists_cleanly() {
        let dir = std::env::temp_dir().join(format!("am-blk-secret-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("player_blocks.key");

        let s1 = ServerBlockSecret::load_or_generate(&path).unwrap();
        let dbg = format!("{s1:?}");
        assert!(dbg.contains("REDACTED"));
        let s2 = ServerBlockSecret::load_or_generate(&path).unwrap();
        let id = PlayerIdentity::from_secret_bytes([0x44; 32]);
        assert_eq!(s1.derive_opaque_id(id.id()), s2.derive_opaque_id(id.id()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn channels_bitmask_and_parsing_round_trip() {
        assert_eq!(BlockChannels::from_bits(0), Some(BlockChannels::NONE));
        assert_eq!(BlockChannels::from_bits(1), Some(BlockChannels::VOICE));
        assert_eq!(BlockChannels::from_bits(2), Some(BlockChannels::TEXT));
        assert_eq!(BlockChannels::from_bits(3), Some(BlockChannels::BOTH));
        assert_eq!(BlockChannels::from_bits(4), None);
        assert_eq!(BlockChannels::from_bits(0xff), None);

        let mut ch = BlockChannels::NONE;
        ch = ch.toggle_voice();
        assert!(ch.blocks_voice() && !ch.blocks_text());
        ch = ch.toggle_text();
        assert!(ch.blocks_both());
        ch = ch.with_voice(false);
        assert!(!ch.blocks_voice() && ch.blocks_text());
        assert_eq!("voice".parse::<BlockChannels>(), Ok(BlockChannels::VOICE));
        assert_eq!("text".parse::<BlockChannels>(), Ok(BlockChannels::TEXT));
        assert_eq!("both".parse::<BlockChannels>(), Ok(BlockChannels::BOTH));
        assert_eq!("none".parse::<BlockChannels>(), Ok(BlockChannels::NONE));
    }

    #[test]
    fn essential_announcements_are_never_classified_as_blockable_player() {
        // Genuine server-originated system/admin/broadcast notices (wire_sender = SERVER,
        // explicit_player_sender = None) are always essential.
        assert_eq!(
            classify_chat_origin(PlayerId::SERVER, "cta:ui:chatMessage", Some("System"), None),
            MessageOrigin::System
        );
        assert_eq!(
            classify_chat_origin(
                PlayerId::SERVER,
                "cta:ui:chatMessage",
                Some("ANNOUNCEMENT"),
                None
            ),
            MessageOrigin::AdminAnnouncement
        );
        assert_eq!(
            classify_chat_origin(PlayerId::SERVER, "cta:ui:chatMessage", Some("Admin"), None),
            MessageOrigin::AdminAnnouncement
        );
        assert_eq!(
            classify_chat_origin(PlayerId::SERVER, "cta:ui:chatMessage", Some("Maintenance"), None),
            MessageOrigin::EssentialBroadcast
        );
        assert!(
            classify_chat_origin(PlayerId::SERVER, "cta:ui:chatMessage", Some("Broadcast"), None)
                .is_essential()
        );

        // Spoofed character names ("Admin", "System", "ANNOUNCEMENT", "Notice", "Broadcast",
        // "Server") sent with an explicit player sender MUST remain blockable Player(pid)!
        for spoofed in [
            "Admin",
            "System",
            "ANNOUNCEMENT",
            "Notice",
            "Broadcast",
            "Server",
            "Maintenance",
            "Moderation",
            "AdminMenu",
            "RP-LOCK",
        ] {
            let origin = classify_chat_origin(
                PlayerId::SERVER,
                "cta:ui:chatMessage",
                Some(spoofed),
                Some(PlayerId(7)),
            );
            assert_eq!(
                origin,
                MessageOrigin::Player(PlayerId(7)),
                "spoofed player name '{spoofed}' must not bypass blocking"
            );
            assert!(!origin.is_essential());

            let direct_wire = classify_chat_origin(
                PlayerId(7),
                "cta:ui:chatMessage",
                Some(spoofed),
                None,
            );
            assert_eq!(
                direct_wire,
                MessageOrigin::Player(PlayerId(7)),
                "non-server wire_sender with label '{spoofed}' must not bypass blocking"
            );
        }

        let prox = classify_chat_origin(
            PlayerId::SERVER,
            "cta:chat:proximity",
            Some("me"),
            Some(PlayerId(9)),
        );
        assert_eq!(prox, MessageOrigin::Player(PlayerId(9)));
        assert!(!prox.is_essential());
        assert_eq!(prox.blockable_player(), Some(PlayerId(9)));
    }

    #[test]
    fn roster_sync_and_update_codecs_round_trip_and_reject_malformed() {
        let srv = ServerBlockSecret::from_secret_bytes([0x55; 32]);
        let scope = ServerBlockScope::from_server_pubkey(&[0x77; 32]);

        let peers: Vec<BlockRosterPeer> = (1u16..=60)
            .map(|i| {
                let mut seed = [0u8; 32];
                seed[0..2].copy_from_slice(&i.to_le_bytes());
                let id = PlayerIdentity::from_secret_bytes(seed);
                BlockRosterPeer {
                    player_id: PlayerId(i),
                    opaque_id: srv.derive_opaque_id(id.id()),
                    display_name: format!("Player\n\x07_{i}_long_display_name"),
                }
            })
            .collect();

        let chunks = encode_block_roster_chunks(true, scope, &peers);
        assert!(chunks.len() >= 2, "60 peers should split across MTU-safe chunks");
        let mut decoded_peers = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            assert!(chunk.len() <= MAX_EVENT_PAYLOAD_LEN);
            let pkt = decode_block_roster(chunk).unwrap();
            assert_eq!(pkt.server_scope, scope);
            assert_eq!(pkt.full_snapshot, i == 0);
            decoded_peers.extend(pkt.peers);
        }
        assert_eq!(decoded_peers.len(), peers.len());
        assert!(!decoded_peers[0].display_name.contains('\n'));
        assert!(!decoded_peers[0].display_name.contains('\x07'));

        // Sync chunking for full 256-entry blocklist.
        let entries: Vec<BlockSyncEntry> = (1u16..=300)
            .map(|i| {
                let mut bytes = [0u8; 16];
                bytes[0..2].copy_from_slice(&i.to_le_bytes());
                BlockSyncEntry {
                    opaque_id: OpaqueBlockId::from_bytes_checked(bytes).unwrap(),
                    channels: if i % 3 == 0 {
                        BlockChannels::BOTH
                    } else if i % 2 == 0 {
                        BlockChannels::VOICE
                    } else {
                        BlockChannels::TEXT
                    },
                }
            })
            .collect();
        let sync_chunks = encode_block_sync_chunks(true, &entries);
        let mut reassembled = Vec::new();
        for (idx, chunk) in sync_chunks.iter().enumerate() {
            assert!(chunk.len() <= MAX_EVENT_PAYLOAD_LEN);
            let pkt = decode_block_sync(chunk).unwrap();
            assert_eq!(pkt.chunk_index, idx as u16);
            assert_eq!(pkt.full_replace, idx == 0);
            assert_eq!(pkt.final_chunk, idx + 1 == sync_chunks.len());
            reassembled.extend(pkt.entries);
        }
        assert_eq!(reassembled.len(), MAX_BLOCKED_PLAYERS_PER_SERVER);

        // Single update codec.
        let upd = BlockUpdatePacket {
            opaque_id: decoded_peers[0].opaque_id,
            channels: BlockChannels::VOICE,
        };
        let raw = encode_block_update(upd);
        assert_eq!(decode_block_update(&raw), Ok(upd));

        // Malformed rejection checks.
        let mut bad_ver = raw;
        bad_ver[0] = 99;
        assert_eq!(decode_block_update(&bad_ver), Err(BlockError::UnsupportedVersion(99)));
        let mut bad_ch = raw;
        bad_ch[17] = 0b100;
        assert_eq!(decode_block_update(&bad_ch), Err(BlockError::InvalidChannels(0b100)));
        let mut zero_id = raw;
        zero_id[1..17].fill(0);
        assert_eq!(decode_block_update(&zero_id), Err(BlockError::InvalidOpaqueId));
        assert_eq!(decode_block_update(&raw[..10]), Err(BlockError::Truncated));
        let mut trailing = raw.to_vec();
        trailing.push(0);
        assert_eq!(decode_block_update(&trailing), Err(BlockError::TrailingBytes));
    }
}

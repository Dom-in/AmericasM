//! Synchronized cinematic & presentation event protocol and client timeline evaluator (F11).
//!
//! Provides general-purpose, server-time-anchored scheduling primitives for synchronized
//! countdowns, animations, audio cues, camera hooks, and generic cinematic cues.
//!
//! - **Backward compatibility**: carried over reserved `NetEvent` [`EVENT_PRESENTATION_SYNC`] and
//!   gated on [`CAP_PRESENTATION_SYNC`] (`Lmp3Capabilities::from_raw(1 << 8)`), so legacy LMP2
//!   and 2.0.0 LMP3 peers never receive unknown wire frames.
//! - **Clock alignment**: leverages [`crate::net_timeline::RenderClock`] so frame-rate polling
//!   (30 / 60 / 144 FPS) is separated from network jitter and server time stays monotonic.
//! - **Zero per-frame allocations**: [`PresentationTimelinePlayer`] stores all active events and
//!   cancellation tombstones in fixed-capacity inline arrays and writes frame outputs into a
//!   caller-supplied reusable buffer.

use thiserror::Error;

use crate::lmp3::{Lmp3Capabilities, ProtocolNegotiation, negotiate_capabilities};
use crate::net_timeline::{RENDER_SLEW_MAX, RenderClock};
use crate::types::NetEntityId;

/// Reserved LMP3 capability bit for F11 synchronized presentation events (bit 8; bit 7 is
/// reserved by F09/F10 instance state/environment sync).
pub const CAP_PRESENTATION_SYNC: Lmp3Capabilities = Lmp3Capabilities::from_raw(1 << 8);

/// Reserved server -> client `NetEvent` carrying encoded [`PresentationWireMsg`] payloads.
pub const EVENT_PRESENTATION_SYNC: &str = "__americasm:pres";

/// Wire schema version for [`PresentationWireMsg`].
pub const PRESENTATION_WIRE_VERSION: u8 = 1;

/// Maximum encoded wire payload size in bytes (safely fits within MTU `MAX_PACKET_SIZE = 1200`).
pub const MAX_PRESENTATION_WIRE_BYTES: usize = 1024;

/// Maximum UTF-8 byte length of a countdown label or cinematic cue tag.
pub const MAX_PRESENTATION_TAG_LEN: usize = 64;

/// Maximum opaque metadata payload bytes on a generic [`PresentationKind::CinematicCue`].
pub const MAX_PRESENTATION_META_LEN: usize = 256;

/// Maximum simultaneous active presentation events tracked by [`PresentationTimelinePlayer`].
pub const MAX_ACTIVE_CLIENT_PRESENTATIONS: usize = 64;

/// Maximum cancellation tombstones retained by [`PresentationTimelinePlayer`] to prevent
/// delayed/reordered packets from resurrecting cancelled events.
pub const MAX_CLIENT_PRESENTATION_TOMBSTONES: usize = 128;

/// Maximum pending out-of-order control updates buffered while awaiting their `Schedule` frame.
pub const MAX_PENDING_REORDER_CONTROLS: usize = 16;

/// Default drift deadband (ms): errors within this band run at nominal 1.0x speed.
pub const DEFAULT_DRIFT_DEADBAND_MS: u32 = 25;

/// Default maximum fractional playback speed adjustment (`0.10` => `0.9x..=1.1x`).
pub const DEFAULT_DRIFT_MAX_SLEW: f32 = RENDER_SLEW_MAX as f32;

/// Default hard-snap threshold (ms): errors above this jump directly to server media time.
pub const DEFAULT_DRIFT_SNAP_MS: u32 = 250;

/// Bitmask of supported lifecycle controls for a scheduled presentation event.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct PresentationControlCaps(u8);

impl PresentationControlCaps {
    pub const NONE: Self = Self(0);
    pub const CAN_CANCEL: Self = Self(1 << 0);
    pub const CAN_PAUSE: Self = Self(1 << 1);
    pub const CAN_SEEK: Self = Self(1 << 2);
    pub const CAN_LOOP: Self = Self(1 << 3);

    pub const ALL: Self = Self(
        Self::CAN_CANCEL.0 | Self::CAN_PAUSE.0 | Self::CAN_SEEK.0 | Self::CAN_LOOP.0,
    );

    pub const STANDARD: Self = Self(Self::CAN_CANCEL.0 | Self::CAN_PAUSE.0 | Self::CAN_SEEK.0);

    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & Self::ALL.0)
    }

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Default for PresentationControlCaps {
    fn default() -> Self {
        Self::STANDARD
    }
}

/// Reason a presentation event was cancelled.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum PresentationCancelReason {
    ScriptRequested = 0,
    ResourceStopped = 1,
    PlayerDisconnected = 2,
    WorldOrBucketChanged = 3,
    Expired = 4,
    CapacityEvicted = 5,
}

impl PresentationCancelReason {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::ScriptRequested),
            1 => Some(Self::ResourceStopped),
            2 => Some(Self::PlayerDisconnected),
            3 => Some(Self::WorldOrBucketChanged),
            4 => Some(Self::Expired),
            5 => Some(Self::CapacityEvicted),
            _ => None,
        }
    }
}

/// Configurable policy for clients that receive or join an event after its `start_server_ms`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum LateArrivalPolicy {
    /// Seek directly to the live elapsed offset if still within `duration_ms`; skip if finished.
    #[default]
    SeekToLive,
    /// Skip entirely if `elapsed_ms > max_late_ms` (or if finished); otherwise seek to live.
    SkipIfLate { max_late_ms: u32 },
    /// Start locally from media offset `0` as long as the event has not yet finished on the server.
    PlayFromStartIfActive,
    /// If already finished on arrival, emit the terminal state (`Completed`) rather than skipping.
    SnapToEndState,
}

/// Configurable clock-drift compensation thresholds for client playback.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DriftCorrectionConfig {
    /// Drift errors within `[-deadband_ms, +deadband_ms]` run at nominal 1.0x speed.
    pub deadband_ms: u32,
    /// Maximum fractional speed adjustment while converging (clamped to `0.01..=0.25`).
    pub max_slew_rate: f32,
    /// Drift magnitude above which playback hard-snaps to authoritative server media time.
    pub snap_threshold_ms: u32,
}

impl Default for DriftCorrectionConfig {
    fn default() -> Self {
        Self {
            deadband_ms: DEFAULT_DRIFT_DEADBAND_MS,
            max_slew_rate: DEFAULT_DRIFT_MAX_SLEW,
            snap_threshold_ms: DEFAULT_DRIFT_SNAP_MS,
        }
    }
}

impl DriftCorrectionConfig {
    /// Returns a sanitized copy with finite, bounded parameters.
    #[inline]
    pub fn sanitized(self) -> Self {
        let deadband_ms = self.deadband_ms.min(5_000);
        let snap_threshold_ms = self.snap_threshold_ms.max(deadband_ms.saturating_add(1)).min(60_000);
        let max_slew_rate = if self.max_slew_rate.is_finite() {
            self.max_slew_rate.clamp(0.01, 0.25)
        } else {
            DEFAULT_DRIFT_MAX_SLEW
        };
        Self {
            deadband_ms,
            max_slew_rate,
            snap_threshold_ms,
        }
    }
}

/// Platform-level presentation event payload (general-purpose; no scenario/minigame logic).
#[derive(Clone, Debug, PartialEq)]
pub enum PresentationKind {
    /// Synchronized countdown timer with discrete tick interval and bounded label tag.
    Countdown {
        step_interval_ms: u32,
        label: String,
    },
    /// Synchronized animation clip bound to a networked entity (`NetEntityId::NONE` = local/scene).
    Animation {
        entity_net_id: NetEntityId,
        dict_hash: u32,
        clip_hash: u32,
        playback_rate: f32,
        flags: u32,
    },
    /// Synchronized audio cue (optional 3D spatial anchor).
    AudioCue {
        bank_hash: u32,
        cue_hash: u32,
        volume: f32,
        pitch: f32,
        spatial_pos: Option<[f32; 3]>,
        max_distance_m: f32,
    },
    /// Synchronized camera / cinematic scheduling hook.
    CameraHook {
        hook_id: u32,
        pos: [f32; 3],
        look_at: [f32; 3],
        fov_deg: f32,
        blend_in_ms: u32,
        blend_out_ms: u32,
    },
    /// Generic extensible server-timed cinematic cue carrying a bounded tag and binary metadata.
    CinematicCue {
        cue_tag: String,
        metadata: Vec<u8>,
    },
}

impl PresentationKind {
    /// Default control capabilities appropriate for this presentation kind.
    pub const fn default_control_caps(&self) -> PresentationControlCaps {
        match self {
            Self::Countdown { .. } => PresentationControlCaps::STANDARD,
            Self::Animation { .. } => PresentationControlCaps::ALL,
            Self::AudioCue { .. } => {
                PresentationControlCaps::CAN_CANCEL.union(PresentationControlCaps::CAN_SEEK)
            }
            Self::CameraHook { .. } => PresentationControlCaps::STANDARD,
            Self::CinematicCue { .. } => PresentationControlCaps::STANDARD,
        }
    }

    /// Validates all string/byte limits and finite floating-point invariants.
    pub fn validate(&self) -> Result<(), PresentationCodecError> {
        match self {
            Self::Countdown {
                step_interval_ms,
                label,
            } => {
                if *step_interval_ms == 0 {
                    return Err(PresentationCodecError::InvalidField("step_interval_ms must be > 0"));
                }
                if label.len() > MAX_PRESENTATION_TAG_LEN {
                    return Err(PresentationCodecError::LengthExceeded {
                        len: label.len(),
                        limit: MAX_PRESENTATION_TAG_LEN,
                    });
                }
            }
            Self::Animation { playback_rate, .. } => {
                if !playback_rate.is_finite() || *playback_rate <= 0.0 || *playback_rate > 8.0 {
                    return Err(PresentationCodecError::InvalidField(
                        "animation playback_rate must be finite in (0.0, 8.0]",
                    ));
                }
            }
            Self::AudioCue {
                volume,
                pitch,
                spatial_pos,
                max_distance_m,
                ..
            } => {
                if !volume.is_finite() || !(0.0..=4.0).contains(volume) {
                    return Err(PresentationCodecError::InvalidField(
                        "audio volume must be finite in 0.0..=4.0",
                    ));
                }
                if !pitch.is_finite() || !(0.25..=4.0).contains(pitch) {
                    return Err(PresentationCodecError::InvalidField(
                        "audio pitch must be finite in 0.25..=4.0",
                    ));
                }
                if !max_distance_m.is_finite() || *max_distance_m < 0.0 || *max_distance_m > 10_000.0 {
                    return Err(PresentationCodecError::InvalidField(
                        "audio max_distance_m must be finite in 0.0..=10000.0",
                    ));
                }
                if let Some(pos) = spatial_pos
                    && !pos.iter().all(|v| v.is_finite())
                {
                    return Err(PresentationCodecError::InvalidField(
                        "audio spatial_pos contains non-finite float",
                    ));
                }
            }
            Self::CameraHook {
                pos,
                look_at,
                fov_deg,
                ..
            } => {
                if !pos.iter().chain(look_at.iter()).all(|v| v.is_finite()) {
                    return Err(PresentationCodecError::InvalidField(
                        "camera hook coordinates contain non-finite float",
                    ));
                }
                if !fov_deg.is_finite() || !(10.0..=150.0).contains(fov_deg) {
                    return Err(PresentationCodecError::InvalidField(
                        "camera fov_deg must be finite in 10.0..=150.0",
                    ));
                }
            }
            Self::CinematicCue { cue_tag, metadata } => {
                if cue_tag.is_empty() || cue_tag.len() > MAX_PRESENTATION_TAG_LEN {
                    return Err(PresentationCodecError::LengthExceeded {
                        len: cue_tag.len(),
                        limit: MAX_PRESENTATION_TAG_LEN,
                    });
                }
                if metadata.len() > MAX_PRESENTATION_META_LEN {
                    return Err(PresentationCodecError::LengthExceeded {
                        len: metadata.len(),
                        limit: MAX_PRESENTATION_META_LEN,
                    });
                }
            }
        }
        Ok(())
    }
}

/// Complete authoritative specification for a scheduled presentation event.
#[derive(Clone, Debug, PartialEq)]
pub struct PresentationEventSpec {
    /// Monotonic server-assigned event identifier (`> 0`).
    pub event_id: u64,
    /// Monotonic mutation revision for out-of-order/duplicate packet fencing.
    pub revision: u32,
    /// Server timeline timestamp (ms) at which media offset `initial_media_ms` begins playing.
    pub start_server_ms: u64,
    /// Total duration of the presentation event in media milliseconds (`> 0`).
    pub duration_ms: u32,
    /// Initial media offset in milliseconds (used for seeked or late-join resync snapshots).
    pub initial_media_ms: u32,
    /// When `true`, the event is currently paused at `initial_media_ms`.
    pub paused: bool,
    /// Whether playback wraps modulo `duration_ms` (requires [`PresentationControlCaps::CAN_LOOP`]).
    pub looping: bool,
    /// Supported lifecycle controls.
    pub control_caps: PresentationControlCaps,
    /// Late-arrival catch-up / skip policy.
    pub late_policy: LateArrivalPolicy,
    /// Drift correction thresholds.
    pub drift_config: DriftCorrectionConfig,
    /// Presentation kind and hook data.
    pub kind: PresentationKind,
}

impl PresentationEventSpec {
    pub fn validate(&self) -> Result<(), PresentationCodecError> {
        if self.event_id == 0 {
            return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
        }
        if self.duration_ms == 0 {
            return Err(PresentationCodecError::InvalidField("duration_ms must be > 0"));
        }
        if self.initial_media_ms > self.duration_ms {
            return Err(PresentationCodecError::InvalidField(
                "initial_media_ms exceeds duration_ms",
            ));
        }
        if self.looping && !self.control_caps.contains(PresentationControlCaps::CAN_LOOP) {
            return Err(PresentationCodecError::InvalidField(
                "looping requested without CAN_LOOP capability",
            ));
        }
        self.kind.validate()
    }
}

/// Wire messages sent inside [`EVENT_PRESENTATION_SYNC`] `NetEvent`s.
#[derive(Clone, Debug, PartialEq)]
pub enum PresentationWireMsg {
    /// Schedule a new presentation event or deliver a late-join snapshot.
    Schedule(PresentationEventSpec),
    /// Pause an active presentation event at an authoritative media timestamp.
    Pause {
        event_id: u64,
        revision: u32,
        server_ms: u64,
        media_pos_ms: u32,
    },
    /// Resume a paused presentation event starting from `media_pos_ms` at `start_server_ms`.
    Resume {
        event_id: u64,
        revision: u32,
        start_server_ms: u64,
        media_pos_ms: u32,
    },
    /// Authoritatively seek a presentation event to `target_media_ms` anchored at `server_ms`.
    Seek {
        event_id: u64,
        revision: u32,
        server_ms: u64,
        target_media_ms: u32,
    },
    /// Authoritatively cancel a presentation event.
    Cancel {
        event_id: u64,
        revision: u32,
        server_ms: u64,
        reason: PresentationCancelReason,
    },
    /// Lightweight server clock beacon for presentation timeline alignment.
    ClockSync {
        server_ms: u64,
        sequence: u32,
    },
}

/// Wire encoding/decoding errors for [`PresentationWireMsg`].
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum PresentationCodecError {
    #[error("presentation payload truncated (needed {needed} bytes, remaining {remaining})")]
    Truncated { needed: usize, remaining: usize },
    #[error("unsupported presentation wire version {0}")]
    UnsupportedVersion(u8),
    #[error("unknown presentation wire tag {0}")]
    UnknownTag(u8),
    #[error("invalid presentation field: {0}")]
    InvalidField(&'static str),
    #[error("invalid utf-8 string in presentation payload")]
    InvalidUtf8,
    #[error("presentation field length {len} exceeds limit {limit}")]
    LengthExceeded { len: usize, limit: usize },
    #[error("encoded presentation payload {size} exceeds MTU limit {limit}")]
    PayloadTooLarge { size: usize, limit: usize },
    #[error("trailing {0} bytes in presentation payload")]
    TrailingBytes(usize),
}

const MSG_TAG_SCHEDULE: u8 = 1;
const MSG_TAG_PAUSE: u8 = 2;
const MSG_TAG_RESUME: u8 = 3;
const MSG_TAG_SEEK: u8 = 4;
const MSG_TAG_CANCEL: u8 = 5;
const MSG_TAG_CLOCK_SYNC: u8 = 6;

const KIND_TAG_COUNTDOWN: u8 = 1;
const KIND_TAG_ANIMATION: u8 = 2;
const KIND_TAG_AUDIO_CUE: u8 = 3;
const KIND_TAG_CAMERA_HOOK: u8 = 4;
const KIND_TAG_CINEMATIC_CUE: u8 = 5;

const POLICY_SEEK_TO_LIVE: u8 = 0;
const POLICY_SKIP_IF_LATE: u8 = 1;
const POLICY_PLAY_FROM_START: u8 = 2;
const POLICY_SNAP_TO_END: u8 = 3;

impl PresentationWireMsg {
    /// Encodes this wire message into `out`, clearing `out` first so callers can reuse buffers.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<(), PresentationCodecError> {
        out.clear();
        out.push(PRESENTATION_WIRE_VERSION);
        match self {
            Self::Schedule(spec) => {
                spec.validate()?;
                let drift = spec.drift_config.sanitized();
                out.push(MSG_TAG_SCHEDULE);
                out.extend_from_slice(&spec.event_id.to_le_bytes());
                out.extend_from_slice(&spec.revision.to_le_bytes());
                out.extend_from_slice(&spec.start_server_ms.to_le_bytes());
                out.extend_from_slice(&spec.duration_ms.to_le_bytes());
                out.extend_from_slice(&spec.initial_media_ms.to_le_bytes());
                let flags = u8::from(spec.paused) | (u8::from(spec.looping) << 1);
                out.push(flags);
                out.push(spec.control_caps.bits());
                match spec.late_policy {
                    LateArrivalPolicy::SeekToLive => out.push(POLICY_SEEK_TO_LIVE),
                    LateArrivalPolicy::SkipIfLate { max_late_ms } => {
                        out.push(POLICY_SKIP_IF_LATE);
                        out.extend_from_slice(&max_late_ms.to_le_bytes());
                    }
                    LateArrivalPolicy::PlayFromStartIfActive => out.push(POLICY_PLAY_FROM_START),
                    LateArrivalPolicy::SnapToEndState => out.push(POLICY_SNAP_TO_END),
                }
                out.extend_from_slice(&drift.deadband_ms.to_le_bytes());
                out.extend_from_slice(&drift.max_slew_rate.to_le_bytes());
                out.extend_from_slice(&drift.snap_threshold_ms.to_le_bytes());
                encode_kind(&spec.kind, out)?;
            }
            Self::Pause {
                event_id,
                revision,
                server_ms,
                media_pos_ms,
            } => {
                if *event_id == 0 {
                    return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
                }
                out.push(MSG_TAG_PAUSE);
                out.extend_from_slice(&event_id.to_le_bytes());
                out.extend_from_slice(&revision.to_le_bytes());
                out.extend_from_slice(&server_ms.to_le_bytes());
                out.extend_from_slice(&media_pos_ms.to_le_bytes());
            }
            Self::Resume {
                event_id,
                revision,
                start_server_ms,
                media_pos_ms,
            } => {
                if *event_id == 0 {
                    return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
                }
                out.push(MSG_TAG_RESUME);
                out.extend_from_slice(&event_id.to_le_bytes());
                out.extend_from_slice(&revision.to_le_bytes());
                out.extend_from_slice(&start_server_ms.to_le_bytes());
                out.extend_from_slice(&media_pos_ms.to_le_bytes());
            }
            Self::Seek {
                event_id,
                revision,
                server_ms,
                target_media_ms,
            } => {
                if *event_id == 0 {
                    return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
                }
                out.push(MSG_TAG_SEEK);
                out.extend_from_slice(&event_id.to_le_bytes());
                out.extend_from_slice(&revision.to_le_bytes());
                out.extend_from_slice(&server_ms.to_le_bytes());
                out.extend_from_slice(&target_media_ms.to_le_bytes());
            }
            Self::Cancel {
                event_id,
                revision,
                server_ms,
                reason,
            } => {
                if *event_id == 0 {
                    return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
                }
                out.push(MSG_TAG_CANCEL);
                out.extend_from_slice(&event_id.to_le_bytes());
                out.extend_from_slice(&revision.to_le_bytes());
                out.extend_from_slice(&server_ms.to_le_bytes());
                out.push(reason.as_u8());
            }
            Self::ClockSync {
                server_ms,
                sequence,
            } => {
                out.push(MSG_TAG_CLOCK_SYNC);
                out.extend_from_slice(&server_ms.to_le_bytes());
                out.extend_from_slice(&sequence.to_le_bytes());
            }
        }
        if out.len() > MAX_PRESENTATION_WIRE_BYTES {
            return Err(PresentationCodecError::PayloadTooLarge {
                size: out.len(),
                limit: MAX_PRESENTATION_WIRE_BYTES,
            });
        }
        Ok(())
    }

    /// Convenience allocating encoder.
    pub fn encode(&self) -> Result<Vec<u8>, PresentationCodecError> {
        let mut buf = Vec::with_capacity(96);
        self.encode_into(&mut buf)?;
        Ok(buf)
    }

    /// Decodes a [`PresentationWireMsg`] from raw wire bytes with strict validation.
    pub fn decode(bytes: &[u8]) -> Result<Self, PresentationCodecError> {
        if bytes.len() > MAX_PRESENTATION_WIRE_BYTES {
            return Err(PresentationCodecError::PayloadTooLarge {
                size: bytes.len(),
                limit: MAX_PRESENTATION_WIRE_BYTES,
            });
        }
        let mut r = WireReader::new(bytes);
        let version = r.read_u8()?;
        if version != PRESENTATION_WIRE_VERSION {
            return Err(PresentationCodecError::UnsupportedVersion(version));
        }
        let tag = r.read_u8()?;
        let msg = match tag {
            MSG_TAG_SCHEDULE => {
                let event_id = r.read_u64()?;
                let revision = r.read_u32()?;
                let start_server_ms = r.read_u64()?;
                let duration_ms = r.read_u32()?;
                let initial_media_ms = r.read_u32()?;
                let flags = r.read_u8()?;
                let paused = (flags & 1) != 0;
                let looping = (flags & 2) != 0;
                let control_caps = PresentationControlCaps::from_bits(r.read_u8()?);
                let late_policy = match r.read_u8()? {
                    POLICY_SEEK_TO_LIVE => LateArrivalPolicy::SeekToLive,
                    POLICY_SKIP_IF_LATE => LateArrivalPolicy::SkipIfLate {
                        max_late_ms: r.read_u32()?,
                    },
                    POLICY_PLAY_FROM_START => LateArrivalPolicy::PlayFromStartIfActive,
                    POLICY_SNAP_TO_END => LateArrivalPolicy::SnapToEndState,
                    other => return Err(PresentationCodecError::UnknownTag(other)),
                };
                let deadband_ms = r.read_u32()?;
                let max_slew_rate = r.read_f32()?;
                let snap_threshold_ms = r.read_u32()?;
                if !max_slew_rate.is_finite() {
                    return Err(PresentationCodecError::InvalidField(
                        "drift max_slew_rate is non-finite",
                    ));
                }
                let drift_config = DriftCorrectionConfig {
                    deadband_ms,
                    max_slew_rate,
                    snap_threshold_ms,
                }
                .sanitized();
                let kind = decode_kind(&mut r)?;
                let spec = PresentationEventSpec {
                    event_id,
                    revision,
                    start_server_ms,
                    duration_ms,
                    initial_media_ms,
                    paused,
                    looping,
                    control_caps,
                    late_policy,
                    drift_config,
                    kind,
                };
                spec.validate()?;
                Self::Schedule(spec)
            }
            MSG_TAG_PAUSE => {
                let event_id = r.read_u64()?;
                if event_id == 0 {
                    return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
                }
                Self::Pause {
                    event_id,
                    revision: r.read_u32()?,
                    server_ms: r.read_u64()?,
                    media_pos_ms: r.read_u32()?,
                }
            }
            MSG_TAG_RESUME => {
                let event_id = r.read_u64()?;
                if event_id == 0 {
                    return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
                }
                Self::Resume {
                    event_id,
                    revision: r.read_u32()?,
                    start_server_ms: r.read_u64()?,
                    media_pos_ms: r.read_u32()?,
                }
            }
            MSG_TAG_SEEK => {
                let event_id = r.read_u64()?;
                if event_id == 0 {
                    return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
                }
                Self::Seek {
                    event_id,
                    revision: r.read_u32()?,
                    server_ms: r.read_u64()?,
                    target_media_ms: r.read_u32()?,
                }
            }
            MSG_TAG_CANCEL => {
                let event_id = r.read_u64()?;
                if event_id == 0 {
                    return Err(PresentationCodecError::InvalidField("event_id must be > 0"));
                }
                let revision = r.read_u32()?;
                let server_ms = r.read_u64()?;
                let reason = PresentationCancelReason::from_u8(r.read_u8()?)
                    .ok_or(PresentationCodecError::InvalidField("unknown cancel reason"))?;
                Self::Cancel {
                    event_id,
                    revision,
                    server_ms,
                    reason,
                }
            }
            MSG_TAG_CLOCK_SYNC => Self::ClockSync {
                server_ms: r.read_u64()?,
                sequence: r.read_u32()?,
            },
            other => return Err(PresentationCodecError::UnknownTag(other)),
        };
        if r.remaining() != 0 {
            return Err(PresentationCodecError::TrailingBytes(r.remaining()));
        }
        Ok(msg)
    }
}

fn encode_kind(kind: &PresentationKind, out: &mut Vec<u8>) -> Result<(), PresentationCodecError> {
    match kind {
        PresentationKind::Countdown {
            step_interval_ms,
            label,
        } => {
            out.push(KIND_TAG_COUNTDOWN);
            out.extend_from_slice(&step_interval_ms.to_le_bytes());
            encode_str(label, MAX_PRESENTATION_TAG_LEN, out)?;
        }
        PresentationKind::Animation {
            entity_net_id,
            dict_hash,
            clip_hash,
            playback_rate,
            flags,
        } => {
            out.push(KIND_TAG_ANIMATION);
            out.extend_from_slice(&entity_net_id.raw().to_le_bytes());
            out.extend_from_slice(&dict_hash.to_le_bytes());
            out.extend_from_slice(&clip_hash.to_le_bytes());
            out.extend_from_slice(&playback_rate.to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
        }
        PresentationKind::AudioCue {
            bank_hash,
            cue_hash,
            volume,
            pitch,
            spatial_pos,
            max_distance_m,
        } => {
            out.push(KIND_TAG_AUDIO_CUE);
            out.extend_from_slice(&bank_hash.to_le_bytes());
            out.extend_from_slice(&cue_hash.to_le_bytes());
            out.extend_from_slice(&volume.to_le_bytes());
            out.extend_from_slice(&pitch.to_le_bytes());
            out.extend_from_slice(&max_distance_m.to_le_bytes());
            match spatial_pos {
                Some(p) => {
                    out.push(1);
                    for c in p {
                        out.extend_from_slice(&c.to_le_bytes());
                    }
                }
                None => out.push(0),
            }
        }
        PresentationKind::CameraHook {
            hook_id,
            pos,
            look_at,
            fov_deg,
            blend_in_ms,
            blend_out_ms,
        } => {
            out.push(KIND_TAG_CAMERA_HOOK);
            out.extend_from_slice(&hook_id.to_le_bytes());
            for c in pos {
                out.extend_from_slice(&c.to_le_bytes());
            }
            for c in look_at {
                out.extend_from_slice(&c.to_le_bytes());
            }
            out.extend_from_slice(&fov_deg.to_le_bytes());
            out.extend_from_slice(&blend_in_ms.to_le_bytes());
            out.extend_from_slice(&blend_out_ms.to_le_bytes());
        }
        PresentationKind::CinematicCue { cue_tag, metadata } => {
            out.push(KIND_TAG_CINEMATIC_CUE);
            encode_str(cue_tag, MAX_PRESENTATION_TAG_LEN, out)?;
            if metadata.len() > MAX_PRESENTATION_META_LEN {
                return Err(PresentationCodecError::LengthExceeded {
                    len: metadata.len(),
                    limit: MAX_PRESENTATION_META_LEN,
                });
            }
            out.extend_from_slice(&(metadata.len() as u16).to_le_bytes());
            out.extend_from_slice(metadata);
        }
    }
    Ok(())
}

fn decode_kind(r: &mut WireReader<'_>) -> Result<PresentationKind, PresentationCodecError> {
    let tag = r.read_u8()?;
    match tag {
        KIND_TAG_COUNTDOWN => Ok(PresentationKind::Countdown {
            step_interval_ms: r.read_u32()?,
            label: r.read_str(MAX_PRESENTATION_TAG_LEN)?,
        }),
        KIND_TAG_ANIMATION => Ok(PresentationKind::Animation {
            entity_net_id: NetEntityId(r.read_u32()?),
            dict_hash: r.read_u32()?,
            clip_hash: r.read_u32()?,
            playback_rate: r.read_f32()?,
            flags: r.read_u32()?,
        }),
        KIND_TAG_AUDIO_CUE => {
            let bank_hash = r.read_u32()?;
            let cue_hash = r.read_u32()?;
            let volume = r.read_f32()?;
            let pitch = r.read_f32()?;
            let max_distance_m = r.read_f32()?;
            let spatial_pos = match r.read_u8()? {
                0 => None,
                1 => Some([r.read_f32()?, r.read_f32()?, r.read_f32()?]),
                _ => {
                    return Err(PresentationCodecError::InvalidField(
                        "invalid spatial_pos discriminant",
                    ));
                }
            };
            Ok(PresentationKind::AudioCue {
                bank_hash,
                cue_hash,
                volume,
                pitch,
                spatial_pos,
                max_distance_m,
            })
        }
        KIND_TAG_CAMERA_HOOK => Ok(PresentationKind::CameraHook {
            hook_id: r.read_u32()?,
            pos: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
            look_at: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
            fov_deg: r.read_f32()?,
            blend_in_ms: r.read_u32()?,
            blend_out_ms: r.read_u32()?,
        }),
        KIND_TAG_CINEMATIC_CUE => {
            let cue_tag = r.read_str(MAX_PRESENTATION_TAG_LEN)?;
            let meta_len = usize::from(r.read_u16()?);
            if meta_len > MAX_PRESENTATION_META_LEN {
                return Err(PresentationCodecError::LengthExceeded {
                    len: meta_len,
                    limit: MAX_PRESENTATION_META_LEN,
                });
            }
            let metadata = r.read_bytes(meta_len)?.to_vec();
            Ok(PresentationKind::CinematicCue { cue_tag, metadata })
        }
        other => Err(PresentationCodecError::UnknownTag(other)),
    }
}

fn encode_str(s: &str, limit: usize, out: &mut Vec<u8>) -> Result<(), PresentationCodecError> {
    if s.len() > limit {
        return Err(PresentationCodecError::LengthExceeded {
            len: s.len(),
            limit,
        });
    }
    out.extend_from_slice(&(s.len() as u16).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

struct WireReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> WireReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], PresentationCodecError> {
        if self.remaining() < n {
            return Err(PresentationCodecError::Truncated {
                needed: n,
                remaining: self.remaining(),
            });
        }
        let slice = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, PresentationCodecError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, PresentationCodecError> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, PresentationCodecError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, PresentationCodecError> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_f32(&mut self) -> Result<f32, PresentationCodecError> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_str(&mut self, limit: usize) -> Result<String, PresentationCodecError> {
        let len = usize::from(self.read_u16()?);
        if len > limit {
            return Err(PresentationCodecError::LengthExceeded { len, limit });
        }
        let raw = self.read_bytes(len)?;
        std::str::from_utf8(raw)
            .map(str::to_owned)
            .map_err(|_| PresentationCodecError::InvalidUtf8)
    }
}

/// Checks whether a peer's negotiated capability set supports F11 synchronized presentation events.
///
/// Legacy LMP2 and 2.0.0 LMP3 peers never advertise [`CAP_PRESENTATION_SYNC`], so servers gate
/// all [`EVENT_PRESENTATION_SYNC`] sends with this helper.
#[inline]
pub const fn peer_supports_presentation_sync(peer_caps: Lmp3Capabilities) -> bool {
    peer_caps.contains(CAP_PRESENTATION_SYNC)
}

/// Negotiates extended capabilities including [`CAP_PRESENTATION_SYNC`] while preserving full
/// LMP2/LMP3 fallback semantics from [`negotiate_capabilities`].
#[inline]
pub const fn negotiate_presentation_capabilities(
    client_caps: Lmp3Capabilities,
    server_caps: Lmp3Capabilities,
) -> (ProtocolNegotiation, bool) {
    let base = negotiate_capabilities(client_caps, server_caps);
    let pres_active = client_caps.contains(CAP_PRESENTATION_SYNC)
        && server_caps.contains(CAP_PRESENTATION_SYNC);
    (base, pres_active)
}

// ============================================================================
// Client-side zero-allocation synchronized presentation timeline player
// ============================================================================

/// Current playback phase of a client-tracked presentation event.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ClientPlaybackState {
    /// Waiting for server timeline to reach `start_server_ms`.
    Scheduled,
    /// Actively playing with drift-corrected media position.
    Playing,
    /// Authoritatively paused at a fixed media position.
    Paused,
    /// Reached `duration_ms` (or snapped to terminal state on late arrival).
    Completed,
    /// Cancelled by server or skipped by late-arrival policy.
    Cancelled,
}

/// Zero-allocation frame action emitted by [`PresentationTimelinePlayer::tick`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PresentationFrameEvent {
    pub event_id: u64,
    pub state: ClientPlaybackState,
    /// Current drift-corrected media position in milliseconds (`0..=duration_ms`).
    pub media_pos_ms: u32,
    /// Normalized playback progress in `0.0..=1.0`.
    pub progress: f32,
    /// Effective playback speed multiplier applied this frame (`0.0` if scheduled/paused,
    /// `0.9..=1.1` during slew convergence, `1.0` inside deadband).
    pub playback_speed: f32,
    /// Signed drift error in ms (`authoritative_media_ms - local_media_ms`) before correction.
    pub drift_ms: i32,
    /// `true` on the exact frame this event transitioned into `Playing`.
    pub started_this_frame: bool,
    /// `true` on the exact frame a countdown step boundary ticked over.
    pub countdown_step_index: Option<u32>,
    /// `true` when a hard snap was required to catch up to server time.
    pub snapped_this_frame: bool,
    /// Cancellation reason when `state == ClientPlaybackState::Cancelled`.
    pub cancel_reason: Option<PresentationCancelReason>,
}

/// Active slot stored inline inside [`PresentationTimelinePlayer`].
#[derive(Clone, Debug)]
struct ActivePresentationSlot {
    spec: PresentationEventSpec,
    state: ClientPlaybackState,
    /// Anchor server timestamp (ms) where `anchor_media_ms` occurs.
    anchor_server_ms: u64,
    anchor_media_ms: u32,
    /// Smooth local media cursor (ms) advanced per frame with slew/snap drift control.
    local_media_ms: f64,
    /// Last countdown step index emitted (for discrete countdown ticks).
    last_countdown_step: Option<u32>,
    /// Whether this event started locally from `0` under `PlayFromStartIfActive`.
    local_offset_shift_ms: i64,
    /// Pending one-shot cancel reason to emit before retiring the slot.
    pending_cancel: Option<PresentationCancelReason>,
    /// True once `started_this_frame` has been emitted.
    emitted_start: bool,
    /// True when `SnapToEndState` triggered on late arrival.
    emit_completed_once: bool,
}

/// Per-event tombstone preventing delayed/reordered `Schedule` or control messages from
/// resurrecting a cancelled or superseded event.
#[derive(Copy, Clone, Debug, Default)]
struct PresentationTombstone {
    event_id: u64,
    highest_revision: u32,
    cancelled: bool,
}

/// Out-of-order control message received before its matching `Schedule` packet arrived.
#[derive(Copy, Clone, Debug)]
enum PendingControlKind {
    Pause { server_ms: u64, media_pos_ms: u32 },
    Resume { start_server_ms: u64, media_pos_ms: u32 },
    Seek { server_ms: u64, target_media_ms: u32 },
}

#[derive(Copy, Clone, Debug)]
struct PendingControl {
    event_id: u64,
    revision: u32,
    kind: PendingControlKind,
}

/// Zero-allocation evaluated hook output for client render/audio/camera/animation systems.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum PresentationHookSample<'a> {
    Countdown {
        remaining_ms: u32,
        total_steps: u32,
        current_step: u32,
        label: &'a str,
    },
    Animation {
        entity_net_id: NetEntityId,
        dict_hash: u32,
        clip_hash: u32,
        normalized_phase: f32,
        effective_rate: f32,
        flags: u32,
    },
    AudioCue {
        bank_hash: u32,
        cue_hash: u32,
        seek_offset_ms: u32,
        volume: f32,
        pitch: f32,
        spatial_pos: Option<[f32; 3]>,
        max_distance_m: f32,
    },
    CameraHook {
        hook_id: u32,
        pos: [f32; 3],
        look_at: [f32; 3],
        fov_deg: f32,
        blend_weight: f32,
    },
    CinematicCue {
        cue_tag: &'a str,
        elapsed_ms: u32,
        metadata: &'a [u8],
    },
}

/// Computes a zero-allocation typed hook sample from a presentation spec and frame state.
pub fn evaluate_hook_sample<'a>(
    spec: &'a PresentationEventSpec,
    frame: &PresentationFrameEvent,
) -> PresentationHookSample<'a> {
    let dur = spec.duration_ms.max(1);
    let pos = frame.media_pos_ms.min(dur);
    match &spec.kind {
        PresentationKind::Countdown {
            step_interval_ms,
            label,
        } => {
            let step = (*step_interval_ms).max(1);
            PresentationHookSample::Countdown {
                remaining_ms: dur.saturating_sub(pos),
                total_steps: dur.div_ceil(step),
                current_step: pos / step,
                label: label.as_str(),
            }
        }
        PresentationKind::Animation {
            entity_net_id,
            dict_hash,
            clip_hash,
            playback_rate,
            flags,
        } => PresentationHookSample::Animation {
            entity_net_id: *entity_net_id,
            dict_hash: *dict_hash,
            clip_hash: *clip_hash,
            normalized_phase: (pos as f32 / dur as f32).clamp(0.0, 1.0),
            effective_rate: playback_rate * frame.playback_speed,
            flags: *flags,
        },
        PresentationKind::AudioCue {
            bank_hash,
            cue_hash,
            volume,
            pitch,
            spatial_pos,
            max_distance_m,
        } => PresentationHookSample::AudioCue {
            bank_hash: *bank_hash,
            cue_hash: *cue_hash,
            seek_offset_ms: pos,
            volume: *volume,
            pitch: pitch * frame.playback_speed.max(0.5),
            spatial_pos: *spatial_pos,
            max_distance_m: *max_distance_m,
        },
        PresentationKind::CameraHook {
            hook_id,
            pos: cam_pos,
            look_at,
            fov_deg,
            blend_in_ms,
            blend_out_ms,
        } => {
            let in_weight = if *blend_in_ms == 0 {
                1.0
            } else {
                (pos as f32 / *blend_in_ms as f32).clamp(0.0, 1.0)
            };
            let remaining = dur.saturating_sub(pos);
            let out_weight = if *blend_out_ms == 0 {
                1.0
            } else {
                (remaining as f32 / *blend_out_ms as f32).clamp(0.0, 1.0)
            };
            let blend_weight = if matches!(
                frame.state,
                ClientPlaybackState::Playing | ClientPlaybackState::Paused
            ) {
                in_weight.min(out_weight)
            } else {
                0.0
            };
            PresentationHookSample::CameraHook {
                hook_id: *hook_id,
                pos: *cam_pos,
                look_at: *look_at,
                fov_deg: *fov_deg,
                blend_weight,
            }
        }
        PresentationKind::CinematicCue { cue_tag, metadata } => {
            PresentationHookSample::CinematicCue {
                cue_tag: cue_tag.as_str(),
                elapsed_ms: pos,
                metadata: metadata.as_slice(),
            }
        }
    }
}

/// Telemetry counters exposed by [`PresentationTimelinePlayer`].
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct PresentationPlayerStats {
    pub active_count: usize,
    pub total_started: u64,
    pub total_completed: u64,
    pub total_cancelled: u64,
    pub total_skipped_late: u64,
    pub total_stale_rejected: u64,
    pub total_drift_snaps: u64,
}

/// Number of recent RTT samples retained for fastest-path half-RTT latency compensation.
pub const PRESENTATION_RTT_WINDOW: usize = 32;

/// Client-side presentation timeline evaluator backed by [`RenderClock`].
///
/// Pre-allocates fixed inline slot and tombstone tables so [`Self::tick`] performs **zero**
/// per-frame heap allocations across arbitrary client FPS (30 / 60 / 144 Hz).
#[derive(Clone, Debug)]
pub struct PresentationTimelinePlayer {
    clock: RenderClock,
    rtt_samples_ms: [u32; PRESENTATION_RTT_WINDOW],
    rtt_len: usize,
    rtt_head: usize,
    min_half_rtt_ms: u64,
    slots: [Option<ActivePresentationSlot>; MAX_ACTIVE_CLIENT_PRESENTATIONS],
    tombstones: [PresentationTombstone; MAX_CLIENT_PRESENTATION_TOMBSTONES],
    tombstone_cursor: usize,
    pending_controls: [Option<PendingControl>; MAX_PENDING_REORDER_CONTROLS],
    pending_control_cursor: usize,
    last_tick_local_ms: Option<u64>,
    stats: PresentationPlayerStats,
}

impl Default for PresentationTimelinePlayer {
    fn default() -> Self {
        Self::new(40.0)
    }
}

impl PresentationTimelinePlayer {
    /// Creates a new timeline player expecting server snapshots every `nominal_interval_ms`.
    pub fn new(nominal_interval_ms: f32) -> Self {
        Self {
            clock: RenderClock::new(nominal_interval_ms),
            rtt_samples_ms: [0; PRESENTATION_RTT_WINDOW],
            rtt_len: 0,
            rtt_head: 0,
            min_half_rtt_ms: 0,
            slots: std::array::from_fn(|_| None),
            tombstones: [PresentationTombstone::default(); MAX_CLIENT_PRESENTATION_TOMBSTONES],
            tombstone_cursor: 0,
            pending_controls: [None; MAX_PENDING_REORDER_CONTROLS],
            pending_control_cursor: 0,
            last_tick_local_ms: None,
            stats: PresentationPlayerStats::default(),
        }
    }

    /// Resets clock, active events, and tombstones (e.g. on disconnect / reconnect).
    pub fn reset(&mut self) {
        self.clock.reset();
        self.rtt_samples_ms = [0; PRESENTATION_RTT_WINDOW];
        self.rtt_len = 0;
        self.rtt_head = 0;
        self.min_half_rtt_ms = 0;
        self.slots.fill(None);
        self.tombstones = [PresentationTombstone::default(); MAX_CLIENT_PRESENTATION_TOMBSTONES];
        self.tombstone_cursor = 0;
        self.pending_controls = [None; MAX_PENDING_REORDER_CONTROLS];
        self.pending_control_cursor = 0;
        self.last_tick_local_ms = None;
        self.stats = PresentationPlayerStats::default();
    }

    /// Records a measured round-trip time sample (ms) from transport Ping/Pong.
    ///
    /// Uses a windowed minimum (`min_rtt / 2`) matching [`RenderClock`]'s fastest-path
    /// offset so clients with widely differing latencies (e.g. 30 ms vs 220 ms RTT)
    /// converge on the exact same wall-clock server instant without jitter amplification.
    pub fn observe_rtt_ms(&mut self, rtt_ms: u32) {
        let clamped = rtt_ms.min(5_000);
        if self.rtt_len < PRESENTATION_RTT_WINDOW {
            self.rtt_samples_ms[(self.rtt_head + self.rtt_len) % PRESENTATION_RTT_WINDOW] = clamped;
            self.rtt_len += 1;
        } else {
            self.rtt_samples_ms[self.rtt_head] = clamped;
            self.rtt_head = (self.rtt_head + 1) % PRESENTATION_RTT_WINDOW;
        }
        let min_rtt = (0..self.rtt_len)
            .map(|i| self.rtt_samples_ms[(self.rtt_head + i) % PRESENTATION_RTT_WINDOW])
            .min()
            .unwrap_or(clamped);
        self.min_half_rtt_ms = u64::from(min_rtt / 2);
    }

    /// Current fastest-path one-way latency compensation in ms (`min_rtt / 2`).
    #[inline]
    pub fn one_way_compensation_ms(&self) -> u64 {
        self.min_half_rtt_ms
    }

    /// Feeds a polled server timestamp observation into the underlying [`RenderClock`].
    #[inline]
    pub fn observe_server_clock(&mut self, local_ms: u64, server_ms: u64, poll_gap_ms: u64) {
        self.clock.observe_polled(local_ms, server_ms, poll_gap_ms);
    }

    /// Best current estimate of wall-clock server timeline time (ms) at `local_ms`,
    /// including fastest-path half-RTT compensation when [`Self::observe_rtt_ms`] has been fed.
    #[inline]
    pub fn estimated_server_ms(&self, local_ms: u64) -> Option<u64> {
        self.clock
            .server_now_ms(local_ms)
            .map(|v| v.saturating_add(self.min_half_rtt_ms))
    }

    /// Read-only access to the underlying [`RenderClock`].
    #[inline]
    pub fn render_clock(&self) -> &RenderClock {
        &self.clock
    }

    /// Current diagnostic statistics.
    #[inline]
    pub fn stats(&self) -> PresentationPlayerStats {
        let mut s = self.stats;
        s.active_count = self.active_count();
        s
    }

    /// Number of currently occupied presentation slots.
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Looks up the active spec for `event_id`, if present.
    pub fn active_spec(&self, event_id: u64) -> Option<&PresentationEventSpec> {
        self.slots
            .iter()
            .flatten()
            .find(|s| s.spec.event_id == event_id)
            .map(|s| &s.spec)
    }

    /// Applies an incoming [`PresentationWireMsg`] received at `local_ms`.
    ///
    /// Returns `true` if the message updated player state; `false` if rejected as stale,
    /// duplicate, out-of-order after cancellation, or skipped by late-arrival policy.
    pub fn apply_wire_msg(
        &mut self,
        msg: PresentationWireMsg,
        local_ms: u64,
        poll_gap_ms: u64,
    ) -> bool {
        match msg {
            PresentationWireMsg::ClockSync { server_ms, .. } => {
                self.clock.observe_polled(local_ms, server_ms, poll_gap_ms);
                true
            }
            PresentationWireMsg::Schedule(mut spec) => {
                if spec.validate().is_err() {
                    return false;
                }
                if self.is_cancelled_at_or_above(spec.event_id, spec.revision) {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                // Check if a newer non-cancel control (Pause/Resume/Seek) arrived out of order
                // before this Schedule packet; if so, fold it directly into the initial spec.
                let pending = self.take_pending_control(spec.event_id);
                if let Some(ctrl) = pending
                    && ctrl.revision > spec.revision
                {
                    match ctrl.kind {
                        PendingControlKind::Pause {
                            server_ms,
                            media_pos_ms,
                        } if spec
                            .control_caps
                            .contains(PresentationControlCaps::CAN_PAUSE) =>
                        {
                            spec.revision = ctrl.revision;
                            spec.paused = true;
                            spec.start_server_ms = server_ms;
                            spec.initial_media_ms = media_pos_ms.min(spec.duration_ms);
                        }
                        PendingControlKind::Resume {
                            start_server_ms,
                            media_pos_ms,
                        } if spec
                            .control_caps
                            .contains(PresentationControlCaps::CAN_PAUSE) =>
                        {
                            spec.revision = ctrl.revision;
                            spec.paused = false;
                            spec.start_server_ms = start_server_ms;
                            spec.initial_media_ms = media_pos_ms.min(spec.duration_ms);
                        }
                        PendingControlKind::Seek {
                            server_ms,
                            target_media_ms,
                        } if spec
                            .control_caps
                            .contains(PresentationControlCaps::CAN_SEEK) =>
                        {
                            spec.revision = ctrl.revision;
                            spec.start_server_ms = server_ms;
                            spec.initial_media_ms = target_media_ms.min(spec.duration_ms);
                        }
                        _ => {}
                    }
                }
                if self.is_fenced(spec.event_id, spec.revision) {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                self.record_revision(spec.event_id, spec.revision, false);

                let server_now = self
                    .estimated_server_ms(local_ms)
                    .unwrap_or(spec.start_server_ms);

                // If an existing slot holds this event with an older revision, update in place.
                if let Some(existing) = self
                    .slots
                    .iter_mut()
                    .flatten()
                    .find(|s| s.spec.event_id == spec.event_id)
                {
                    if spec.revision <= existing.spec.revision {
                        self.stats.total_stale_rejected =
                            self.stats.total_stale_rejected.saturating_add(1);
                        return false;
                    }
                    let was_cancelled = existing.pending_cancel.is_some()
                        || existing.state == ClientPlaybackState::Cancelled;
                    existing.anchor_server_ms = spec.start_server_ms;
                    existing.anchor_media_ms = spec.initial_media_ms;
                    existing.local_offset_shift_ms = 0;
                    existing.last_countdown_step = None;
                    existing.pending_cancel = None;
                    existing.emit_completed_once = false;
                    if spec.paused {
                        existing.state = ClientPlaybackState::Paused;
                        existing.local_media_ms = f64::from(spec.initial_media_ms);
                    } else if server_now < spec.start_server_ms {
                        existing.state = ClientPlaybackState::Scheduled;
                        existing.local_media_ms = f64::from(spec.initial_media_ms);
                        existing.emitted_start = false;
                    } else {
                        existing.state = ClientPlaybackState::Playing;
                        let elapsed = server_now.saturating_sub(spec.start_server_ms);
                        let raw = u64::from(spec.initial_media_ms).saturating_add(elapsed);
                        let eff = if spec.looping {
                            (raw % u64::from(spec.duration_ms.max(1))) as u32
                        } else {
                            raw.min(u64::from(spec.duration_ms)) as u32
                        };
                        existing.local_media_ms = f64::from(eff);
                        if was_cancelled {
                            existing.emitted_start = false;
                        }
                    }
                    existing.spec = spec;
                    return true;
                }

                // Evaluate late-arrival policy when arriving past start_server_ms.
                let mut local_offset_shift_ms = 0i64;
                let mut anchor_media_ms = spec.initial_media_ms;
                let mut initial_state = if spec.paused {
                    ClientPlaybackState::Paused
                } else if server_now < spec.start_server_ms {
                    ClientPlaybackState::Scheduled
                } else {
                    ClientPlaybackState::Playing
                };
                let mut initial_local_media = f64::from(spec.initial_media_ms);
                let mut emit_completed_once = false;

                if !spec.paused && server_now > spec.start_server_ms {
                    let late_ms = server_now.saturating_sub(spec.start_server_ms);
                    let raw_media_ms = u64::from(spec.initial_media_ms).saturating_add(late_ms);
                    let finished = !spec.looping && raw_media_ms >= u64::from(spec.duration_ms);

                    match spec.late_policy {
                        LateArrivalPolicy::SeekToLive => {
                            if finished {
                                self.stats.total_skipped_late =
                                    self.stats.total_skipped_late.saturating_add(1);
                                self.record_revision(spec.event_id, spec.revision, true);
                                return false;
                            }
                            let eff = if spec.looping {
                                (raw_media_ms % u64::from(spec.duration_ms)) as u32
                            } else {
                                raw_media_ms.min(u64::from(spec.duration_ms)) as u32
                            };
                            initial_local_media = f64::from(eff);
                        }
                        LateArrivalPolicy::SkipIfLate { max_late_ms } => {
                            if finished || late_ms > u64::from(max_late_ms) {
                                self.stats.total_skipped_late =
                                    self.stats.total_skipped_late.saturating_add(1);
                                self.record_revision(spec.event_id, spec.revision, true);
                                return false;
                            }
                            let eff = if spec.looping {
                                (raw_media_ms % u64::from(spec.duration_ms)) as u32
                            } else {
                                raw_media_ms.min(u64::from(spec.duration_ms)) as u32
                            };
                            initial_local_media = f64::from(eff);
                        }
                        LateArrivalPolicy::PlayFromStartIfActive => {
                            if finished {
                                self.stats.total_skipped_late =
                                    self.stats.total_skipped_late.saturating_add(1);
                                self.record_revision(spec.event_id, spec.revision, true);
                                return false;
                            }
                            // Shift local anchor and zero anchor_media_ms so playback genuinely
                            // starts at media offset 0 at `server_now`.
                            anchor_media_ms = 0;
                            local_offset_shift_ms = late_ms.min(i64::MAX as u64) as i64;
                            initial_local_media = 0.0;
                        }
                        LateArrivalPolicy::SnapToEndState => {
                            if finished {
                                initial_state = ClientPlaybackState::Completed;
                                initial_local_media = f64::from(spec.duration_ms);
                                emit_completed_once = true;
                            } else {
                                let eff = if spec.looping {
                                    (raw_media_ms % u64::from(spec.duration_ms)) as u32
                                } else {
                                    raw_media_ms.min(u64::from(spec.duration_ms)) as u32
                                };
                                initial_local_media = f64::from(eff);
                            }
                        }
                    }
                }

                let Some(free_slot) = self.slots.iter_mut().find(|s| s.is_none()) else {
                    return false;
                };
                *free_slot = Some(ActivePresentationSlot {
                    anchor_server_ms: spec.start_server_ms,
                    anchor_media_ms,
                    local_media_ms: initial_local_media,
                    state: initial_state,
                    last_countdown_step: None,
                    local_offset_shift_ms,
                    pending_cancel: None,
                    emitted_start: false,
                    emit_completed_once,
                    spec,
                });
                true
            }
            PresentationWireMsg::Pause {
                event_id,
                revision,
                server_ms,
                media_pos_ms,
            } => {
                self.clock.observe_polled(local_ms, server_ms, poll_gap_ms);
                if self.is_fenced(event_id, revision) {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                let Some(slot) = self
                    .slots
                    .iter_mut()
                    .flatten()
                    .find(|s| s.spec.event_id == event_id)
                else {
                    if self.buffer_pending_control(PendingControl {
                        event_id,
                        revision,
                        kind: PendingControlKind::Pause {
                            server_ms,
                            media_pos_ms,
                        },
                    }) {
                        return true;
                    }
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                };
                if revision <= slot.spec.revision
                    || !slot
                        .spec
                        .control_caps
                        .contains(PresentationControlCaps::CAN_PAUSE)
                {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                let clamped = media_pos_ms.min(slot.spec.duration_ms);
                slot.spec.revision = revision;
                slot.spec.paused = true;
                slot.anchor_server_ms = server_ms;
                slot.anchor_media_ms = clamped;
                slot.local_media_ms = f64::from(clamped);
                slot.local_offset_shift_ms = 0;
                slot.state = ClientPlaybackState::Paused;
                self.record_revision(event_id, revision, false);
                true
            }
            PresentationWireMsg::Resume {
                event_id,
                revision,
                start_server_ms,
                media_pos_ms,
            } => {
                // Never feed `start_server_ms` into `RenderClock::observe_polled`: `Resume`
                // intentionally carries a scheduled *future* server instant (`now + delay`),
                // which would pull `SenderTimeline::min` down and corrupt all active timelines.
                if self.is_fenced(event_id, revision) {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                let server_now = self.estimated_server_ms(local_ms);
                let Some(slot) = self
                    .slots
                    .iter_mut()
                    .flatten()
                    .find(|s| s.spec.event_id == event_id)
                else {
                    if self.buffer_pending_control(PendingControl {
                        event_id,
                        revision,
                        kind: PendingControlKind::Resume {
                            start_server_ms,
                            media_pos_ms,
                        },
                    }) {
                        return true;
                    }
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                };
                if revision <= slot.spec.revision {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                let clamped = media_pos_ms.min(slot.spec.duration_ms);
                slot.spec.revision = revision;
                slot.spec.paused = false;
                slot.anchor_server_ms = start_server_ms;
                slot.anchor_media_ms = clamped;
                slot.local_offset_shift_ms = 0;
                if let Some(now_srv) = server_now {
                    if now_srv < start_server_ms {
                        slot.state = ClientPlaybackState::Scheduled;
                        slot.local_media_ms = f64::from(clamped);
                    } else {
                        slot.state = ClientPlaybackState::Playing;
                        let elapsed = now_srv.saturating_sub(start_server_ms);
                        let raw = u64::from(clamped).saturating_add(elapsed);
                        let eff = if slot.spec.looping {
                            (raw % u64::from(slot.spec.duration_ms.max(1))) as u32
                        } else {
                            raw.min(u64::from(slot.spec.duration_ms)) as u32
                        };
                        slot.local_media_ms = f64::from(eff);
                    }
                } else {
                    slot.state = ClientPlaybackState::Playing;
                    slot.local_media_ms = f64::from(clamped);
                }
                self.record_revision(event_id, revision, false);
                true
            }
            PresentationWireMsg::Seek {
                event_id,
                revision,
                server_ms,
                target_media_ms,
            } => {
                self.clock.observe_polled(local_ms, server_ms, poll_gap_ms);
                if self.is_fenced(event_id, revision) {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                let Some(slot) = self
                    .slots
                    .iter_mut()
                    .flatten()
                    .find(|s| s.spec.event_id == event_id)
                else {
                    if self.buffer_pending_control(PendingControl {
                        event_id,
                        revision,
                        kind: PendingControlKind::Seek {
                            server_ms,
                            target_media_ms,
                        },
                    }) {
                        return true;
                    }
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                };
                if revision <= slot.spec.revision
                    || !slot
                        .spec
                        .control_caps
                        .contains(PresentationControlCaps::CAN_SEEK)
                {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                let clamped = target_media_ms.min(slot.spec.duration_ms);
                slot.spec.revision = revision;
                slot.anchor_server_ms = server_ms;
                slot.anchor_media_ms = clamped;
                slot.local_media_ms = f64::from(clamped);
                slot.local_offset_shift_ms = 0;
                slot.last_countdown_step = None;
                self.record_revision(event_id, revision, false);
                true
            }
            PresentationWireMsg::Cancel {
                event_id,
                revision,
                server_ms,
                reason,
            } => {
                self.clock.observe_polled(local_ms, server_ms, poll_gap_ms);
                // Always tombstone cancellations with revision >= seen so a delayed Schedule
                // packet can never resurrect a cancelled event!
                if let Some(t) = self.find_tombstone(event_id)
                    && revision < t.highest_revision
                {
                    self.stats.total_stale_rejected =
                        self.stats.total_stale_rejected.saturating_add(1);
                    return false;
                }
                self.record_revision(event_id, revision, true);
                let _ = self.take_pending_control(event_id);
                if let Some(slot) = self
                    .slots
                    .iter_mut()
                    .flatten()
                    .find(|s| s.spec.event_id == event_id)
                {
                    slot.spec.revision = revision;
                    slot.state = ClientPlaybackState::Cancelled;
                    slot.pending_cancel = Some(reason);
                }
                true
            }
        }
    }

    /// Evaluates all active presentation events for client frame time `local_ms`, appending
    /// zero-allocation [`PresentationFrameEvent`]s into `out` (after clearing `out`).
    ///
    /// Performs **zero heap allocations** when `out` has capacity `>= MAX_ACTIVE_CLIENT_PRESENTATIONS`.
    pub fn tick(&mut self, local_ms: u64, out: &mut Vec<PresentationFrameEvent>) {
        out.clear();
        let frame_dt_ms = match self.last_tick_local_ms {
            Some(prev) => local_ms.saturating_sub(prev).min(250) as f64,
            None => 0.0,
        };
        self.last_tick_local_ms = Some(local_ms);

        // Advance render clock to keep jitter/slew tracking updated, and query half-RTT compensated server_now.
        let _ = self.clock.render_ms(local_ms);
        let server_now_opt = self.estimated_server_ms(local_ms);

        for slot_opt in &mut self.slots {
            let Some(slot) = slot_opt.as_mut() else {
                continue;
            };

            if let Some(reason) = slot.pending_cancel.take() {
                let dur = slot.spec.duration_ms.max(1);
                let pos = (slot.local_media_ms as u32).min(dur);
                out.push(PresentationFrameEvent {
                    event_id: slot.spec.event_id,
                    state: ClientPlaybackState::Cancelled,
                    media_pos_ms: pos,
                    progress: pos as f32 / dur as f32,
                    playback_speed: 0.0,
                    drift_ms: 0,
                    started_this_frame: false,
                    countdown_step_index: None,
                    snapped_this_frame: false,
                    cancel_reason: Some(reason),
                });
                self.stats.total_cancelled = self.stats.total_cancelled.saturating_add(1);
                *slot_opt = None;
                continue;
            }

            if slot.emit_completed_once {
                let dur = slot.spec.duration_ms.max(1);
                out.push(PresentationFrameEvent {
                    event_id: slot.spec.event_id,
                    state: ClientPlaybackState::Completed,
                    media_pos_ms: dur,
                    progress: 1.0,
                    playback_speed: 0.0,
                    drift_ms: 0,
                    started_this_frame: false,
                    countdown_step_index: None,
                    snapped_this_frame: true,
                    cancel_reason: None,
                });
                self.stats.total_completed = self.stats.total_completed.saturating_add(1);
                *slot_opt = None;
                continue;
            }

            let dur = slot.spec.duration_ms.max(1);
            if slot.state == ClientPlaybackState::Paused {
                let pos = (slot.local_media_ms.round() as u32).min(dur);
                out.push(PresentationFrameEvent {
                    event_id: slot.spec.event_id,
                    state: ClientPlaybackState::Paused,
                    media_pos_ms: pos,
                    progress: pos as f32 / dur as f32,
                    playback_speed: 0.0,
                    drift_ms: 0,
                    started_this_frame: false,
                    countdown_step_index: None,
                    snapped_this_frame: false,
                    cancel_reason: None,
                });
                continue;
            }

            let Some(server_now) = server_now_opt else {
                continue;
            };

            let effective_anchor = if slot.local_offset_shift_ms >= 0 {
                slot.anchor_server_ms
                    .saturating_add(slot.local_offset_shift_ms as u64)
            } else {
                slot.anchor_server_ms
                    .saturating_sub(slot.local_offset_shift_ms.unsigned_abs())
            };

            if server_now < effective_anchor {
                slot.state = ClientPlaybackState::Scheduled;
                out.push(PresentationFrameEvent {
                    event_id: slot.spec.event_id,
                    state: ClientPlaybackState::Scheduled,
                    media_pos_ms: slot.anchor_media_ms.min(dur),
                    progress: slot.anchor_media_ms.min(dur) as f32 / dur as f32,
                    playback_speed: 0.0,
                    drift_ms: 0,
                    started_this_frame: false,
                    countdown_step_index: None,
                    snapped_this_frame: false,
                    cancel_reason: None,
                });
                continue;
            }

            let elapsed_since_anchor = server_now.saturating_sub(effective_anchor);
            let raw_target_ms = u64::from(slot.anchor_media_ms).saturating_add(elapsed_since_anchor);

            if !slot.spec.looping && raw_target_ms >= u64::from(dur) {
                slot.state = ClientPlaybackState::Completed;
                slot.local_media_ms = f64::from(dur);
                let step = countdown_step_for(&slot.spec.kind, dur, &mut slot.last_countdown_step);
                out.push(PresentationFrameEvent {
                    event_id: slot.spec.event_id,
                    state: ClientPlaybackState::Completed,
                    media_pos_ms: dur,
                    progress: 1.0,
                    playback_speed: 0.0,
                    drift_ms: 0,
                    started_this_frame: !slot.emitted_start,
                    countdown_step_index: step,
                    snapped_this_frame: false,
                    cancel_reason: None,
                });
                if !slot.emitted_start {
                    self.stats.total_started = self.stats.total_started.saturating_add(1);
                }
                self.stats.total_completed = self.stats.total_completed.saturating_add(1);
                *slot_opt = None;
                continue;
            }

            let target_media_ms = if slot.spec.looping {
                (raw_target_ms % u64::from(dur)) as f64
            } else {
                raw_target_ms as f64
            };

            let transitioned_from_scheduled = slot.state == ClientPlaybackState::Scheduled;
            let started_this_frame = !slot.emitted_start;
            if started_this_frame || transitioned_from_scheduled {
                slot.emitted_start = true;
                slot.state = ClientPlaybackState::Playing;
                slot.local_media_ms = target_media_ms;
                if started_this_frame {
                    self.stats.total_started = self.stats.total_started.saturating_add(1);
                }
            }

            let drift_cfg = slot.spec.drift_config.sanitized();
            let mut snapped = false;
            let mut speed = 1.0f32;
            let drift_ms: i32;

            if started_this_frame || transitioned_from_scheduled {
                drift_ms = 0;
            } else {
                let predicted = if slot.spec.looping {
                    (slot.local_media_ms + frame_dt_ms) % f64::from(dur)
                } else {
                    (slot.local_media_ms + frame_dt_ms).min(f64::from(dur))
                };
                let mut err = target_media_ms - predicted;
                if slot.spec.looping {
                    let half = f64::from(dur) * 0.5;
                    if err > half {
                        err -= f64::from(dur);
                    } else if err < -half {
                        err += f64::from(dur);
                    }
                }
                drift_ms = err.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
                let abs_err = err.abs();
                if abs_err > f64::from(drift_cfg.snap_threshold_ms) {
                    slot.local_media_ms = target_media_ms;
                    snapped = true;
                    self.stats.total_drift_snaps = self.stats.total_drift_snaps.saturating_add(1);
                } else if abs_err <= f64::from(drift_cfg.deadband_ms) {
                    slot.local_media_ms = predicted;
                } else {
                    let slew = f64::from(drift_cfg.max_slew_rate);
                    let ratio = (err / f64::from(drift_cfg.snap_threshold_ms)).clamp(-1.0, 1.0);
                    let rate = (1.0 + ratio * slew).clamp(1.0 - slew, 1.0 + slew);
                    speed = rate as f32;
                    let advanced = slot.local_media_ms + frame_dt_ms * rate;
                    slot.local_media_ms = if slot.spec.looping {
                        advanced.rem_euclid(f64::from(dur))
                    } else {
                        advanced.clamp(0.0, f64::from(dur))
                    };
                }
            }

            let pos_u32 = (slot.local_media_ms.round() as u32).min(dur);
            let step = countdown_step_for(&slot.spec.kind, pos_u32, &mut slot.last_countdown_step);
            out.push(PresentationFrameEvent {
                event_id: slot.spec.event_id,
                state: ClientPlaybackState::Playing,
                media_pos_ms: pos_u32,
                progress: pos_u32 as f32 / dur as f32,
                playback_speed: speed,
                drift_ms,
                started_this_frame,
                countdown_step_index: step,
                snapped_this_frame: snapped,
                cancel_reason: None,
            });
        }
    }

    fn find_tombstone(&self, event_id: u64) -> Option<PresentationTombstone> {
        self.tombstones
            .iter()
            .copied()
            .find(|t| t.event_id == event_id)
    }

    fn is_cancelled_at_or_above(&self, event_id: u64, revision: u32) -> bool {
        self.find_tombstone(event_id)
            .is_some_and(|t| t.cancelled && revision <= t.highest_revision)
    }

    fn buffer_pending_control(&mut self, ctrl: PendingControl) -> bool {
        if let Some(existing) = self
            .pending_controls
            .iter_mut()
            .flatten()
            .find(|c| c.event_id == ctrl.event_id)
        {
            if ctrl.revision > existing.revision {
                *existing = ctrl;
                return true;
            }
            return false;
        }
        if let Some(free) = self.pending_controls.iter_mut().find(|c| c.is_none()) {
            *free = Some(ctrl);
            return true;
        }
        self.pending_controls[self.pending_control_cursor] = Some(ctrl);
        self.pending_control_cursor =
            (self.pending_control_cursor + 1) % MAX_PENDING_REORDER_CONTROLS;
        true
    }

    fn take_pending_control(&mut self, event_id: u64) -> Option<PendingControl> {
        for slot in &mut self.pending_controls {
            if slot.is_some_and(|c| c.event_id == event_id) {
                return slot.take();
            }
        }
        None
    }

    fn is_fenced(&self, event_id: u64, revision: u32) -> bool {
        if let Some(t) = self.find_tombstone(event_id) {
            if t.cancelled && revision <= t.highest_revision {
                return true;
            }
            if revision < t.highest_revision {
                return true;
            }
        }
        false
    }

    fn record_revision(&mut self, event_id: u64, revision: u32, cancelled: bool) {
        if let Some(existing) = self.tombstones.iter_mut().find(|t| t.event_id == event_id) {
            if revision > existing.highest_revision {
                existing.highest_revision = revision;
                existing.cancelled = cancelled;
            } else if revision == existing.highest_revision {
                existing.cancelled |= cancelled;
            }
            return;
        }
        self.tombstones[self.tombstone_cursor] = PresentationTombstone {
            event_id,
            highest_revision: revision,
            cancelled,
        };
        self.tombstone_cursor = (self.tombstone_cursor + 1) % MAX_CLIENT_PRESENTATION_TOMBSTONES;
    }
}

fn countdown_step_for(
    kind: &PresentationKind,
    media_pos_ms: u32,
    last_step: &mut Option<u32>,
) -> Option<u32> {
    let PresentationKind::Countdown {
        step_interval_ms, ..
    } = kind
    else {
        return None;
    };
    let step = media_pos_ms / (*step_interval_ms).max(1);
    if *last_step != Some(step) {
        *last_step = Some(step);
        Some(step)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_countdown_spec(event_id: u64, start_server_ms: u64) -> PresentationEventSpec {
        PresentationEventSpec {
            event_id,
            revision: 1,
            start_server_ms,
            duration_ms: 3_000,
            initial_media_ms: 0,
            paused: false,
            looping: false,
            control_caps: PresentationControlCaps::STANDARD,
            late_policy: LateArrivalPolicy::SeekToLive,
            drift_config: DriftCorrectionConfig::default(),
            kind: PresentationKind::Countdown {
                step_interval_ms: 1_000,
                label: "sync_start".to_owned(),
            },
        }
    }

    #[test]
    fn wire_round_trip_all_variants_and_rejects_invalid() {
        let messages = [
            PresentationWireMsg::Schedule(sample_countdown_spec(1, 5_000)),
            PresentationWireMsg::Schedule(PresentationEventSpec {
                event_id: 2,
                revision: 1,
                start_server_ms: 6_000,
                duration_ms: 4_500,
                initial_media_ms: 500,
                paused: false,
                looping: true,
                control_caps: PresentationControlCaps::ALL,
                late_policy: LateArrivalPolicy::SkipIfLate { max_late_ms: 300 },
                drift_config: DriftCorrectionConfig::default(),
                kind: PresentationKind::Animation {
                    entity_net_id: NetEntityId(42),
                    dict_hash: 0x1122_3344,
                    clip_hash: 0x5566_7788,
                    playback_rate: 1.25,
                    flags: 0x01,
                },
            }),
            PresentationWireMsg::Schedule(PresentationEventSpec {
                event_id: 3,
                revision: 1,
                start_server_ms: 7_000,
                duration_ms: 2_000,
                initial_media_ms: 0,
                paused: false,
                looping: false,
                control_caps: PresentationControlCaps::CAN_CANCEL,
                late_policy: LateArrivalPolicy::PlayFromStartIfActive,
                drift_config: DriftCorrectionConfig::default(),
                kind: PresentationKind::AudioCue {
                    bank_hash: 0xaa01,
                    cue_hash: 0xbb02,
                    volume: 0.85,
                    pitch: 1.0,
                    spatial_pos: Some([-120.5, 45.25, 12.0]),
                    max_distance_m: 80.0,
                },
            }),
            PresentationWireMsg::Schedule(PresentationEventSpec {
                event_id: 4,
                revision: 1,
                start_server_ms: 8_000,
                duration_ms: 5_000,
                initial_media_ms: 0,
                paused: false,
                looping: false,
                control_caps: PresentationControlCaps::STANDARD,
                late_policy: LateArrivalPolicy::SnapToEndState,
                drift_config: DriftCorrectionConfig::default(),
                kind: PresentationKind::CameraHook {
                    hook_id: 99,
                    pos: [10.0, 20.0, 30.0],
                    look_at: [15.0, 25.0, 31.0],
                    fov_deg: 55.0,
                    blend_in_ms: 400,
                    blend_out_ms: 600,
                },
            }),
            PresentationWireMsg::Schedule(PresentationEventSpec {
                event_id: 5,
                revision: 1,
                start_server_ms: 9_000,
                duration_ms: 1_500,
                initial_media_ms: 0,
                paused: false,
                looping: false,
                control_caps: PresentationControlCaps::STANDARD,
                late_policy: LateArrivalPolicy::SeekToLive,
                drift_config: DriftCorrectionConfig::default(),
                kind: PresentationKind::CinematicCue {
                    cue_tag: "lighting:fade_in".to_owned(),
                    metadata: vec![1, 2, 3, 4],
                },
            }),
            PresentationWireMsg::Pause {
                event_id: 1,
                revision: 2,
                server_ms: 6_200,
                media_pos_ms: 1_200,
            },
            PresentationWireMsg::Resume {
                event_id: 1,
                revision: 3,
                start_server_ms: 7_000,
                media_pos_ms: 1_200,
            },
            PresentationWireMsg::Seek {
                event_id: 1,
                revision: 4,
                server_ms: 7_500,
                target_media_ms: 2_100,
            },
            PresentationWireMsg::Cancel {
                event_id: 1,
                revision: 5,
                server_ms: 8_000,
                reason: PresentationCancelReason::ResourceStopped,
            },
            PresentationWireMsg::ClockSync {
                server_ms: 9_999,
                sequence: 77,
            },
        ];

        let mut reusable = Vec::with_capacity(256);
        for msg in &messages {
            msg.encode_into(&mut reusable).expect("encode succeeds");
            assert!(reusable.len() <= MAX_PRESENTATION_WIRE_BYTES);
            let decoded = PresentationWireMsg::decode(&reusable).expect("decode succeeds");
            assert_eq!(&decoded, msg);
        }

        // Truncated and bad version rejected.
        let encoded = messages[0].encode().unwrap();
        assert!(matches!(
            PresentationWireMsg::decode(&encoded[..encoded.len() - 1]),
            Err(PresentationCodecError::Truncated { .. })
        ));
        let mut bad_ver = encoded.clone();
        bad_ver[0] = 99;
        assert_eq!(
            PresentationWireMsg::decode(&bad_ver),
            Err(PresentationCodecError::UnsupportedVersion(99))
        );
        let mut trailing = encoded;
        trailing.push(0);
        assert_eq!(
            PresentationWireMsg::decode(&trailing),
            Err(PresentationCodecError::TrailingBytes(1))
        );
    }

    #[test]
    fn capability_gating_preserves_legacy_lmp2_and_2_0_0_peers() {
        let early_2_0_all_known = Lmp3Capabilities::from_raw(0x7F);
        assert!(!peer_supports_presentation_sync(Lmp3Capabilities::NONE));
        assert!(!peer_supports_presentation_sync(early_2_0_all_known));
        let upgraded = Lmp3Capabilities::IMPLEMENTED;
        assert!(peer_supports_presentation_sync(upgraded));
        assert!(peer_supports_presentation_sync(Lmp3Capabilities::ALL_KNOWN));

        let (neg_legacy, pres_legacy) =
            negotiate_presentation_capabilities(Lmp3Capabilities::NONE, upgraded);
        assert!(neg_legacy.legacy_lmp2_fallback);
        assert!(!pres_legacy);

        let (neg_early, pres_early) =
            negotiate_presentation_capabilities(early_2_0_all_known, upgraded);
        assert!(neg_early.is_lmp3());
        assert!(!pres_early);

        let (neg_both, pres_both) = negotiate_presentation_capabilities(upgraded, upgraded);
        assert!(neg_both.is_lmp3());
        assert!(pres_both);
    }

    #[test]
    fn out_of_order_schedule_after_cancel_never_resurrects_event() {
        let mut player = PresentationTimelinePlayer::new(40.0);
        player.observe_server_clock(10_000, 5_000, 16);

        // Cancel (rev 2) arrives BEFORE delayed Schedule (rev 1).
        assert!(player.apply_wire_msg(
            PresentationWireMsg::Cancel {
                event_id: 77,
                revision: 2,
                server_ms: 5_100,
                reason: PresentationCancelReason::ScriptRequested,
            },
            10_100,
            16,
        ));
        assert!(!player.apply_wire_msg(
            PresentationWireMsg::Schedule(sample_countdown_spec(77, 5_000)),
            10_150,
            16,
        ));
        assert_eq!(player.active_count(), 0);
        assert_eq!(player.stats().total_stale_rejected, 1);
    }

    #[test]
    fn late_arrival_policies_behave_deterministically() {
        // SeekToLive: arrives 1200ms late into 3000ms countdown -> starts at 1200ms.
        let mut p1 = PresentationTimelinePlayer::new(40.0);
        p1.observe_server_clock(10_000, 6_200, 16);
        assert!(p1.apply_wire_msg(
            PresentationWireMsg::Schedule(sample_countdown_spec(1, 5_000)),
            10_000,
            16,
        ));
        let mut out = Vec::with_capacity(MAX_ACTIVE_CLIENT_PRESENTATIONS);
        p1.tick(10_000, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].state, ClientPlaybackState::Playing);
        assert_eq!(out[0].media_pos_ms, 1_200);

        // SkipIfLate(500ms): arrives 1200ms late -> skipped cleanly.
        let mut p2 = PresentationTimelinePlayer::new(40.0);
        p2.observe_server_clock(10_000, 6_200, 16);
        let mut skip_spec = sample_countdown_spec(2, 5_000);
        skip_spec.late_policy = LateArrivalPolicy::SkipIfLate { max_late_ms: 500 };
        assert!(!p2.apply_wire_msg(PresentationWireMsg::Schedule(skip_spec), 10_000, 16));
        assert_eq!(p2.stats().total_skipped_late, 1);

        // PlayFromStartIfActive: arrives 1200ms late -> plays locally from 0ms.
        let mut p3 = PresentationTimelinePlayer::new(40.0);
        p3.observe_server_clock(10_000, 6_200, 16);
        let mut start_spec = sample_countdown_spec(3, 5_000);
        start_spec.late_policy = LateArrivalPolicy::PlayFromStartIfActive;
        assert!(p3.apply_wire_msg(PresentationWireMsg::Schedule(start_spec), 10_000, 16));
        p3.tick(10_000, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].media_pos_ms, 0);

        // SnapToEndState: arrives after 3000ms duration -> emits Completed once.
        let mut p4 = PresentationTimelinePlayer::new(40.0);
        p4.observe_server_clock(10_000, 9_500, 16);
        let mut end_spec = sample_countdown_spec(4, 5_000);
        end_spec.late_policy = LateArrivalPolicy::SnapToEndState;
        assert!(p4.apply_wire_msg(PresentationWireMsg::Schedule(end_spec), 10_000, 16));
        p4.tick(10_000, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].state, ClientPlaybackState::Completed);
        assert_eq!(out[0].media_pos_ms, 3_000);
        assert_eq!(p4.active_count(), 0);
    }
}

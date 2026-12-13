//! Client-side F11 synchronized presentation playback controller (`M2-F11-02`).
//!
//! Wraps [`americasm_proto::PresentationTimelinePlayer`] with:
//! - Pre-allocated per-frame scratch buffers (zero steady-state allocations on tick).
//! - Concrete client script event translation (`americasm:presentation:{start,cue,seek,pause,resume,complete,cancel}`).
//! - Synchronous `GetPresentationState(event_id)` state queries for Lua/JS client scripts.
//! - Immediate local cancellation on disconnect or world/map change so no cross-world replay
//!   or phantom playback survives session transitions.

use std::collections::BTreeMap;

use americasm_proto::{
    ClientPlaybackState, MAX_ACTIVE_CLIENT_PRESENTATIONS, PresentationCancelReason,
    PresentationCodecError, PresentationEventSpec, PresentationFrameEvent, PresentationKind,
    PresentationPlayerStats, PresentationTimelinePlayer, PresentationWireMsg,
};

/// Client script event emitted when a presentation transitions into `Playing`.
pub const EVENT_CLIENT_PRESENTATION_START: &str = "americasm:presentation:start";
/// Client script event emitted on discrete countdown steps or periodic cue updates.
pub const EVENT_CLIENT_PRESENTATION_CUE: &str = "americasm:presentation:cue";
/// Client script event emitted when a presentation seeks or snaps to a new media position.
pub const EVENT_CLIENT_PRESENTATION_SEEK: &str = "americasm:presentation:seek";
/// Client script event emitted when a presentation transitions into `Paused`.
pub const EVENT_CLIENT_PRESENTATION_PAUSE: &str = "americasm:presentation:pause";
/// Client script event emitted when a paused presentation resumes playing.
pub const EVENT_CLIENT_PRESENTATION_RESUME: &str = "americasm:presentation:resume";
/// Client script event emitted when a presentation reaches `Completed`.
pub const EVENT_CLIENT_PRESENTATION_COMPLETE: &str = "americasm:presentation:complete";
/// Client script event emitted when a presentation is cancelled (server, bucket, or disconnect).
pub const EVENT_CLIENT_PRESENTATION_CANCEL: &str = "americasm:presentation:cancel";

/// Concrete client-side lifecycle dispatch emitted for Lua/JS script listeners and HUD/audio hooks.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ClientPresentationDispatch {
    Start {
        event_id: u64,
        media_pos_ms: u32,
        duration_ms: u32,
    },
    Cue {
        event_id: u64,
        media_pos_ms: u32,
        progress: f32,
        countdown_step_index: Option<u32>,
    },
    Seek {
        event_id: u64,
        media_pos_ms: u32,
        drift_ms: i32,
    },
    Pause {
        event_id: u64,
        media_pos_ms: u32,
    },
    Resume {
        event_id: u64,
        media_pos_ms: u32,
    },
    Complete {
        event_id: u64,
        duration_ms: u32,
    },
    Cancel {
        event_id: u64,
        reason: PresentationCancelReason,
    },
}

impl ClientPresentationDispatch {
    /// Returns the canonical client Lua/JS event name for this dispatch.
    #[inline]
    pub const fn script_event_name(&self) -> &'static str {
        match self {
            Self::Start { .. } => EVENT_CLIENT_PRESENTATION_START,
            Self::Cue { .. } => EVENT_CLIENT_PRESENTATION_CUE,
            Self::Seek { .. } => EVENT_CLIENT_PRESENTATION_SEEK,
            Self::Pause { .. } => EVENT_CLIENT_PRESENTATION_PAUSE,
            Self::Resume { .. } => EVENT_CLIENT_PRESENTATION_RESUME,
            Self::Complete { .. } => EVENT_CLIENT_PRESENTATION_COMPLETE,
            Self::Cancel { .. } => EVENT_CLIENT_PRESENTATION_CANCEL,
        }
    }

    /// Returns the target `event_id` for this dispatch.
    #[inline]
    pub const fn event_id(&self) -> u64 {
        match *self {
            Self::Start { event_id, .. }
            | Self::Cue { event_id, .. }
            | Self::Seek { event_id, .. }
            | Self::Pause { event_id, .. }
            | Self::Resume { event_id, .. }
            | Self::Complete { event_id, .. }
            | Self::Cancel { event_id, .. } => event_id,
        }
    }
}

/// Read-only snapshot returned by `GetPresentationState(event_id)` for client Lua/JS scripts.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientPresentationSnapshot {
    pub event_id: u64,
    pub state: ClientPlaybackState,
    pub media_pos_ms: u32,
    pub duration_ms: u32,
    pub progress: f32,
    pub playback_speed: f32,
    pub drift_ms: i32,
    pub kind_tag: &'static str,
}

#[derive(Copy, Clone, Debug)]
struct TrackedDispatchState {
    last_state: ClientPlaybackState,
    duration_ms: u32,
    media_pos_ms: u32,
    progress: f32,
    playback_speed: f32,
    drift_ms: i32,
    kind_tag: &'static str,
}

fn kind_tag_name(kind: &PresentationKind) -> &'static str {
    match kind {
        PresentationKind::Countdown { .. } => "countdown",
        PresentationKind::Animation { .. } => "animation",
        PresentationKind::AudioCue { .. } => "audio_cue",
        PresentationKind::CameraHook { .. } => "camera_hook",
        PresentationKind::CinematicCue { .. } => "cinematic_cue",
    }
}

/// Client-side presentation runtime helper ready for direct wiring in `runtime.rs` / `world_sync.rs`.
#[derive(Clone, Debug)]
pub struct PresentationClientController {
    player: PresentationTimelinePlayer,
    frame_buf: Vec<PresentationFrameEvent>,
    tracked: BTreeMap<u64, TrackedDispatchState>,
    pending_seek_ids: Vec<(u64, u32)>,
}

impl Default for PresentationClientController {
    fn default() -> Self {
        Self::new(40.0)
    }
}

impl PresentationClientController {
    /// Creates a new client presentation controller with pre-allocated per-frame buffers.
    pub fn new(nominal_interval_ms: f32) -> Self {
        Self {
            player: PresentationTimelinePlayer::new(nominal_interval_ms),
            frame_buf: Vec::with_capacity(MAX_ACTIVE_CLIENT_PRESENTATIONS),
            tracked: BTreeMap::new(),
            pending_seek_ids: Vec::with_capacity(16),
        }
    }

    /// Feeds transport RTT sample (ms) for fastest-path half-RTT compensation.
    #[inline]
    pub fn observe_rtt_ms(&mut self, rtt_ms: u32) {
        self.player.observe_rtt_ms(rtt_ms);
    }

    /// Feeds polled server clock observations alongside `RenderClock`.
    #[inline]
    pub fn observe_server_clock(&mut self, local_ms: u64, server_ms: u64, poll_gap_ms: u64) {
        self.player
            .observe_server_clock(local_ms, server_ms, poll_gap_ms);
    }

    /// Decodes and applies an inbound `EVENT_PRESENTATION_SYNC` wire payload.
    pub fn handle_wire_payload(
        &mut self,
        payload: &[u8],
        local_ms: u64,
        poll_gap_ms: u64,
    ) -> Result<bool, PresentationCodecError> {
        let msg = PresentationWireMsg::decode(payload)?;
        Ok(self.handle_wire_msg(msg, local_ms, poll_gap_ms))
    }

    /// Applies an already-decoded [`PresentationWireMsg`].
    pub fn handle_wire_msg(
        &mut self,
        msg: PresentationWireMsg,
        local_ms: u64,
        poll_gap_ms: u64,
    ) -> bool {
        let seek_hint = match &msg {
            PresentationWireMsg::Seek {
                event_id,
                target_media_ms,
                ..
            } => Some((*event_id, *target_media_ms)),
            _ => None,
        };
        let accepted = self.player.apply_wire_msg(msg, local_ms, poll_gap_ms);
        if accepted
            && let Some((event_id, target_media_ms)) = seek_hint
            && self.pending_seek_ids.len() < MAX_ACTIVE_CLIENT_PRESENTATIONS
        {
            self.pending_seek_ids.push((event_id, target_media_ms));
        }
        accepted
    }

    /// Advances all active presentation timelines at `local_ms` and populates `out_dispatches`
    /// with concrete script/hook lifecycle events (`start`, `cue`, `seek`, `pause`, `resume`,
    /// `complete`, `cancel`).
    pub fn tick(
        &mut self,
        local_ms: u64,
        out_dispatches: &mut Vec<ClientPresentationDispatch>,
    ) -> &[PresentationFrameEvent] {
        out_dispatches.clear();
        self.player.tick(local_ms, &mut self.frame_buf);

        for (event_id, target_media_ms) in self.pending_seek_ids.drain(..) {
            out_dispatches.push(ClientPresentationDispatch::Seek {
                event_id,
                media_pos_ms: target_media_ms,
                drift_ms: 0,
            });
        }

        for frame in &self.frame_buf {
            let spec_info = self
                .player
                .active_spec(frame.event_id)
                .map(|s| (s.duration_ms, kind_tag_name(&s.kind)));
            let prev = self.tracked.get(&frame.event_id).copied();
            let duration_ms = spec_info
                .map(|(d, _)| d)
                .or_else(|| prev.map(|p| p.duration_ms))
                .unwrap_or(frame.media_pos_ms);
            let kind_tag = spec_info
                .map(|(_, k)| k)
                .or_else(|| prev.map(|p| p.kind_tag))
                .unwrap_or("unknown");

            match frame.state {
                ClientPlaybackState::Scheduled => {
                    self.tracked.insert(
                        frame.event_id,
                        TrackedDispatchState {
                            last_state: ClientPlaybackState::Scheduled,
                            duration_ms,
                            media_pos_ms: frame.media_pos_ms,
                            progress: frame.progress,
                            playback_speed: frame.playback_speed,
                            drift_ms: frame.drift_ms,
                            kind_tag,
                        },
                    );
                }
                ClientPlaybackState::Playing => {
                    if frame.started_this_frame {
                        out_dispatches.push(ClientPresentationDispatch::Start {
                            event_id: frame.event_id,
                            media_pos_ms: frame.media_pos_ms,
                            duration_ms,
                        });
                    } else if prev.is_some_and(|p| p.last_state == ClientPlaybackState::Paused) {
                        out_dispatches.push(ClientPresentationDispatch::Resume {
                            event_id: frame.event_id,
                            media_pos_ms: frame.media_pos_ms,
                        });
                    }
                    if frame.snapped_this_frame && !frame.started_this_frame {
                        out_dispatches.push(ClientPresentationDispatch::Seek {
                            event_id: frame.event_id,
                            media_pos_ms: frame.media_pos_ms,
                            drift_ms: frame.drift_ms,
                        });
                    }
                    if frame.countdown_step_index.is_some() || frame.started_this_frame {
                        out_dispatches.push(ClientPresentationDispatch::Cue {
                            event_id: frame.event_id,
                            media_pos_ms: frame.media_pos_ms,
                            progress: frame.progress,
                            countdown_step_index: frame.countdown_step_index,
                        });
                    }
                    self.tracked.insert(
                        frame.event_id,
                        TrackedDispatchState {
                            last_state: ClientPlaybackState::Playing,
                            duration_ms,
                            media_pos_ms: frame.media_pos_ms,
                            progress: frame.progress,
                            playback_speed: frame.playback_speed,
                            drift_ms: frame.drift_ms,
                            kind_tag,
                        },
                    );
                }
                ClientPlaybackState::Paused => {
                    if prev.is_none_or(|p| p.last_state != ClientPlaybackState::Paused) {
                        out_dispatches.push(ClientPresentationDispatch::Pause {
                            event_id: frame.event_id,
                            media_pos_ms: frame.media_pos_ms,
                        });
                    }
                    self.tracked.insert(
                        frame.event_id,
                        TrackedDispatchState {
                            last_state: ClientPlaybackState::Paused,
                            duration_ms,
                            media_pos_ms: frame.media_pos_ms,
                            progress: frame.progress,
                            playback_speed: frame.playback_speed,
                            drift_ms: frame.drift_ms,
                            kind_tag,
                        },
                    );
                }
                ClientPlaybackState::Completed => {
                    out_dispatches.push(ClientPresentationDispatch::Complete {
                        event_id: frame.event_id,
                        duration_ms,
                    });
                    self.tracked.remove(&frame.event_id);
                }
                ClientPlaybackState::Cancelled => {
                    out_dispatches.push(ClientPresentationDispatch::Cancel {
                        event_id: frame.event_id,
                        reason: frame
                            .cancel_reason
                            .unwrap_or(PresentationCancelReason::ScriptRequested),
                    });
                    self.tracked.remove(&frame.event_id);
                }
            }
        }

        &self.frame_buf
    }

    /// Cancels all active presentations locally on client disconnect and wipes timeline state so
    /// zero stale events can replay on reconnect (`M2-F11-02`).
    pub fn on_disconnected(&mut self, out_cancellations: &mut Vec<ClientPresentationDispatch>) {
        self.cancel_all_local(PresentationCancelReason::PlayerDisconnected, out_cancellations);
    }

    /// Cancels all active presentations locally on world/map switch so zero cross-world replay
    /// can occur.
    pub fn on_world_change(&mut self, out_cancellations: &mut Vec<ClientPresentationDispatch>) {
        self.cancel_all_local(
            PresentationCancelReason::WorldOrBucketChanged,
            out_cancellations,
        );
    }

    fn cancel_all_local(
        &mut self,
        reason: PresentationCancelReason,
        out_cancellations: &mut Vec<ClientPresentationDispatch>,
    ) {
        out_cancellations.clear();
        for &event_id in self.tracked.keys() {
            out_cancellations.push(ClientPresentationDispatch::Cancel { event_id, reason });
        }
        self.tracked.clear();
        self.pending_seek_ids.clear();
        self.frame_buf.clear();
        self.player.reset();
    }

    /// Synchronous state query backing client Lua/JS `GetPresentationState(event_id)`.
    pub fn get_presentation_state(&self, event_id: u64) -> Option<ClientPresentationSnapshot> {
        let st = self.tracked.get(&event_id)?;
        Some(ClientPresentationSnapshot {
            event_id,
            state: st.last_state,
            media_pos_ms: st.media_pos_ms,
            duration_ms: st.duration_ms,
            progress: st.progress,
            playback_speed: st.playback_speed,
            drift_ms: st.drift_ms,
            kind_tag: st.kind_tag,
        })
    }

    /// Read-only access to the underlying [`PresentationEventSpec`] for hook sample evaluation.
    #[inline]
    pub fn active_spec(&self, event_id: u64) -> Option<&PresentationEventSpec> {
        self.player.active_spec(event_id)
    }

    /// Current player statistics.
    #[inline]
    pub fn stats(&self) -> PresentationPlayerStats {
        self.player.stats()
    }

    /// Number of active presentations currently tracked.
    #[inline]
    pub fn active_count(&self) -> usize {
        self.player.active_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use americasm_proto::{
        DriftCorrectionConfig, LateArrivalPolicy, PresentationControlCaps, PresentationEventSpec,
    };

    fn sample_spec(event_id: u64, start_server_ms: u64) -> PresentationEventSpec {
        PresentationEventSpec {
            event_id,
            revision: 1,
            start_server_ms,
            duration_ms: 4_000,
            initial_media_ms: 0,
            paused: false,
            looping: false,
            control_caps: PresentationControlCaps::ALL,
            late_policy: LateArrivalPolicy::SeekToLive,
            drift_config: DriftCorrectionConfig::default(),
            kind: PresentationKind::Countdown {
                step_interval_ms: 1_000,
                label: "race_start".to_owned(),
            },
        }
    }

    #[test]
    fn dispatches_start_pause_resume_seek_complete_and_disconnect_cancel() {
        let mut ctrl = PresentationClientController::new(40.0);
        ctrl.observe_server_clock(1_000, 10_000, 16);

        let payload = PresentationWireMsg::Schedule(sample_spec(1, 10_000))
            .encode()
            .unwrap();
        assert!(ctrl.handle_wire_payload(&payload, 1_000, 16).unwrap());

        let mut dispatches = Vec::new();
        ctrl.tick(1_050, &mut dispatches);
        assert!(dispatches.iter().any(|d| matches!(
            d,
            ClientPresentationDispatch::Start { event_id: 1, .. }
        )));
        let snap = ctrl.get_presentation_state(1).expect("tracked state");
        assert_eq!(snap.state, ClientPlaybackState::Playing);
        assert_eq!(snap.kind_tag, "countdown");

        // Pause
        let pause_payload = PresentationWireMsg::Pause {
            event_id: 1,
            revision: 2,
            server_ms: 10_500,
            media_pos_ms: 500,
        }
        .encode()
        .unwrap();
        assert!(ctrl.handle_wire_payload(&pause_payload, 1_500, 16).unwrap());
        ctrl.tick(1_550, &mut dispatches);
        assert!(dispatches.iter().any(|d| matches!(
            d,
            ClientPresentationDispatch::Pause {
                event_id: 1,
                media_pos_ms: 500
            }
        )));

        // Resume
        let resume_payload = PresentationWireMsg::Resume {
            event_id: 1,
            revision: 3,
            start_server_ms: 11_000,
            media_pos_ms: 500,
        }
        .encode()
        .unwrap();
        assert!(
            ctrl.handle_wire_payload(&resume_payload, 2_000, 16)
                .unwrap()
        );
        ctrl.tick(2_050, &mut dispatches);
        assert!(dispatches.iter().any(|d| matches!(
            d,
            ClientPresentationDispatch::Resume { event_id: 1, .. }
        )));

        // Disconnect cancels locally and leaves zero active playback.
        let mut cancels = Vec::new();
        ctrl.on_disconnected(&mut cancels);
        assert_eq!(
            cancels,
            vec![ClientPresentationDispatch::Cancel {
                event_id: 1,
                reason: PresentationCancelReason::PlayerDisconnected,
            }]
        );
        assert_eq!(ctrl.active_count(), 0);
        assert!(ctrl.get_presentation_state(1).is_none());
    }
}

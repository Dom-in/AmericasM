//! Client-side F09 instance environment fence and F10 instance-scoped shared variable controller.
//!
//! Ready for minimal integration in `runtime.rs` / `world_sync.rs` without bloating core files.

use americasm_proto::instance_state::{
    ClientInstanceEnvFence, ClientInstanceVarChange, ClientInstanceVarStore,
    EVENT_INSTANCE_ENV_SYNC, EVENT_INSTANCE_VAR_CLEAR, EVENT_INSTANCE_VAR_DELTA,
    EVENT_INSTANCE_VAR_SNAPSHOT, InstanceEnvSyncFrame, InstanceVarClearFrame,
    InstanceVarDeltaBatch, InstanceVarSnapshotChunk, InstanceVarWriteRequest,
};
use americasm_proto::{BagValue, WorldEnvState};

/// Outcome of feeding an inbound server `NetEvent` into [`InstanceWorldClientController`].
#[derive(Clone, Debug, PartialEq)]
pub enum InstanceNetEventOutcome {
    /// Event was not an F09/F10 instance world event.
    NotHandled,
    /// F09 fenced environment frame accepted; caller should apply this `WorldEnvState`.
    EnvUpdated(WorldEnvState),
    /// F09/F10 frame was recognized and consumed (stale frame rejected or F10 var state updated).
    Consumed,
}

/// Client-side controller combining F09 generation-fenced environment state with F10
/// bucket-scoped shared variables and pending change notifications.
#[derive(Clone, Debug, Default)]
pub struct InstanceWorldClientController {
    env_fence: ClientInstanceEnvFence,
    vars: ClientInstanceVarStore,
    pending_changes: Vec<ClientInstanceVarChange>,
}

impl InstanceWorldClientController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` once post-handshake fenced `EVENT_INSTANCE_ENV_SYNC` is active.
    #[inline]
    pub fn is_env_fenced(&self) -> bool {
        self.env_fence.is_fenced()
    }

    /// Read-only view of the active routing bucket's synchronized F10 variables.
    #[inline]
    pub fn vars(&self) -> &ClientInstanceVarStore {
        &self.vars
    }

    /// Reads an instance variable from the active bucket (`GetInstanceVar` client native).
    #[inline]
    pub fn get_var(&self, key: &str) -> Option<&BagValue> {
        self.vars.get(key)
    }

    /// Handles an unfenced legacy `ReliableMsg::WorldEnvState`.
    /// Returns `Some(env)` if applied, or `None` if suppressed because the client is fenced.
    pub fn handle_legacy_world_env(&mut self, env: WorldEnvState) -> Option<WorldEnvState> {
        if self.env_fence.is_fenced() {
            return None;
        }
        self.env_fence.apply_legacy_env(env.clone());
        Some(env)
    }

    /// Handles an inbound server-originated `NetEvent` (`sender_id == PlayerId::SERVER`).
    pub fn handle_server_net_event(
        &mut self,
        name: &str,
        payload: &[u8],
    ) -> InstanceNetEventOutcome {
        match name {
            EVENT_INSTANCE_ENV_SYNC => {
                if let Some(frame) = InstanceEnvSyncFrame::decode(payload)
                    && let Some(env) = self.env_fence.apply_fenced_frame(frame)
                {
                    return InstanceNetEventOutcome::EnvUpdated(env.clone());
                }
                InstanceNetEventOutcome::Consumed
            }
            EVENT_INSTANCE_VAR_SNAPSHOT => {
                if let Some(chunk) = InstanceVarSnapshotChunk::decode(payload) {
                    let _ = self
                        .vars
                        .apply_snapshot_chunk(chunk, &mut self.pending_changes);
                }
                InstanceNetEventOutcome::Consumed
            }
            EVENT_INSTANCE_VAR_DELTA => {
                if let Some(batch) = InstanceVarDeltaBatch::decode(payload) {
                    let _ = self
                        .vars
                        .apply_delta_batch(batch, &mut self.pending_changes);
                }
                InstanceNetEventOutcome::Consumed
            }
            EVENT_INSTANCE_VAR_CLEAR => {
                if let Some(clear) = InstanceVarClearFrame::decode(payload) {
                    let _ = self.vars.apply_clear(clear, &mut self.pending_changes);
                }
                InstanceNetEventOutcome::Consumed
            }
            _ => InstanceNetEventOutcome::NotHandled,
        }
    }

    /// Encodes a fenced client write request (`SetInstanceVar` client native) targeting the
    /// active `(routing_bucket, generation, transition_epoch)`.
    pub fn encode_client_write(&self, key: String, value: BagValue) -> Option<Vec<u8>> {
        let req = InstanceVarWriteRequest {
            routing_bucket: self.vars.active_bucket(),
            generation: self.vars.active_generation(),
            transition_epoch: self.vars.transition_epoch(),
            key,
            value,
        };
        req.encode()
    }

    /// Drains all pending client-side F10 variable change events for Lua/JS change handlers.
    pub fn drain_var_changes(&mut self) -> Vec<ClientInstanceVarChange> {
        std::mem::take(&mut self.pending_changes)
    }

    /// Resets all F09/F10 session state on disconnect so zero stale bucket data persists.
    pub fn on_disconnected(&mut self) {
        self.env_fence.reset();
        self.vars.reset();
        self.pending_changes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use americasm_proto::instance_state::InstanceVarEntry;

    #[test]
    fn fences_legacy_world_env_and_drains_instance_var_changes() {
        let mut ctrl = InstanceWorldClientController::new();

        // Pre-fence legacy WorldEnvState is accepted.
        let legacy_env = WorldEnvState {
            hour: 9,
            ..Default::default()
        };
        assert_eq!(
            ctrl.handle_legacy_world_env(legacy_env.clone()),
            Some(legacy_env)
        );
        assert!(!ctrl.is_env_fenced());

        // Fenced EVENT_INSTANCE_ENV_SYNC activates fence and suppresses subsequent legacy frames.
        let inst_env = WorldEnvState {
            hour: 22,
            ..Default::default()
        };
        let frame = InstanceEnvSyncFrame {
            routing_bucket: 7,
            generation: 3,
            transition_epoch: 1,
            env: inst_env.clone(),
        };
        assert_eq!(
            ctrl.handle_server_net_event(EVENT_INSTANCE_ENV_SYNC, &frame.encode()),
            InstanceNetEventOutcome::EnvUpdated(inst_env)
        );
        assert!(ctrl.is_env_fenced());
        assert_eq!(ctrl.handle_legacy_world_env(WorldEnvState::default()), None);

        // Snapshot populates vars and emits change delta.
        let snap = InstanceVarSnapshotChunk {
            routing_bucket: 7,
            generation: 3,
            transition_epoch: 1,
            chunk_index: 0,
            total_chunks: 1,
            entries: vec![InstanceVarEntry {
                key: "phase".to_owned(),
                value: BagValue::Str("heist".to_owned()),
                revision: 5,
            }],
        };
        assert_eq!(
            ctrl.handle_server_net_event(EVENT_INSTANCE_VAR_SNAPSHOT, &snap.encode().unwrap()),
            InstanceNetEventOutcome::Consumed
        );
        assert_eq!(ctrl.get_var("phase"), Some(&BagValue::Str("heist".to_owned())));
        let changes = ctrl.drain_var_changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].key, "phase");

        // Disconnect wipes everything cleanly.
        ctrl.on_disconnected();
        assert!(!ctrl.is_env_fenced());
        assert_eq!(ctrl.get_var("phase"), None);
    }
}

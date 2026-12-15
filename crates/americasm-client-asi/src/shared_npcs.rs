//! Client-side shared on-foot NPC ownership, replication, interpolation, damage routing,
//! and crowd thinning (`V3_SHARED_NPCS`).
//!
//! Pure safe-Rust policies and state machines live here so every selection rule, interpolation
//! curve, ownership handoff, damage-routing transition, and crowd-thinning multiplier can be
//! verified deterministically offline without engine memory. The `unsafe` RAGE9 engine bridge
//! lives in [`crate::world_sync`] and calls exclusively verified `PED_POOL`, ECS, and native
//! helpers.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use americasm_proto::{
    LocalNpcBatch, LocalNpcEntry, MAX_OWNED_NPCS_PER_PLAYER, NetEntityId, NpcAssignment,
    NpcDamageWire, OwnershipEpochWire, PlayerId, SHARED_NPC_MIGRATION_HYSTERESIS_M,
    SHARED_NPC_OWNER_STALE_SECS, SHARED_NPC_SCOPE_RADIUS_M, SharedNpcState, lerp_angle, npc_flags,
};

/// Maximum remote shared NPC copies spawned simultaneously on one client.
pub const MAX_REMOTE_NPC_COPIES: usize = 24;
/// Maximum new remote NPC copies spawned per tick (prevents frame-time spikes).
pub const MAX_NPC_SPAWNS_PER_TICK: usize = 2;
/// Steady-state cadence for owner -> server `LocalNpcBatch` updates & native `PED_POOL` scan (10 Hz).
pub const OWNED_NPC_BATCH_INTERVAL: Duration = Duration::from_millis(100);
/// Minimum burst cadence when a new NPC appears or an owned NPC dies (20 Hz).
pub const OWNED_NPC_URGENT_INTERVAL: Duration = Duration::from_millis(50);
/// Rank-edge distance hysteresis (meters): an already-owned ped defends its top-24 slot against
/// newcomers unless the newcomer is at least this much closer, preventing 24-NPC edge thrashing.
pub const OWNED_NPC_RANK_HYSTERESIS_M: f32 = 8.0;
/// Outer keep radius (meters) for already-owned peds (`120 m + 15 m = 135 m`, matching server
/// migration hysteresis) so peds oscillating around 120 m are not dropped and re-registered.
pub const OWNED_NPC_KEEP_RADIUS_M: f32 =
    SHARED_NPC_SCOPE_RADIUS_M + SHARED_NPC_MIGRATION_HYSTERESIS_M;
/// Retention window for dormant owned bindings pushed past the 24-NPC edge, so a ped re-entering
/// keeps its `local_id`, `net_id`, and `owner_epoch` instead of spawning a duplicate ghost.
///
/// It must end well before the server gives up on an NPC nobody reports
/// ([`SHARED_NPC_OWNER_STALE_SECS`]). A binding that outlived the server's record would go back
/// to reporting an id the server no longer knows, and every later update would be thrown away.
pub const OWNED_NPC_BINDING_GRACE: Duration = Duration::from_secs(4);
/// Least time the binding grace must end before the server's stale timeout, covering one batch
/// interval, the trip to the server and a late server tick.
pub const OWNED_NPC_BINDING_GRACE_MARGIN_SECS: u64 = 2;
const _: () = assert!(
    OWNED_NPC_BINDING_GRACE.as_secs() + OWNED_NPC_BINDING_GRACE_MARGIN_SECS
        <= SHARED_NPC_OWNER_STALE_SECS
);
/// Hard cap on total retained owned bindings (active + dormant) to bound memory strictly.
const MAX_RETAINED_OWNED_BINDINGS: usize = 64;
/// Distance threshold (meters) beyond which a remote NPC copy snaps instead of interpolating.
pub const NPC_INTERP_SNAP_DIST_M: f32 = 4.5;
/// Interpolation smoothing duration (seconds) matching the ~10 Hz shared NPC relay cadence.
pub const NPC_INTERP_SPAN_SECS: f32 = 0.12;
/// Maximum dead-reckoning extrapolation window (seconds) when an unreliable snapshot drops.
pub const NPC_INTERP_MAX_EXTRAP_SECS: f32 = 0.25;
/// Cooldown between repeated damage reports for the same remote NPC copy (anti-spam).
pub const NPC_DAMAGE_REPORT_COOLDOWN: Duration = Duration::from_millis(60);
/// Radius (meters) within which nearby remote players trigger local crowd thinning.
pub const CROWD_THINNING_RADIUS_M: f32 = SHARED_NPC_SCOPE_RADIUS_M;
/// Target total visible ambient NPCs (owned + remote copies) around each player.
pub const CROWD_TARGET_VISIBLE_NPCS: usize = MAX_OWNED_NPCS_PER_PLAYER;

const SCOPE_RADIUS_SQ: f32 = SHARED_NPC_SCOPE_RADIUS_M * SHARED_NPC_SCOPE_RADIUS_M;

/// One live on-foot ambient ped read from `PED_POOL` by the verified engine scanner.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ScannedAmbientPed {
    pub ped_ptr: usize,
    pub handle: u32,
    pub vtable: usize,
    pub model: u64,
    pub pos: [f32; 3],
    pub heading: f32,
    pub vel: [f32; 3],
    /// Normalized health (`0..=100`).
    pub health: u8,
    /// [`npc_flags`] bitmask.
    pub flags: u8,
}

/// Filters and sorts scanned on-foot ambient peds, returning up to `max_count` (24) nearest peds
/// within `max_radius_m` (120 m), strictly excluding `excluded_ptrs` (local player, remote player
/// avatars, and spawned remote NPC copies).
pub fn select_nearest_owned_candidates(
    local_pos: [f32; 3],
    scanned: &[ScannedAmbientPed],
    excluded_ptrs: &HashSet<usize>,
    max_count: usize,
    max_radius_m: f32,
) -> Vec<ScannedAmbientPed> {
    if !local_pos.iter().all(|v| v.is_finite()) || max_count == 0 || max_radius_m <= 0.0 {
        return Vec::new();
    }
    let max_sq = max_radius_m * max_radius_m;
    let mut ranked: Vec<(f32, ScannedAmbientPed)> = scanned
        .iter()
        .copied()
        .filter(|p| {
            p.ped_ptr != 0
                && p.handle != 0
                && p.model != 0
                && !excluded_ptrs.contains(&p.ped_ptr)
                && p.pos.iter().all(|v| v.is_finite())
                && p.heading.is_finite()
        })
        .filter_map(|p| {
            let d2 = dist_sq_3d(local_pos, p.pos);
            (d2 <= max_sq).then_some((d2, p))
        })
        .collect();
    ranked.sort_by(|(da, a), (db, b)| da.total_cmp(db).then_with(|| a.handle.cmp(&b.handle)));
    ranked.truncate(max_count);
    ranked.into_iter().map(|(_, p)| p).collect()
}

/// Smooth per-NPC pose interpolation buffer preventing stepping/jitter between 2–10 Hz snapshots.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct NpcInterpBuffer {
    start_pos: [f32; 3],
    start_heading: f32,
    target_pos: [f32; 3],
    target_heading: f32,
    target_vel: [f32; 3],
    started_at: Instant,
    span_secs: f32,
}

impl NpcInterpBuffer {
    pub fn new(pos: [f32; 3], heading: f32, vel: [f32; 3], now: Instant) -> Self {
        Self {
            start_pos: pos,
            start_heading: heading,
            target_pos: pos,
            target_heading: heading,
            target_vel: vel,
            started_at: now,
            span_secs: NPC_INTERP_SPAN_SECS,
        }
    }

    /// Feeds a new authoritative network sample. Snaps immediately if error exceeds
    /// [`NPC_INTERP_SNAP_DIST_M`]; otherwise blends smoothly from the current sampled pose.
    pub fn push_sample(
        &mut self,
        pos: [f32; 3],
        heading: f32,
        vel: [f32; 3],
        now: Instant,
    ) -> bool {
        let (cur_pos, cur_heading) = self.sample(now);
        let jump_sq = dist_sq_3d(cur_pos, pos);
        let snapped = jump_sq > NPC_INTERP_SNAP_DIST_M * NPC_INTERP_SNAP_DIST_M;
        if snapped {
            self.start_pos = pos;
            self.start_heading = heading;
        } else {
            self.start_pos = cur_pos;
            self.start_heading = cur_heading;
        }
        self.target_pos = pos;
        self.target_heading = heading;
        self.target_vel = vel;
        self.started_at = now;
        self.span_secs = NPC_INTERP_SPAN_SECS;
        snapped
    }

    /// Samples the smoothed `(pos, heading)` at `now`, with bounded dead-reckoning beyond `span_secs`.
    pub fn sample(&self, now: Instant) -> ([f32; 3], f32) {
        let elapsed = now
            .saturating_duration_since(self.started_at)
            .as_secs_f32()
            .max(0.0);
        if elapsed <= self.span_secs {
            let t = (elapsed / self.span_secs).clamp(0.0, 1.0);
            let pos = [
                self.start_pos[0] + (self.target_pos[0] - self.start_pos[0]) * t,
                self.start_pos[1] + (self.target_pos[1] - self.start_pos[1]) * t,
                self.start_pos[2] + (self.target_pos[2] - self.start_pos[2]) * t,
            ];
            let heading = lerp_angle(self.start_heading, self.target_heading, t);
            (pos, heading)
        } else {
            let extrap = (elapsed - self.span_secs).min(NPC_INTERP_MAX_EXTRAP_SECS);
            let pos = [
                self.target_pos[0] + self.target_vel[0] * extrap,
                self.target_pos[1] + self.target_vel[1] * extrap,
                self.target_pos[2] + self.target_vel[2] * extrap,
            ];
            (pos, self.target_heading)
        }
    }

    #[inline]
    pub fn target_vel(&self) -> [f32; 3] {
        self.target_vel
    }
}

/// Locally owned ambient NPC binding (`handle -> local_id / net_id / owner_epoch`).
#[derive(Copy, Clone, Debug)]
pub struct OwnedNpcBinding {
    pub local_id: u32,
    pub ped_ptr: usize,
    pub handle: u32,
    pub vtable: usize,
    pub net_id: NetEntityId,
    pub owner_epoch: u32,
    pub model: u64,
    pub last_health: u8,
    pub last_flags: u8,
    pub last_pos: [f32; 3],
    /// `true` while included in the active top-24 owned set; `false` while retained dormant
    /// during [`OWNED_NPC_BINDING_GRACE`] so re-entry preserves `net_id` & `owner_epoch`.
    pub active: bool,
    /// Last instant this ped was selected in the active owned set.
    pub last_selected_at: Instant,
    /// The server finished with this NPC while it lay dead here (its corpse time ran out). The
    /// body is still in the local pool, so the binding stays to keep it from being registered
    /// again as a new NPC, but it is no longer reported.
    pub retired: bool,
}

/// Locally spawned copy of a remote-owned shared NPC.
#[derive(Copy, Clone, Debug)]
pub struct RemoteNpcCopy {
    pub net_id: NetEntityId,
    pub owner: PlayerId,
    pub owner_epoch: u32,
    pub model: u64,
    pub ped_ptr: usize,
    pub handle: u32,
    pub vtable: usize,
    pub spawned_at: Instant,
    pub ticks_since_spawn: u8,
    pub interp: NpcInterpBuffer,
    pub auth_health: u8,
    pub auth_flags: u8,
    pub death_applied: bool,
    pub last_engine_health: Option<f32>,
    pub last_damage_report_at: Option<Instant>,
    /// The copy's last-damage record still named the local player after the previous health drop
    /// was settled. The game keeps that record until something else overwrites it, so on its own
    /// it no longer proves that the next drop is the local player's doing.
    pub stale_local_damage_record: bool,
}

/// What the game says about who last hurt a remote NPC copy, read when its health drops.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RemoteNpcHitEvidence {
    /// The copy's last-damage record names the local player.
    pub record_names_local: bool,
    /// Answer of the game's "damaged by this entity" check for the local player, `None` when the
    /// check could not run. It is cleared every time a drop is settled, so a "yes" is always new.
    pub flag_names_local: Option<bool>,
}

impl RemoteNpcCopy {
    /// Decides whether a measured health drop on this copy was the local player's doing.
    ///
    /// `flag_proven` says the "damaged by" check has answered "yes" at least once this session,
    /// so its "no" can be believed. Until then the last-damage record is the only evidence and
    /// is taken as it stands.
    pub fn local_player_caused_drop(
        &self,
        evidence: RemoteNpcHitEvidence,
        flag_proven: bool,
    ) -> bool {
        local_player_caused_drop(self.stale_local_damage_record, evidence, flag_proven)
    }

    /// Records what the last-damage record says once a drop has been dealt with: the copy's
    /// health is back at the owner's value and the damage state has been cleared.
    pub fn settle_health_drop(&mut self, record_still_names_local: bool) {
        self.stale_local_damage_record = record_still_names_local;
    }
}

/// Whether a measured health drop on a ped the local game does not own was the local player's
/// doing (see [`RemoteNpcCopy::local_player_caused_drop`]). `stale_record` says the last-damage
/// record still named the local player after the previous drop was settled.
pub fn local_player_caused_drop(
    stale_record: bool,
    evidence: RemoteNpcHitEvidence,
    flag_proven: bool,
) -> bool {
    match evidence.flag_names_local {
        Some(true) => true,
        Some(false) if flag_proven => evidence.record_names_local && !stale_record,
        _ => evidence.record_names_local,
    }
}

/// Action plan emitted by [`SharedNpcClient::reconcile_remote_targets`].
#[derive(Clone, Debug, Default)]
pub struct RemoteNpcReconcilePlan {
    /// Existing spawned copies that must be destroyed (`net_id, ped_ptr, handle, vtable`).
    pub to_despawn: Vec<(NetEntityId, usize, u32, usize)>,
    /// Remote shared NPCs that need to be spawned locally (capped per tick).
    pub to_spawn: Vec<SharedNpcState>,
}

/// Action returned when an authoritative server-routed damage packet arrives on the owner.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OwnedNpcDamageAction {
    pub net_id: NetEntityId,
    pub ped_ptr: usize,
    pub handle: u32,
    pub vtable: usize,
    pub new_health: u8,
    pub lethal: bool,
    pub weapon_hash: u32,
}

/// Pure safe-Rust coordinator for client-side shared NPC ownership, remote copy lifecycle,
/// damage routing state, and crowd thinning.
pub struct SharedNpcClient {
    owned_by_handle: HashMap<u32, OwnedNpcBinding>,
    owned_by_net_id: HashMap<NetEntityId, u32>,
    active_owned_count: usize,
    remote_copies: BTreeMap<NetEntityId, RemoteNpcCopy>,
    remote_copy_ptrs: HashSet<usize>,
    next_local_id: u32,
    last_scan_at: Option<Instant>,
    last_batch_sent_at: Option<Instant>,
    /// The game's "damaged by" check has answered "yes" for the local player at least once.
    hit_flag_proven: bool,
    crowd_thinning: CrowdThinningController,
    // Reusable scratch buffers (zero per-frame allocations in steady state).
    scratch_ranked: Vec<(f32, ScannedAmbientPed)>,
    scratch_selected_handles: HashSet<u32>,
    scratch_stale_ids: Vec<NetEntityId>,
    scratch_missing: Vec<(f32, SharedNpcState)>,
    scratch_evict_handles: Vec<(Instant, u32)>,
}

impl Default for SharedNpcClient {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedNpcClient {
    pub fn new() -> Self {
        Self {
            owned_by_handle: HashMap::new(),
            owned_by_net_id: HashMap::new(),
            active_owned_count: 0,
            remote_copies: BTreeMap::new(),
            remote_copy_ptrs: HashSet::new(),
            next_local_id: 1,
            last_scan_at: None,
            last_batch_sent_at: None,
            hit_flag_proven: false,
            crowd_thinning: CrowdThinningController::new(),
            scratch_ranked: Vec::with_capacity(MAX_OWNED_NPCS_PER_PLAYER * 2),
            scratch_selected_handles: HashSet::with_capacity(MAX_OWNED_NPCS_PER_PLAYER),
            scratch_stale_ids: Vec::with_capacity(MAX_REMOTE_NPC_COPIES),
            scratch_missing: Vec::with_capacity(MAX_REMOTE_NPC_COPIES),
            scratch_evict_handles: Vec::with_capacity(16),
        }
    }

    pub fn clear(&mut self) -> Vec<(usize, u32, usize)> {
        self.owned_by_handle.clear();
        self.owned_by_net_id.clear();
        self.active_owned_count = 0;
        self.remote_copy_ptrs.clear();
        self.last_scan_at = None;
        self.last_batch_sent_at = None;
        self.hit_flag_proven = false;
        self.crowd_thinning.reset();
        self.scratch_ranked.clear();
        self.scratch_selected_handles.clear();
        self.scratch_stale_ids.clear();
        self.scratch_missing.clear();
        self.scratch_evict_handles.clear();
        let copies: Vec<(usize, u32, usize)> = self
            .remote_copies
            .values()
            .map(|c| (c.ped_ptr, c.handle, c.vtable))
            .collect();
        self.remote_copies.clear();
        copies
    }

    /// Returns `true` when the 10 Hz native `PED_POOL` ambient scan is due (or immediately after
    /// an urgent ownership adoption or owner-side damage/death transition).
    #[inline]
    pub fn should_scan_owned_batch(&self, now: Instant) -> bool {
        self.last_scan_at
            .is_none_or(|last| now.saturating_duration_since(last) >= OWNED_NPC_BATCH_INTERVAL)
    }

    #[inline]
    pub fn owned_count(&self) -> usize {
        self.active_owned_count
    }

    /// `true` once the game's "damaged by" check has answered "yes" for the local player.
    #[inline]
    pub fn hit_flag_proven(&self) -> bool {
        self.hit_flag_proven
    }

    /// Notes that the game's "damaged by" check answered "yes" for the local player.
    #[inline]
    pub fn note_hit_flag_proven(&mut self) {
        self.hit_flag_proven = true;
    }

    #[inline]
    pub fn remote_copy_count(&self) -> usize {
        self.remote_copies.len()
    }

    #[inline]
    pub fn owned_binding_by_net_id(&self, net_id: NetEntityId) -> Option<&OwnedNpcBinding> {
        let handle = self.owned_by_net_id.get(&net_id)?;
        self.owned_by_handle.get(handle)
    }

    #[inline]
    pub fn remote_copies(&self) -> &BTreeMap<NetEntityId, RemoteNpcCopy> {
        &self.remote_copies
    }

    #[inline]
    pub fn remote_copies_mut(&mut self) -> &mut BTreeMap<NetEntityId, RemoteNpcCopy> {
        &mut self.remote_copies
    }

    /// Collects all ped pointers owned by remote copies so the `PED_POOL` ambient scanner
    /// never mistakes a replicated remote NPC copy for a local ambient NPC.
    pub fn insert_remote_copy_ptrs(&self, out: &mut HashSet<usize>) {
        for copy in self.remote_copies.values() {
            if copy.ped_ptr != 0 {
                out.insert(copy.ped_ptr);
            }
        }
    }

    /// Registers a newly spawned remote NPC copy after `engine_spawn_ped` succeeds.
    pub fn register_remote_copy(
        &mut self,
        state: &SharedNpcState,
        ped_ptr: usize,
        handle: u32,
        vtable: usize,
        now: Instant,
    ) {
        if let Some(prev) = self.remote_copies.insert(
            state.net_id,
            RemoteNpcCopy {
                net_id: state.net_id,
                owner: state.owner,
                owner_epoch: state.owner_epoch,
                model: state.model,
                ped_ptr,
                handle,
                vtable,
                spawned_at: now,
                ticks_since_spawn: 0,
                interp: NpcInterpBuffer::new(state.pos, state.heading, state.vel, now),
                auth_health: state.health,
                auth_flags: state.flags,
                death_applied: (state.flags & npc_flags::DEAD) != 0,
                last_engine_health: None,
                last_damage_report_at: None,
                stale_local_damage_record: false,
            },
        ) && prev.ped_ptr != 0
            && prev.ped_ptr != ped_ptr
        {
            self.remote_copy_ptrs.remove(&prev.ped_ptr);
        }
        if ped_ptr != 0 {
            self.remote_copy_ptrs.insert(ped_ptr);
        }
    }

    /// Removes a remote copy whose engine handle became invalid (e.g. engine purged it).
    pub fn remove_remote_copy(&mut self, net_id: NetEntityId) -> Option<RemoteNpcCopy> {
        let removed = self.remote_copies.remove(&net_id)?;
        if removed.ped_ptr != 0 {
            self.remote_copy_ptrs.remove(&removed.ped_ptr);
        }
        Some(removed)
    }

    /// Applies server -> owner `NpcAssignment` confirmations (`local_id -> net_id, owner_epoch`).
    pub fn apply_assignments(&mut self, assigns: &[NpcAssignment]) {
        for assign in assigns {
            if !assign.net_id.is_valid() {
                continue;
            }
            if let Some(binding) = self
                .owned_by_handle
                .values_mut()
                .find(|b| b.local_id == assign.local_id)
                && assign.owner_epoch >= binding.owner_epoch
            {
                binding.net_id = assign.net_id;
                binding.owner_epoch = assign.owner_epoch;
                self.owned_by_net_id.insert(assign.net_id, binding.handle);
            }
        }
    }

    /// Applies epoch-stamped ownership transfers (`EVENT_LMP3_OWNERSHIP_EPOCH`):
    /// - If ownership transferred **to us**, promotes our existing remote copy into `owned_by_handle`
    ///   (seamless adoption with zero respawn flicker) and returns its `(net_id, ped_ptr, handle)`.
    /// - If ownership transferred **away from us**, drops it from `owned_by_handle` immediately.
    pub fn apply_ownership_transfers(
        &mut self,
        local_pid: PlayerId,
        transfers: &[OwnershipEpochWire],
    ) -> Vec<(NetEntityId, usize, u32)> {
        let mut adopted = Vec::new();
        for tr in transfers {
            if !tr.net_id.is_valid() {
                continue;
            }
            if tr.new_owner == local_pid {
                if let Some(copy) = self.remote_copies.remove(&tr.net_id) {
                    if copy.ped_ptr != 0 {
                        self.remote_copy_ptrs.remove(&copy.ped_ptr);
                    }
                    let local_id = self.alloc_local_id();
                    let (pos, _) = copy.interp.sample(copy.spawned_at);
                    let binding = OwnedNpcBinding {
                        local_id,
                        ped_ptr: copy.ped_ptr,
                        handle: copy.handle,
                        vtable: copy.vtable,
                        net_id: tr.net_id,
                        owner_epoch: tr.owner_epoch,
                        model: copy.model,
                        last_health: copy.auth_health,
                        last_flags: copy.auth_flags,
                        last_pos: pos,
                        active: true,
                        last_selected_at: Instant::now(),
                        retired: false,
                    };
                    let was_active = self
                        .owned_by_handle
                        .insert(copy.handle, binding)
                        .is_some_and(|prev| prev.active);
                    if !was_active {
                        self.active_owned_count = self.active_owned_count.saturating_add(1);
                    }
                    self.owned_by_net_id.insert(tr.net_id, copy.handle);
                    self.last_scan_at = None;
                    self.last_batch_sent_at = None;
                    adopted.push((tr.net_id, copy.ped_ptr, copy.handle));
                } else if let Some(&handle) = self.owned_by_net_id.get(&tr.net_id)
                    && let Some(binding) = self.owned_by_handle.get_mut(&handle)
                    && tr.owner_epoch >= binding.owner_epoch
                {
                    binding.owner_epoch = tr.owner_epoch;
                }
            } else {
                if let Some(handle) = self.owned_by_net_id.remove(&tr.net_id)
                    && let Some(removed) = self.owned_by_handle.remove(&handle)
                    && removed.active
                {
                    self.active_owned_count = self.active_owned_count.saturating_sub(1);
                }
                if let Some(copy) = self.remote_copies.get_mut(&tr.net_id)
                    && tr.owner_epoch >= copy.owner_epoch
                {
                    copy.owner = tr.new_owner;
                    copy.owner_epoch = tr.owner_epoch;
                }
            }
        }
        adopted
    }

    /// Reconciles scanned local ambient on-foot peds against owned bindings with rank-edge and
    /// range hysteresis (`OWNED_NPC_RANK_HYSTERESIS_M`, `OWNED_NPC_KEEP_RADIUS_M`) plus dormant
    /// binding retention (`OWNED_NPC_BINDING_GRACE`), emitting a rate-limited `LocalNpcBatch`
    /// when due without cloning `excluded_ptrs` or rebuilding temporary collections.
    pub fn prepare_owned_batch(
        &mut self,
        local_pos: [f32; 3],
        scanned: &[ScannedAmbientPed],
        excluded_ptrs: &HashSet<usize>,
        now: Instant,
        tick_ms: u32,
    ) -> Option<LocalNpcBatch> {
        self.last_scan_at = Some(now);
        self.scratch_ranked.clear();
        self.scratch_selected_handles.clear();

        if local_pos.iter().all(|v| v.is_finite()) {
            let enter_sq = SCOPE_RADIUS_SQ;
            let keep_sq = OWNED_NPC_KEEP_RADIUS_M * OWNED_NPC_KEEP_RADIUS_M;
            for &p in scanned {
                if p.ped_ptr == 0
                    || p.handle == 0
                    || p.model == 0
                    || excluded_ptrs.contains(&p.ped_ptr)
                    || self.remote_copy_ptrs.contains(&p.ped_ptr)
                    || !p.pos.iter().all(|v| v.is_finite())
                    || !p.heading.is_finite()
                {
                    continue;
                }
                let d2 = dist_sq_3d(local_pos, p.pos);
                let mut is_active_owned = false;
                if let Some(b) = self.owned_by_handle.get_mut(&p.handle) {
                    if b.retired {
                        let still_dead = (p.flags & npc_flags::DEAD) != 0 || p.health == 0;
                        if still_dead {
                            // The body is still around: keep remembering it, report nothing.
                            b.last_selected_at = now;
                            continue;
                        }
                        b.retired = false;
                    }
                    is_active_owned = b.active;
                }
                let max_sq = if is_active_owned { keep_sq } else { enter_sq };
                if d2 > max_sq {
                    continue;
                }
                let dist = d2.sqrt();
                let rank_dist = if is_active_owned {
                    (dist - OWNED_NPC_RANK_HYSTERESIS_M).max(0.0)
                } else {
                    dist
                };
                self.scratch_ranked.push((rank_dist, p));
            }
            self.scratch_ranked
                .sort_by(|(da, a), (db, b)| da.total_cmp(db).then_with(|| a.handle.cmp(&b.handle)));
            self.scratch_ranked.truncate(MAX_OWNED_NPCS_PER_PLAYER);
        }

        for &(_, p) in &self.scratch_ranked {
            self.scratch_selected_handles.insert(p.handle);
        }

        // Hysteresis retention: keep bindings that drop past the 24-NPC edge dormant for
        // `OWNED_NPC_BINDING_GRACE` so re-entering peds preserve their `local_id`, `net_id`,
        // and `owner_epoch` instead of triggering duplicate registration. The grace ends before
        // the server's stale timeout, so a kept binding never names an NPC the server dropped.
        let selected_handles = &self.scratch_selected_handles;
        let owned_by_net_id = &mut self.owned_by_net_id;
        self.owned_by_handle.retain(|&handle, binding| {
            if selected_handles.contains(&handle) {
                return true;
            }
            binding.active = false;
            let keep = now.saturating_duration_since(binding.last_selected_at)
                < OWNED_NPC_BINDING_GRACE;
            if !keep && binding.net_id.is_valid() {
                owned_by_net_id.remove(&binding.net_id);
            }
            keep
        });

        let mut urgent = false;
        let selected_len = self.scratch_ranked.len();
        let mut entries = Vec::with_capacity(selected_len);
        for idx in 0..selected_len {
            let ped = self.scratch_ranked[idx].1;
            let binding = match self.owned_by_handle.get_mut(&ped.handle) {
                Some(b) => {
                    if !b.active || b.last_health != ped.health || b.last_flags != ped.flags {
                        urgent = true;
                    }
                    b.ped_ptr = ped.ped_ptr;
                    b.vtable = ped.vtable;
                    b.last_health = ped.health;
                    b.last_flags = ped.flags;
                    b.last_pos = ped.pos;
                    b.active = true;
                    b.last_selected_at = now;
                    *b
                }
                None => {
                    urgent = true;
                    let local_id = self.alloc_local_id();
                    let b = OwnedNpcBinding {
                        local_id,
                        ped_ptr: ped.ped_ptr,
                        handle: ped.handle,
                        vtable: ped.vtable,
                        net_id: NetEntityId::NONE,
                        owner_epoch: 0,
                        model: ped.model,
                        last_health: ped.health,
                        last_flags: ped.flags,
                        last_pos: ped.pos,
                        active: true,
                        last_selected_at: now,
                        retired: false,
                    };
                    self.owned_by_handle.insert(ped.handle, b);
                    b
                }
            };
            entries.push(LocalNpcEntry {
                local_id: binding.local_id,
                net_id: binding.net_id,
                owner_epoch: binding.owner_epoch,
                model: if binding.net_id.is_valid() {
                    0
                } else {
                    ped.model
                },
                pos: ped.pos,
                heading: ped.heading,
                vel: ped.vel,
                health: ped.health,
                flags: ped.flags,
            });
        }
        self.active_owned_count = selected_len;

        // Enforce strict upper bound on retained dormant bindings.
        if self.owned_by_handle.len() > MAX_RETAINED_OWNED_BINDINGS {
            self.scratch_evict_handles.clear();
            for (&handle, b) in &self.owned_by_handle {
                if !b.active {
                    self.scratch_evict_handles.push((b.last_selected_at, handle));
                }
            }
            self.scratch_evict_handles.sort_by_key(|&(ts, _)| ts);
            let excess = self
                .owned_by_handle
                .len()
                .saturating_sub(MAX_RETAINED_OWNED_BINDINGS);
            for &(_, handle) in self.scratch_evict_handles.iter().take(excess) {
                if let Some(removed) = self.owned_by_handle.remove(&handle)
                    && removed.net_id.is_valid()
                {
                    self.owned_by_net_id.remove(&removed.net_id);
                }
            }
        }

        if entries.is_empty() {
            return None;
        }
        let min_interval = if urgent {
            OWNED_NPC_URGENT_INTERVAL
        } else {
            OWNED_NPC_BATCH_INTERVAL
        };
        if let Some(last) = self.last_batch_sent_at
            && now.saturating_duration_since(last) < min_interval
        {
            return None;
        }
        self.last_batch_sent_at = Some(now);
        Some(LocalNpcBatch {
            tick_ms,
            npcs: entries,
        })
    }

    /// Reconciles server-replicated `SharedNpcState`s and explicit `despawns` against locally
    /// spawned remote NPC copies, updating interpolation buffers and returning spawn/despawn actions.
    pub fn reconcile_remote_targets(
        &mut self,
        local_pid: PlayerId,
        local_pos: [f32; 3],
        remote_states: &BTreeMap<NetEntityId, SharedNpcState>,
        despawns: &[NetEntityId],
        now: Instant,
    ) -> RemoteNpcReconcilePlan {
        let mut plan = RemoteNpcReconcilePlan::default();

        // 1. Explicit despawns.
        for &id in despawns {
            if let Some(copy) = self.remote_copies.remove(&id) {
                if copy.ped_ptr != 0 {
                    self.remote_copy_ptrs.remove(&copy.ped_ptr);
                }
                plan.to_despawn
                    .push((id, copy.ped_ptr, copy.handle, copy.vtable));
            }
            // The server no longer has an NPC we own. A dormant binding is simply forgotten.
            // One we still report loses its id and registers again on the next batch, because
            // the server throws away every update that names an id it does not know. A body
            // whose corpse time ran out is not registered again.
            if let Some(handle) = self.owned_by_net_id.remove(&id) {
                let still_reported = self.owned_by_handle.get(&handle).is_some_and(|b| b.active);
                if !still_reported {
                    self.owned_by_handle.remove(&handle);
                } else if let Some(binding) = self.owned_by_handle.get_mut(&handle) {
                    binding.net_id = NetEntityId::NONE;
                    binding.owner_epoch = 0;
                    binding.retired =
                        (binding.last_flags & npc_flags::DEAD) != 0 || binding.last_health == 0;
                    self.last_scan_at = None;
                    self.last_batch_sent_at = None;
                }
            }
        }

        // 2. Despawn any remote copy no longer present in `remote_states`, now owned by us, or > 135 m.
        let max_keep_sq = OWNED_NPC_KEEP_RADIUS_M * OWNED_NPC_KEEP_RADIUS_M;
        self.scratch_stale_ids.clear();
        for &id in self.remote_copies.keys() {
            let stale = match remote_states.get(&id) {
                None => true,
                Some(st) => {
                    st.owner == local_pid
                        || self.owned_by_net_id.contains_key(&id)
                        || (local_pos.iter().all(|v| v.is_finite())
                            && dist_sq_3d(local_pos, st.pos) > max_keep_sq)
                }
            };
            if stale {
                self.scratch_stale_ids.push(id);
            }
        }
        for i in 0..self.scratch_stale_ids.len() {
            let id = self.scratch_stale_ids[i];
            if let Some(copy) = self.remote_copies.remove(&id) {
                if copy.ped_ptr != 0 {
                    self.remote_copy_ptrs.remove(&copy.ped_ptr);
                }
                plan.to_despawn
                    .push((id, copy.ped_ptr, copy.handle, copy.vtable));
            }
        }

        // 3. Update existing copies and collect missing ones sorted nearest first.
        self.scratch_missing.clear();
        for (&id, &st) in remote_states {
            if !id.is_valid() || st.owner == local_pid || self.owned_by_net_id.contains_key(&id) {
                continue;
            }
            if let Some(copy) = self.remote_copies.get_mut(&id) {
                if st.owner.is_valid() && st.owner_epoch >= copy.owner_epoch {
                    copy.owner = st.owner;
                    copy.owner_epoch = st.owner_epoch;
                }
                copy.auth_health = st.health;
                copy.auth_flags = st.flags;
                copy.interp.push_sample(st.pos, st.heading, st.vel, now);
            } else if st.model != 0 {
                let d2 = if local_pos.iter().all(|v| v.is_finite()) {
                    dist_sq_3d(local_pos, st.pos)
                } else {
                    0.0
                };
                if d2 <= SCOPE_RADIUS_SQ {
                    self.scratch_missing.push((d2, st));
                }
            }
        }

        let budget = MAX_REMOTE_NPC_COPIES
            .saturating_sub(self.remote_copies.len())
            .min(MAX_NPC_SPAWNS_PER_TICK);
        if budget > 0 && !self.scratch_missing.is_empty() {
            self.scratch_missing
                .sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.net_id.cmp(&b.1.net_id)));
            self.scratch_missing.truncate(budget);
            plan.to_spawn
                .extend(self.scratch_missing.iter().map(|&(_, st)| st));
        }

        plan
    }

    /// Evaluates a local hit observed on a remote NPC copy (Commit 3 damage routing — attacker side).
    /// Returns `Some(NpcDamageWire)` if cooldown allows and the remote copy is still alive.
    #[allow(clippy::too_many_arguments)]
    pub fn record_local_hit_on_remote_copy(
        &mut self,
        net_id: NetEntityId,
        local_pid: PlayerId,
        damage: u8,
        weapon_hash: u32,
        hit_pos: [f32; 3],
        now: Instant,
    ) -> Option<NpcDamageWire> {
        let copy = self.remote_copies.get_mut(&net_id)?;
        if damage == 0 || (copy.auth_flags & npc_flags::DEAD) != 0 || copy.auth_health == 0 {
            return None;
        }
        if let Some(last) = copy.last_damage_report_at
            && now.saturating_duration_since(last) < NPC_DAMAGE_REPORT_COOLDOWN
        {
            return None;
        }
        copy.last_damage_report_at = Some(now);
        Some(NpcDamageWire {
            net_id,
            owner_epoch: copy.owner_epoch,
            attacker: local_pid,
            damage: damage.min(100),
            weapon_hash,
            hit_pos,
        })
    }

    /// Applies incoming server-routed damage on the authoritative owner side (Commit 3).
    /// Strictly checks that we own `dmg.net_id` and that `dmg.owner_epoch >= binding.owner_epoch`.
    pub fn apply_incoming_owner_damage(
        &mut self,
        dmg: &NpcDamageWire,
    ) -> Option<OwnedNpcDamageAction> {
        if dmg.damage == 0 || !dmg.net_id.is_valid() {
            return None;
        }
        let &handle = self.owned_by_net_id.get(&dmg.net_id)?;
        let binding = self.owned_by_handle.get_mut(&handle)?;
        if dmg.owner_epoch != 0 && dmg.owner_epoch < binding.owner_epoch {
            return None;
        }
        if (binding.last_flags & npc_flags::DEAD) != 0 || binding.last_health == 0 {
            return None;
        }
        let new_health = binding.last_health.saturating_sub(dmg.damage);
        let lethal = new_health == 0;
        binding.last_health = new_health;
        if lethal {
            binding.last_flags |= npc_flags::DEAD;
        }
        // Force immediate scan + upload on the next tick so death/damage replicates without delay.
        self.last_scan_at = None;
        self.last_batch_sent_at = None;
        Some(OwnedNpcDamageAction {
            net_id: dmg.net_id,
            ped_ptr: binding.ped_ptr,
            handle: binding.handle,
            vtable: binding.vtable,
            new_health,
            lethal,
            weapon_hash: dmg.weapon_hash,
        })
    }

    /// Updates and returns the smoothed local ambient crowd density multiplier (`0.0..=1.0`)
    /// based on nearby remote players within [`CROWD_THINNING_RADIUS_M`] and active remote NPCs.
    pub fn step_crowd_thinning(
        &mut self,
        local_pos: [f32; 3],
        remote_player_positions: &[[f32; 3]],
        dt_secs: f32,
    ) -> f32 {
        self.step_crowd_thinning_iter(local_pos, remote_player_positions.iter().copied(), dt_secs)
    }

    /// Allocation-free iterator variant of [`Self::step_crowd_thinning`] for the per-frame hot path.
    pub fn step_crowd_thinning_iter(
        &mut self,
        local_pos: [f32; 3],
        remote_player_positions: impl Iterator<Item = [f32; 3]>,
        dt_secs: f32,
    ) -> f32 {
        let nearby_peers = count_nearby_player_positions(local_pos, remote_player_positions);
        self.crowd_thinning.step(
            nearby_peers,
            self.remote_copies.len(),
            self.active_owned_count,
            dt_secs,
        )
    }

    #[inline]
    pub fn current_crowd_density_multiplier(&self) -> f32 {
        self.crowd_thinning.current()
    }

    fn alloc_local_id(&mut self) -> u32 {
        let id = self.next_local_id;
        self.next_local_id = self.next_local_id.wrapping_add(1).max(1);
        id
    }
}

/// Counts other players within [`CROWD_THINNING_RADIUS_M`] (120 m) of `local_pos` (slice helper).
pub fn count_nearby_players(local_pos: [f32; 3], remote_player_positions: &[[f32; 3]]) -> usize {
    count_nearby_player_positions(local_pos, remote_player_positions.iter().copied())
}

/// Allocation-free iterator helper counting nearby players within [`CROWD_THINNING_RADIUS_M`].
pub fn count_nearby_player_positions(
    local_pos: [f32; 3],
    remote_player_positions: impl Iterator<Item = [f32; 3]>,
) -> usize {
    if !local_pos.iter().all(|v| v.is_finite()) {
        return 0;
    }
    remote_player_positions
        .filter(|p| p.iter().all(|v| v.is_finite()) && dist_sq_3d(local_pos, *p) <= SCOPE_RADIUS_SQ)
        .count()
}

/// Computes the target local ambient ped density multiplier (`0.0..=1.0`) so total visible NPCs
/// around clustered players remain steady at [`CROWD_TARGET_VISIBLE_NPCS`] instead of scaling
/// linearly with player count.
///
/// - Alone (`nearby_peers == 0`, `remote_npcs == 0`): returns `1.0` (100% normal SP density).
/// - With `k` nearby players: scales by `1 / (1 + k)`, further thinned proportionally as
///   `remote_npcs` fills the 24-NPC visible budget (reaching `0.0` when `remote_npcs >= 24`).
pub fn compute_crowd_thinning_target(
    nearby_peers: usize,
    remote_npcs: usize,
    local_owned_npcs: usize,
) -> f32 {
    if nearby_peers == 0 && remote_npcs == 0 {
        return 1.0;
    }
    let peer_share = 1.0 / (1.0 + nearby_peers as f32);
    let remote_fill = (remote_npcs as f32 / CROWD_TARGET_VISIBLE_NPCS as f32).clamp(0.0, 1.0);
    let total_visible = remote_npcs.saturating_add(local_owned_npcs);
    let headroom = if total_visible >= CROWD_TARGET_VISIBLE_NPCS {
        0.0
    } else {
        (1.0 - remote_fill).clamp(0.0, 1.0)
    };
    (peer_share * headroom).clamp(0.0, 1.0)
}

/// Exponentially smoothed crowd thinning controller preventing density flicker at the 120 m edge.
#[derive(Copy, Clone, Debug)]
pub struct CrowdThinningController {
    current: f32,
}

impl Default for CrowdThinningController {
    fn default() -> Self {
        Self::new()
    }
}

impl CrowdThinningController {
    pub const fn new() -> Self {
        Self { current: 1.0 }
    }

    pub fn reset(&mut self) {
        self.current = 1.0;
    }

    #[inline]
    pub const fn current(&self) -> f32 {
        self.current
    }

    /// Advances smoothed density toward [`compute_crowd_thinning_target`] with ~0.5 s time constant.
    pub fn step(
        &mut self,
        nearby_peers: usize,
        remote_npcs: usize,
        local_owned_npcs: usize,
        dt_secs: f32,
    ) -> f32 {
        let target = compute_crowd_thinning_target(nearby_peers, remote_npcs, local_owned_npcs);
        let dt = if dt_secs.is_finite() && dt_secs > 0.0 {
            dt_secs.clamp(0.0, 1.0)
        } else {
            0.016
        };
        let alpha = (dt * 2.5).clamp(0.0, 1.0);
        self.current = (self.current + (target - self.current) * alpha).clamp(0.0, 1.0);
        if (self.current - target).abs() < 0.002 {
            self.current = target;
        }
        self.current
    }
}

#[inline]
fn dist_sq_3d(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_scanned(idx: u32, x: f32) -> ScannedAmbientPed {
        ScannedAmbientPed {
            ped_ptr: 0x1000_0000 + (idx as usize) * 0x1000,
            handle: 0x0006_0000 | (idx + 1),
            vtable: 0x7FF6_0000_1000,
            model: 0x1111_0000 + u64::from(idx),
            pos: [x, 0.0, 20.0],
            heading: 0.25,
            vel: [1.3, 0.0, 0.0],
            health: 100,
            flags: npc_flags::WALKING,
        }
    }

    #[test]
    fn selects_nearest_24_within_120m_and_excludes_players_and_copies() {
        let mut scanned = Vec::new();
        for i in 0..32u32 {
            let x = if i < 28 {
                2.0 + (i as f32) * 4.0 // 2..=110 m
            } else {
                125.0 + (i as f32) * 3.0 // > 120 m
            };
            scanned.push(make_scanned(i, x));
        }
        let mut excluded = HashSet::new();
        excluded.insert(scanned[0].ped_ptr); // e.g. local player
        excluded.insert(scanned[1].ped_ptr); // e.g. remote avatar

        let picked = select_nearest_owned_candidates(
            [0.0, 0.0, 20.0],
            &scanned,
            &excluded,
            MAX_OWNED_NPCS_PER_PLAYER,
            SHARED_NPC_SCOPE_RADIUS_M,
        );
        assert_eq!(picked.len(), 24);
        assert!(picked.iter().all(|p| !excluded.contains(&p.ped_ptr)));
        // Nearest remaining starts at idx=2 (x=10) through idx=25 (x=102).
        assert_eq!(picked[0].handle, scanned[2].handle);
        assert_eq!(picked[23].handle, scanned[25].handle);
    }

    #[test]
    fn interp_buffer_blends_smoothly_and_snaps_on_large_warp() {
        let t0 = Instant::now();
        let mut buf = NpcInterpBuffer::new([0.0, 0.0, 20.0], 0.0, [2.0, 0.0, 0.0], t0);
        let t1 = t0 + Duration::from_millis(100);
        let snapped = buf.push_sample([0.2, 0.0, 20.0], 0.5, [2.0, 0.0, 0.0], t1);
        assert!(!snapped);

        let (mid_pos, mid_hdg) = buf.sample(t1 + Duration::from_millis(60));
        assert!(mid_pos[0] > 0.08 && mid_pos[0] < 0.21, "mid_pos={mid_pos:?}");
        assert!(mid_hdg > 0.15 && mid_hdg < 0.45, "mid_hdg={mid_hdg}");

        // Large >4.5 m warp snaps cleanly.
        let t2 = t1 + Duration::from_millis(120);
        let snapped_warp = buf.push_sample([25.0, 0.0, 20.0], 1.0, [0.0; 3], t2);
        assert!(snapped_warp);
        let (warp_pos, _) = buf.sample(t2);
        assert!((warp_pos[0] - 25.0).abs() < 1e-4);
    }

    #[test]
    fn ownership_transfer_adopts_remote_copy_without_respawn() {
        let now = Instant::now();
        let mut cli = SharedNpcClient::new();
        let st = SharedNpcState {
            net_id: NetEntityId(42),
            owner: PlayerId(1),
            owner_epoch: 1,
            model: 0xDEAD_BEEF,
            pos: [12.0, 4.0, 20.0],
            heading: 0.4,
            vel: [1.0, 0.0, 0.0],
            health: 85,
            flags: npc_flags::WALKING,
        };
        cli.register_remote_copy(&st, 0x2000_1000, 0x0006_0055, 0x7FF6_1234, now);
        assert_eq!(cli.remote_copy_count(), 1);
        assert_eq!(cli.owned_count(), 0);

        let adopted = cli.apply_ownership_transfers(
            PlayerId(2),
            &[OwnershipEpochWire {
                net_id: NetEntityId(42),
                old_owner: PlayerId(1),
                new_owner: PlayerId(2),
                owner_epoch: 2,
                reason: "owner_disconnect".to_owned(),
            }],
        );
        assert_eq!(adopted, vec![(NetEntityId(42), 0x2000_1000, 0x0006_0055)]);
        assert_eq!(cli.remote_copy_count(), 0);
        assert_eq!(cli.owned_count(), 1);
        let b = cli.owned_binding_by_net_id(NetEntityId(42)).unwrap();
        assert_eq!(b.owner_epoch, 2);
        assert_eq!(b.last_health, 85);
    }

    #[test]
    fn damage_routing_attacker_cooldown_and_owner_epoch_fencing() {
        let now = Instant::now();
        let mut attacker_cli = SharedNpcClient::new();
        let st = SharedNpcState {
            net_id: NetEntityId(77),
            owner: PlayerId(1),
            owner_epoch: 2,
            model: 0x1234,
            pos: [5.0, 0.0, 20.0],
            heading: 0.0,
            vel: [0.0; 3],
            health: 100,
            flags: 0,
        };
        attacker_cli.register_remote_copy(&st, 0x3000_1000, 0x0006_0077, 0x7FF6_1234, now);

        let hit1 = attacker_cli.record_local_hit_on_remote_copy(
            NetEntityId(77),
            PlayerId(2),
            40,
            0x1B06_D571,
            [5.0, 0.0, 20.5],
            now,
        );
        assert!(hit1.is_some());
        // Cooldown prevents duplicate frame-spam within 60 ms.
        assert!(
            attacker_cli
                .record_local_hit_on_remote_copy(
                    NetEntityId(77),
                    PlayerId(2),
                    40,
                    0x1B06_D571,
                    [5.0, 0.0, 20.5],
                    now + Duration::from_millis(20),
                )
                .is_none()
        );

        // Owner side applies damage & rejects stale epoch.
        let mut owner_cli = SharedNpcClient::new();
        let scan = [make_scanned(5, 5.0)];
        let _ = owner_cli.prepare_owned_batch([0.0, 0.0, 20.0], &scan, &HashSet::new(), now, 100);
        let local_id = owner_cli.owned_by_handle.values().next().unwrap().local_id;
        owner_cli.apply_assignments(&[NpcAssignment {
            local_id,
            net_id: NetEntityId(77),
            owner_epoch: 2,
        }]);

        let stale = NpcDamageWire {
            net_id: NetEntityId(77),
            owner_epoch: 1,
            attacker: PlayerId(2),
            damage: 40,
            weapon_hash: 0x1B06_D571,
            hit_pos: [5.0, 0.0, 20.5],
        };
        assert!(owner_cli.apply_incoming_owner_damage(&stale).is_none());

        let valid = hit1.unwrap();
        let act1 = owner_cli.apply_incoming_owner_damage(&valid).unwrap();
        assert_eq!(act1.new_health, 60);
        assert!(!act1.lethal);

        let lethal_hit = NpcDamageWire { damage: 80, ..valid };
        let act2 = owner_cli.apply_incoming_owner_damage(&lethal_hit).unwrap();
        assert_eq!(act2.new_health, 0);
        assert!(act2.lethal);
    }

    #[test]
    fn crowd_thinning_keeps_density_steady_near_other_players() {
        // Alone: full 1.0 density.
        assert_eq!(compute_crowd_thinning_target(0, 0, 12), 1.0);
        // 1 nearby player, 12 remote NPCs: share = 0.5, headroom = 0.5 -> 0.25.
        let m1 = compute_crowd_thinning_target(1, 12, 8);
        assert!((m1 - 0.25).abs() < 1e-4, "m1={m1}");
        // Full 24 remote NPCs visible: local ambient spawns thinned to 0.0.
        assert_eq!(compute_crowd_thinning_target(3, 24, 0), 0.0);
        // Already at 24 total visible (16 remote + 8 local): thinned to 0.0.
        assert_eq!(compute_crowd_thinning_target(2, 16, 8), 0.0);

        let mut ctrl = CrowdThinningController::new();
        let mut m = 1.0;
        for _ in 0..40 {
            m = ctrl.step(3, 18, 4, 0.05);
        }
        let target = compute_crowd_thinning_target(3, 18, 4);
        assert!((m - target).abs() < 0.01, "m={m} target={target}");

        // Equilibrium check across 1, 2, 4, 8, and 32 clustered players: total expected local +
        // remote NPCs stays strictly bounded around CROWD_TARGET_VISIBLE_NPCS (24).
        for players in [1usize, 2, 4, 8, 32] {
            let nearby = players - 1;
            let mult = compute_crowd_thinning_target(nearby, 0, 0);
            let combined_local_rate = (players as f32) * mult;
            assert!(
                (combined_local_rate - 1.0).abs() < 1e-4,
                "players={players}: combined_local_rate={combined_local_rate} should stay 1.0x"
            );
        }
    }

    #[test]
    fn t021_fix3_hysteresis_preserves_binding_and_net_id_at_24_npc_edge() {
        let t0 = Instant::now();
        let mut cli = SharedNpcClient::new();
        let local_pos = [0.0, 0.0, 20.0];
        let excluded = HashSet::new();

        // 24 peds at x = 10, 13, ..., 79 m (ped #23 is at x = 79 m).
        let scanned: Vec<ScannedAmbientPed> = (0..24u32)
            .map(|i| make_scanned(i, 10.0 + (i as f32) * 3.0))
            .collect();
        let batch1 = cli
            .prepare_owned_batch(local_pos, &scanned, &excluded, t0, 100)
            .expect("initial batch");
        assert_eq!(batch1.npcs.len(), 24);
        let assigns: Vec<NpcAssignment> = batch1
            .npcs
            .iter()
            .enumerate()
            .map(|(i, e)| NpcAssignment {
                local_id: e.local_id,
                net_id: NetEntityId(100 + i as u32),
                owner_epoch: 1,
            })
            .collect();
        cli.apply_assignments(&assigns);

        let edge_handle = scanned[23].handle;
        let edge_orig = *cli.owned_by_handle.get(&edge_handle).expect("edge binding");
        assert!(edge_orig.net_id.is_valid());

        // 1. Ped #24 appears at 76 m (3 m closer than ped #23 at 79 m — inside rank hysteresis).
        //    Ped #23 MUST retain its active slot and net_id without thrashing.
        let intruder_near_edge = make_scanned(24, 76.0);
        let mut with_near_intruder = scanned.clone();
        with_near_intruder.push(intruder_near_edge);
        let t1 = t0 + Duration::from_millis(120);
        let batch2 = cli
            .prepare_owned_batch(local_pos, &with_near_intruder, &excluded, t1, 220)
            .expect("batch2");
        let kept = batch2
            .npcs
            .iter()
            .find(|e| e.local_id == edge_orig.local_id)
            .expect("edge ped must remain selected within hysteresis margin");
        assert_eq!(kept.net_id, edge_orig.net_id);
        assert_eq!(kept.owner_epoch, edge_orig.owner_epoch);

        // 2. Ped #24 moves much closer (x = 20 m, decisively beating hysteresis), bumping ped #23.
        let intruder_close = make_scanned(24, 20.0);
        let mut with_close_intruder = scanned.clone();
        with_close_intruder.push(intruder_close);
        let t2 = t1 + Duration::from_millis(120);
        let batch3 = cli
            .prepare_owned_batch(local_pos, &with_close_intruder, &excluded, t2, 340)
            .expect("batch3");
        assert_eq!(batch3.npcs.len(), 24);
        assert_eq!(cli.owned_count(), 24);
        assert!(
            batch3.npcs.iter().all(|e| e.net_id != edge_orig.net_id),
            "decisively closer intruder should take the 24th active slot"
        );

        // 3. 1 s later (inside the grace), intruder departs and ped #23 re-enters top 24.
        //    Its original binding (local_id, net_id, owner_epoch) MUST be preserved — never NONE!
        let t3 = t2 + Duration::from_secs(1);
        let batch4 = cli
            .prepare_owned_batch(local_pos, &scanned, &excluded, t3, 1340)
            .expect("batch4");
        let restored = batch4
            .npcs
            .iter()
            .find(|e| e.net_id == edge_orig.net_id)
            .expect("re-entering ped must preserve original net_id without re-registration");
        assert_eq!(restored.local_id, edge_orig.local_id);
        assert_eq!(restored.owner_epoch, edge_orig.owner_epoch);
        assert_eq!(restored.model, 0, "known net_id must not re-send model for re-registration");

        // 4. Push ped #23 out again and let the grace run out: the dormant binding is pruned.
        let t4 = t3 + Duration::from_millis(120);
        let _ = cli.prepare_owned_batch(local_pos, &with_close_intruder, &excluded, t4, 1460);
        let t5 = t4 + Duration::from_secs(7);
        let _ = cli.prepare_owned_batch(local_pos, &with_close_intruder, &excluded, t5, 8460);
        assert!(
            cli.owned_binding_by_net_id(edge_orig.net_id).is_none(),
            "dormant binding must be pruned once its grace has run out"
        );
    }

    #[test]
    fn t021_fix5_scan_gate_runs_at_10hz_and_excludes_remote_copies_without_clone() {
        let t0 = Instant::now();
        let mut cli = SharedNpcClient::new();
        let local_pos = [0.0, 0.0, 20.0];
        let excluded = HashSet::new();

        // Register a remote copy and ensure `prepare_owned_batch` excludes its ped_ptr even when
        // caller passes an empty `excluded_ptrs` set (maintained internally without cloning).
        let remote_st = SharedNpcState {
            net_id: NetEntityId(55),
            owner: PlayerId(9),
            owner_epoch: 1,
            model: 0x1111_0000,
            pos: [5.0, 0.0, 20.0],
            heading: 0.0,
            vel: [0.0; 3],
            health: 100,
            flags: 0,
        };
        let ped_copy = make_scanned(0, 5.0);
        let ped_local = make_scanned(1, 8.0);
        cli.register_remote_copy(&remote_st, ped_copy.ped_ptr, ped_copy.handle, ped_copy.vtable, t0);

        assert!(cli.should_scan_owned_batch(t0));
        let batch = cli
            .prepare_owned_batch(local_pos, &[ped_copy, ped_local], &excluded, t0, 100)
            .expect("first batch");
        assert_eq!(batch.npcs.len(), 1, "remote copy ped_ptr must be excluded");
        assert_eq!(batch.npcs[0].model, ped_local.model);

        // Native scan stays gated off between 10 Hz intervals (16..99 ms).
        for ms in [16u64, 33, 50, 83, 99] {
            assert!(
                !cli.should_scan_owned_batch(t0 + Duration::from_millis(ms)),
                "scan must not run at +{ms} ms"
            );
        }
        assert!(cli.should_scan_owned_batch(t0 + OWNED_NPC_BATCH_INTERVAL));

        // Even an empty scan enforces the 10 Hz scan cadence.
        let t1 = t0 + OWNED_NPC_BATCH_INTERVAL;
        assert!(
            cli.prepare_owned_batch(local_pos, &[], &excluded, t1, 200)
                .is_none()
        );
        assert!(!cli.should_scan_owned_batch(t1 + Duration::from_millis(33)));
        assert!(cli.should_scan_owned_batch(t1 + OWNED_NPC_BATCH_INTERVAL));

        // Incoming owner damage immediately wakes the scan gate so death/damage uploads promptly.
        cli.apply_assignments(&[NpcAssignment {
            local_id: batch.npcs[0].local_id,
            net_id: NetEntityId(88),
            owner_epoch: 1,
        }]);
        let dmg = NpcDamageWire {
            net_id: NetEntityId(88),
            owner_epoch: 1,
            attacker: PlayerId(2),
            damage: 25,
            weapon_hash: 0x1B06_D571,
            hit_pos: [8.0, 0.0, 20.0],
        };
        assert!(cli.apply_incoming_owner_damage(&dmg).is_some());
        assert!(cli.should_scan_owned_batch(t1 + Duration::from_millis(16)));
    }

    /// Registers `count` peds at 10, 13, 16... m and hands each a server id (`100 + index`).
    fn register_peds(
        cli: &mut SharedNpcClient,
        count: u32,
        t0: Instant,
    ) -> (Vec<ScannedAmbientPed>, LocalNpcBatch) {
        let scanned: Vec<ScannedAmbientPed> = (0..count)
            .map(|i| make_scanned(i, 10.0 + (i as f32) * 3.0))
            .collect();
        let batch = cli
            .prepare_owned_batch([0.0, 0.0, 20.0], &scanned, &HashSet::new(), t0, 100)
            .expect("initial batch");
        let assigns: Vec<NpcAssignment> = batch
            .npcs
            .iter()
            .enumerate()
            .map(|(i, e)| NpcAssignment {
                local_id: e.local_id,
                net_id: NetEntityId(100 + i as u32),
                owner_epoch: 1,
            })
            .collect();
        cli.apply_assignments(&assigns);
        (scanned, batch)
    }

    #[test]
    fn t021_reentry_at_server_stale_time_registers_again_instead_of_reporting_a_dropped_id() {
        let local_pos = [0.0, 0.0, 20.0];
        let excluded = HashSet::new();
        let stale = Duration::from_secs(SHARED_NPC_OWNER_STALE_SECS);

        // Walk back into the nearest 24 just before, exactly at and after the moment the server
        // gives up on an NPC nobody reports.
        for back_after in [
            stale - Duration::from_millis(100),
            stale,
            stale + Duration::from_millis(100),
        ] {
            let t0 = Instant::now();
            let mut cli = SharedNpcClient::new();
            let (scanned, _) = register_peds(&mut cli, 24, t0);
            let edge = *cli
                .owned_by_handle
                .get(&scanned[23].handle)
                .expect("edge binding");
            assert!(edge.net_id.is_valid());

            // A much closer ped takes the 24th slot: the edge ped is no longer reported.
            let mut crowded = scanned.clone();
            crowded.push(make_scanned(24, 20.0));
            let t1 = t0 + Duration::from_millis(120);
            let pushed_out = cli
                .prepare_owned_batch(local_pos, &crowded, &excluded, t1, 220)
                .expect("batch without the edge ped");
            assert!(pushed_out.npcs.iter().all(|e| e.net_id != edge.net_id));

            // Scans keep running at 10 Hz while the edge ped stays outside.
            let mut t = t1;
            while t + OWNED_NPC_BATCH_INTERVAL < t1 + back_after {
                t += OWNED_NPC_BATCH_INTERVAL;
                let _ = cli.prepare_owned_batch(local_pos, &crowded, &excluded, t, 0);
            }

            // By now the server has dropped the NPC. The ped walks back in.
            let back = cli
                .prepare_owned_batch(local_pos, &scanned, &excluded, t1 + back_after, 9_000)
                .expect("batch with the edge ped back");
            assert!(
                back.npcs.iter().all(|e| e.net_id != edge.net_id),
                "back after {back_after:?}: must not report the id the server already dropped"
            );
            let fresh = back
                .npcs
                .iter()
                .find(|e| !e.net_id.is_valid())
                .expect("the returning ped registers as a new NPC");
            assert_ne!(fresh.local_id, edge.local_id);
            assert_eq!(
                fresh.model, scanned[23].model,
                "registration carries the model"
            );
            assert!(cli.owned_binding_by_net_id(edge.net_id).is_none());
        }
    }

    #[test]
    fn t021_binding_grace_ends_before_the_server_stale_timeout() {
        let t0 = Instant::now();
        let mut cli = SharedNpcClient::new();
        let local_pos = [0.0, 0.0, 20.0];
        let excluded = HashSet::new();
        let (scanned, _) = register_peds(&mut cli, 24, t0);
        let edge_id = cli.owned_by_handle[&scanned[23].handle].net_id;

        let mut crowded = scanned.clone();
        crowded.push(make_scanned(24, 20.0));
        let t1 = t0 + Duration::from_millis(120);
        let _ = cli.prepare_owned_batch(local_pos, &crowded, &excluded, t1, 220);

        // Still inside the grace (counted from the last scan that selected the ped): the
        // binding and its id are kept for a quick return.
        let inside = t0 + OWNED_NPC_BINDING_GRACE - Duration::from_millis(50);
        let _ = cli.prepare_owned_batch(local_pos, &crowded, &excluded, inside, 0);
        assert!(cli.owned_binding_by_net_id(edge_id).is_some());

        // Forgotten with the full safety margin left before the server times the NPC out.
        let last_safe = t0
            + Duration::from_secs(
                SHARED_NPC_OWNER_STALE_SECS - OWNED_NPC_BINDING_GRACE_MARGIN_SECS,
            );
        let _ = cli.prepare_owned_batch(local_pos, &crowded, &excluded, last_safe, 0);
        assert!(
            cli.owned_binding_by_net_id(edge_id).is_none(),
            "a dormant binding must be gone before the server can drop its NPC"
        );
    }

    #[test]
    fn t021_server_dropping_a_reported_npc_makes_the_owner_register_it_again() {
        let t0 = Instant::now();
        let mut cli = SharedNpcClient::new();
        let local_pos = [0.0, 0.0, 20.0];
        let excluded = HashSet::new();
        let (scanned, first) = register_peds(&mut cli, 3, t0);
        let dropped_id = NetEntityId(101);
        let local_id = first.npcs[1].local_id;

        // The server says it no longer has NPC 101, which this client still reports.
        let plan = cli.reconcile_remote_targets(
            PlayerId(1),
            local_pos,
            &BTreeMap::new(),
            &[dropped_id],
            t0 + Duration::from_millis(40),
        );
        assert!(
            plan.to_despawn.is_empty(),
            "our own pedestrian is never destroyed"
        );
        assert!(cli.owned_binding_by_net_id(dropped_id).is_none());
        assert!(
            cli.should_scan_owned_batch(t0 + Duration::from_millis(41)),
            "the next scan must not wait for the 10 Hz slot"
        );

        // The very next batch registers the same ped again: same local id, no net id, with model.
        let again = cli
            .prepare_owned_batch(
                local_pos,
                &scanned,
                &excluded,
                t0 + Duration::from_millis(50),
                150,
            )
            .expect("batch after the drop");
        assert_eq!(again.npcs.len(), 3);
        let entry = again
            .npcs
            .iter()
            .find(|e| e.local_id == local_id)
            .expect("the dropped ped is still reported");
        assert!(
            !entry.net_id.is_valid(),
            "the dropped id must not be reported again"
        );
        assert_eq!(entry.owner_epoch, 0);
        assert_eq!(entry.model, scanned[1].model);
        // The other two keep their ids.
        assert_eq!(again.npcs.iter().filter(|e| e.net_id.is_valid()).count(), 2);

        // The server answers with a new id, and updates flow under it from then on.
        cli.apply_assignments(&[NpcAssignment {
            local_id,
            net_id: NetEntityId(555),
            owner_epoch: 1,
        }]);
        let synced = cli
            .prepare_owned_batch(
                local_pos,
                &scanned,
                &excluded,
                t0 + Duration::from_millis(200),
                300,
            )
            .expect("batch after the new assignment");
        let entry = synced
            .npcs
            .iter()
            .find(|e| e.local_id == local_id)
            .expect("entry");
        assert_eq!(entry.net_id, NetEntityId(555));
        assert_eq!(entry.owner_epoch, 1);
        assert_eq!(entry.model, 0);

        // A repeat of the old notice changes nothing.
        let _ = cli.reconcile_remote_targets(
            PlayerId(1),
            local_pos,
            &BTreeMap::new(),
            &[dropped_id],
            t0 + Duration::from_millis(220),
        );
        assert!(cli.owned_binding_by_net_id(NetEntityId(555)).is_some());
    }

    #[test]
    fn t021_server_dropping_a_dead_npc_does_not_register_the_body_again() {
        let t0 = Instant::now();
        let mut cli = SharedNpcClient::new();
        let local_pos = [0.0, 0.0, 20.0];
        let excluded = HashSet::new();
        let (mut scanned, first) = register_peds(&mut cli, 2, t0);
        let dead_local_id = first.npcs[0].local_id;

        // Ped 0 dies and the death is reported.
        scanned[0].health = 0;
        scanned[0].flags = npc_flags::DEAD;
        let t1 = t0 + Duration::from_millis(120);
        let _ = cli.prepare_owned_batch(local_pos, &scanned, &excluded, t1, 220);

        // The server's corpse time runs out and it drops the NPC.
        let _ = cli.reconcile_remote_targets(
            PlayerId(1),
            local_pos,
            &BTreeMap::new(),
            &[NetEntityId(100)],
            t1 + Duration::from_secs(8),
        );

        // The body stays in the local pool for a long time. It is never reported again, neither
        // under the old id nor as a new NPC.
        let mut t = t1 + Duration::from_secs(8);
        for _ in 0..200 {
            t += OWNED_NPC_BATCH_INTERVAL;
            if let Some(batch) = cli.prepare_owned_batch(local_pos, &scanned, &excluded, t, 0) {
                assert_eq!(batch.npcs.len(), 1, "only the living ped is reported");
                assert_ne!(batch.npcs[0].local_id, dead_local_id);
            }
        }
        assert_eq!(cli.owned_count(), 1);
    }

    fn copy_with_stale_record(stale: bool) -> RemoteNpcCopy {
        let now = Instant::now();
        RemoteNpcCopy {
            net_id: NetEntityId(7),
            owner: PlayerId(2),
            owner_epoch: 1,
            model: 0xA1,
            ped_ptr: 0x1000,
            handle: 0x20,
            vtable: 0x30,
            spawned_at: now,
            ticks_since_spawn: 10,
            interp: NpcInterpBuffer::new([0.0; 3], 0.0, [0.0; 3], now),
            auth_health: 100,
            auth_flags: 0,
            death_applied: false,
            last_engine_health: Some(100.0),
            last_damage_report_at: None,
            stale_local_damage_record: stale,
        }
    }

    #[test]
    fn t021_leftover_damage_state_does_not_credit_a_later_drop_to_the_local_player() {
        let mut copy = copy_with_stale_record(false);

        // 1. The local player shoots the copy: the flag and the record both name them.
        let shot = RemoteNpcHitEvidence {
            record_names_local: true,
            flag_names_local: Some(true),
        };
        assert!(copy.local_player_caused_drop(shot, false));
        // The drop is settled. The flag is cleared, the record still names the local player.
        copy.settle_health_drop(true);

        // 2. Something else lowers the copy's health and writes no new record (for example fire).
        //    The cleared flag says "no", and the leftover record must not count on its own.
        let leftover = RemoteNpcHitEvidence {
            record_names_local: true,
            flag_names_local: Some(false),
        };
        assert!(
            !copy.local_player_caused_drop(leftover, true),
            "a leftover record must not credit a later drop to the local player"
        );
        copy.settle_health_drop(true);

        // 3. The local player shoots again: the fresh flag credits them again.
        assert!(copy.local_player_caused_drop(shot, true));
        copy.settle_health_drop(true);

        // 4. A car driven by someone else hits the copy: the record now names the car.
        let other = RemoteNpcHitEvidence {
            record_names_local: false,
            flag_names_local: Some(false),
        };
        assert!(!copy.local_player_caused_drop(other, true));
        copy.settle_health_drop(false);
        assert!(!copy.stale_local_damage_record);
    }

    #[test]
    fn t021_hit_attribution_falls_back_to_the_record_until_the_flag_is_proven() {
        // The flag check could not run: the record is the only evidence, leftover or not.
        let no_flag = RemoteNpcHitEvidence {
            record_names_local: true,
            flag_names_local: None,
        };
        assert!(copy_with_stale_record(false).local_player_caused_drop(no_flag, false));
        assert!(copy_with_stale_record(true).local_player_caused_drop(no_flag, true));

        // The flag has never said "yes" this session, so its "no" proves nothing yet: a second
        // shot by the local player must still count.
        let unproven_no = RemoteNpcHitEvidence {
            record_names_local: true,
            flag_names_local: Some(false),
        };
        assert!(copy_with_stale_record(true).local_player_caused_drop(unproven_no, false));
        // A fresh record counts even once the flag is proven.
        assert!(copy_with_stale_record(false).local_player_caused_drop(unproven_no, true));

        // Nothing names the local player: never credited.
        let nobody = RemoteNpcHitEvidence {
            record_names_local: false,
            flag_names_local: None,
        };
        assert!(!copy_with_stale_record(false).local_player_caused_drop(nobody, false));

        // The session-wide "proven" mark is kept by the client and reset with it.
        let mut cli = SharedNpcClient::new();
        assert!(!cli.hit_flag_proven());
        cli.note_hit_flag_proven();
        assert!(cli.hit_flag_proven());
        let _ = cli.clear();
        assert!(!cli.hit_flag_proven());
    }
}

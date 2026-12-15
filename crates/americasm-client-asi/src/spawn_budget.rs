//! Client Spawn-Rate Throttle & 30 s MetaPed Appearance LRU (`spawn_budget.rs`).
//!
//! Prevents frame-time hitching on dense 256–512 player servers when entering crowded districts or
//! oscillating across scope boundaries:
//! - [`SpawnBudgetScheduler`] strictly caps engine creation work to **at most 2 peds/tick and
//!   2 vehicles/tick**, always prioritizing `same_vehicle > combat_relevant > nearest distance`.
//! - [`MetaPedAppearanceLru`] caches streamed MetaPed appearance recipes for **30 seconds** so a
//!   peer stepping briefly out of scope and back in reuses their verified look without re-running
//!   full wardrobe streaming, and clears cleanly on detach or server switch.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

/// Hard per-tick ped spawn budget (`2 peds/tick`) preventing main-thread creation hitches.
pub const MAX_PED_SPAWNS_PER_TICK: usize = 2;

/// Hard per-tick vehicle spawn budget (`2 vehicles/tick`) preventing main-thread creation hitches.
pub const MAX_VEH_SPAWNS_PER_TICK: usize = 2;

/// Hard upper bound on queued pending spawn requests per kind.
pub const MAX_QUEUED_SPAWN_REQUESTS: usize = 512;

/// Time-to-live (`30 s`) for cached MetaPed appearance recipes across scope-edge exits/re-entries.
pub const METAPED_APPEARANCE_TTL: Duration = Duration::from_secs(30);

/// Default bounded capacity of [`MetaPedAppearanceLru`].
pub const DEFAULT_METAPED_LRU_CAPACITY: usize = 256;

/// Entity kind governed by [`SpawnBudgetScheduler`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum SpawnKind {
    Ped,
    Vehicle,
}

/// Pending entity spawn request with priority metadata.
#[derive(Copy, Clone, Debug)]
pub struct SpawnRequest {
    pub net_id: u32,
    pub kind: SpawnKind,
    pub same_vehicle: bool,
    pub combat_relevant: bool,
    pub distance_m: f32,
    pub enqueued_at: Instant,
}

impl SpawnRequest {
    fn sanitized_dist_mm(&self) -> u64 {
        if self.distance_m.is_finite() && self.distance_m >= 0.0 {
            (self.distance_m * 1000.0).min(u64::MAX as f32) as u64
        } else {
            u64::MAX
        }
    }

    fn cmp_priority(&self, other: &Self) -> Ordering {
        // Higher priority comes first:
        // 1. same_vehicle == true
        // 2. combat_relevant == true
        // 3. smaller distance_m
        // 4. lower net_id deterministic tie-break
        other
            .same_vehicle
            .cmp(&self.same_vehicle)
            .then_with(|| other.combat_relevant.cmp(&self.combat_relevant))
            .then_with(|| self.sanitized_dist_mm().cmp(&other.sanitized_dist_mm()))
            .then_with(|| self.net_id.cmp(&other.net_id))
    }
}

/// Entities authorized to spawn on the current script tick.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TickSpawnBatch {
    pub peds: Vec<u32>,
    pub vehicles: Vec<u32>,
    pub deferred_peds: usize,
    pub deferred_vehicles: usize,
}

/// Anti-hitch per-tick client spawn scheduler (**max 2 peds/tick + max 2 vehicles/tick**).
#[derive(Clone, Debug, Default)]
pub struct SpawnBudgetScheduler {
    pending_peds: HashMap<u32, SpawnRequest>,
    pending_vehs: HashMap<u32, SpawnRequest>,
    total_dispatched_peds: u64,
    total_dispatched_vehs: u64,
}

impl SpawnBudgetScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueues or refreshes a spawn request. Duplicate `(kind, net_id)` entries are updated in
    /// place; if the queue is at `MAX_QUEUED_SPAWN_REQUESTS`, drops the lowest-priority entry when
    /// the incoming request outranks it.
    pub fn enqueue(&mut self, req: SpawnRequest) {
        let map = match req.kind {
            SpawnKind::Ped => &mut self.pending_peds,
            SpawnKind::Vehicle => &mut self.pending_vehs,
        };
        if let Some(existing) = map.get_mut(&req.net_id) {
            if req.cmp_priority(existing) == Ordering::Less {
                *existing = req;
            } else {
                existing.distance_m = req.distance_m;
                existing.same_vehicle |= req.same_vehicle;
                existing.combat_relevant |= req.combat_relevant;
            }
            return;
        }
        if map.len() >= MAX_QUEUED_SPAWN_REQUESTS {
            if let Some((&worst_id, worst_req)) =
                map.iter().max_by(|(_, a), (_, b)| a.cmp_priority(b))
                && req.cmp_priority(worst_req) == Ordering::Less
            {
                map.remove(&worst_id);
            } else {
                return;
            }
        }
        map.insert(req.net_id, req);
    }

    /// Cancels a queued spawn request (e.g. entity left scope before spawning).
    pub fn cancel(&mut self, kind: SpawnKind, net_id: u32) -> bool {
        match kind {
            SpawnKind::Ped => self.pending_peds.remove(&net_id).is_some(),
            SpawnKind::Vehicle => self.pending_vehs.remove(&net_id).is_some(),
        }
    }

    /// Drains at most [`MAX_PED_SPAWNS_PER_TICK`] (`2`) peds ordered by
    /// `same_vehicle > combat_relevant > nearest distance`.
    pub fn drain_peds_tick(&mut self) -> Vec<u32> {
        let peds = drain_top_k(&mut self.pending_peds, MAX_PED_SPAWNS_PER_TICK);
        self.total_dispatched_peds = self.total_dispatched_peds.saturating_add(peds.len() as u64);
        peds
    }

    /// Drains at most [`MAX_VEH_SPAWNS_PER_TICK`] (`2`) vehicles ordered by
    /// `same_vehicle > combat_relevant > nearest distance`.
    pub fn drain_vehicles_tick(&mut self) -> Vec<u32> {
        let vehicles = drain_top_k(&mut self.pending_vehs, MAX_VEH_SPAWNS_PER_TICK);
        self.total_dispatched_vehs = self
            .total_dispatched_vehs
            .saturating_add(vehicles.len() as u64);
        vehicles
    }

    /// Drains at most [`MAX_PED_SPAWNS_PER_TICK`] (`2`) peds and [`MAX_VEH_SPAWNS_PER_TICK`]
    /// (`2`) vehicles ordered by `same_vehicle > combat_relevant > nearest distance`.
    pub fn drain_tick(&mut self) -> TickSpawnBatch {
        let peds = self.drain_peds_tick();
        let vehicles = self.drain_vehicles_tick();
        TickSpawnBatch {
            peds,
            vehicles,
            deferred_peds: self.pending_peds.len(),
            deferred_vehicles: self.pending_vehs.len(),
        }
    }

    /// Pending request counts `(peds, vehicles)`.
    pub fn pending_counts(&self) -> (usize, usize) {
        (self.pending_peds.len(), self.pending_vehs.len())
    }

    /// Cumulative dispatched totals `(peds, vehicles)`.
    pub fn dispatched_totals(&self) -> (u64, u64) {
        (self.total_dispatched_peds, self.total_dispatched_vehs)
    }

    /// Clears all pending requests on detach or server switch.
    pub fn clear(&mut self) {
        self.pending_peds.clear();
        self.pending_vehs.clear();
    }
}

fn drain_top_k(map: &mut HashMap<u32, SpawnRequest>, limit: usize) -> Vec<u32> {
    if map.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut ranked: Vec<SpawnRequest> = map.values().copied().collect();
    ranked.sort_by(SpawnRequest::cmp_priority);
    let mut chosen = Vec::with_capacity(limit.min(ranked.len()));
    for req in ranked.into_iter().take(limit) {
        map.remove(&req.net_id);
        chosen.push(req.net_id);
    }
    chosen
}

/// Cached MetaPed appearance recipe retained across brief scope exits (`<= 30 s`).
#[derive(Clone, Debug, PartialEq)]
pub struct CachedMetaPedAppearance {
    pub model_hash: u64,
    pub wardrobe_hashes: Vec<u32>,
    pub body_kind: u8,
    pub face_sliders: [f32; 8],
}

#[derive(Clone, Debug)]
struct MetaPedLruEntry {
    appearance: CachedMetaPedAppearance,
    stored_at: Instant,
    last_touch_seq: u64,
}

/// Diagnostic metrics for [`MetaPedAppearanceLru`].
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct MetaPedLruStats {
    pub entries: usize,
    pub hits: u64,
    pub misses: u64,
    pub expirations: u64,
    pub lru_evictions: u64,
}

/// Bounded 30-second MetaPed appearance LRU cache eliminating scope-edge wardrobe re-streaming
/// hitches on dense servers.
#[derive(Clone, Debug)]
pub struct MetaPedAppearanceLru {
    capacity: usize,
    ttl: Duration,
    next_seq: u64,
    entries: BTreeMap<u32, MetaPedLruEntry>,
    hits: u64,
    misses: u64,
    expirations: u64,
    lru_evictions: u64,
}

impl Default for MetaPedAppearanceLru {
    fn default() -> Self {
        Self::with_capacity_and_ttl(DEFAULT_METAPED_LRU_CAPACITY, METAPED_APPEARANCE_TTL)
    }
}

impl MetaPedAppearanceLru {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity_and_ttl(capacity: usize, ttl: Duration) -> Self {
        Self {
            capacity: capacity.max(1),
            ttl,
            next_seq: 1,
            entries: BTreeMap::new(),
            hits: 0,
            misses: 0,
            expirations: 0,
            lru_evictions: 0,
        }
    }

    /// Inserts or refreshes a peer's MetaPed appearance recipe, evicting expired entries first
    /// and the least-recently-used entry if still at capacity.
    pub fn put(&mut self, peer_id: u32, appearance: CachedMetaPedAppearance, now: Instant) {
        self.purge_expired(now);
        if !self.entries.contains_key(&peer_id)
            && self.entries.len() >= self.capacity
            && let Some(victim_id) = self
                .entries
                .iter()
                .min_by_key(|(id, e)| (e.last_touch_seq, *id))
                .map(|(&id, _)| id)
        {
            self.entries.remove(&victim_id);
            self.lru_evictions = self.lru_evictions.saturating_add(1);
        }
        let seq = self.alloc_seq();
        self.entries.insert(
            peer_id,
            MetaPedLruEntry {
                appearance,
                stored_at: now,
                last_touch_seq: seq,
            },
        );
    }

    /// Looks up `peer_id`'s cached appearance if still within the 30-second TTL, refreshing its
    /// LRU touch order on hit.
    pub fn get(&mut self, peer_id: u32, now: Instant) -> Option<&CachedMetaPedAppearance> {
        let expired = self
            .entries
            .get(&peer_id)
            .is_some_and(|e| now.saturating_duration_since(e.stored_at) >= self.ttl);
        if expired {
            self.entries.remove(&peer_id);
            self.expirations = self.expirations.saturating_add(1);
            self.misses = self.misses.saturating_add(1);
            return None;
        }
        if !self.entries.contains_key(&peer_id) {
            self.misses = self.misses.saturating_add(1);
            return None;
        }
        let seq = self.alloc_seq();
        self.hits = self.hits.saturating_add(1);
        let entry = self.entries.get_mut(&peer_id)?;
        entry.last_touch_seq = seq;
        Some(&entry.appearance)
    }

    /// Purges all entries whose age is `>= ttl`, returning the count removed.
    pub fn purge_expired(&mut self, now: Instant) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, e| now.saturating_duration_since(e.stored_at) < self.ttl);
        let removed = before.saturating_sub(self.entries.len());
        self.expirations = self.expirations.saturating_add(removed as u64);
        removed
    }

    /// Clears all cached appearances during detach or server switch.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn stats(&self) -> MetaPedLruStats {
        MetaPedLruStats {
            entries: self.entries.len(),
            hits: self.hits,
            misses: self.misses,
            expirations: self.expirations,
            lru_evictions: self.lru_evictions,
        }
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        seq
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_budget_caps_at_2_peds_and_2_vehicles_per_tick_with_priority_order() {
        let mut sched = SpawnBudgetScheduler::new();
        let now = Instant::now();

        // Enqueue 6 peds with varying priority flags & distances.
        for (id, same_veh, combat, dist) in [
            (10, false, false, 150.0),
            (11, false, false, 12.0),
            (12, false, true, 90.0),
            (13, true, false, 200.0),
            (14, false, true, 25.0),
            (15, false, false, 40.0),
        ] {
            sched.enqueue(SpawnRequest {
                net_id: id,
                kind: SpawnKind::Ped,
                same_vehicle: same_veh,
                combat_relevant: combat,
                distance_m: dist,
                enqueued_at: now,
            });
        }
        // Enqueue 5 vehicles.
        for (id, same_veh, dist) in [
            (100, false, 80.0),
            (101, true, 5.0),
            (102, false, 15.0),
            (103, false, 45.0),
            (104, false, 120.0),
        ] {
            sched.enqueue(SpawnRequest {
                net_id: id,
                kind: SpawnKind::Vehicle,
                same_vehicle: same_veh,
                combat_relevant: false,
                distance_m: dist,
                enqueued_at: now,
            });
        }

        // Tick 1: max 2 peds (same_vehicle=13, nearest combat=14) & max 2 vehs (same_vehicle=101, nearest=102).
        let b1 = sched.drain_tick();
        assert_eq!(b1.peds, vec![13, 14]);
        assert_eq!(b1.vehicles, vec![101, 102]);
        assert_eq!(b1.deferred_peds, 4);
        assert_eq!(b1.deferred_vehicles, 3);

        // Tick 2: next combat (12) + nearest normal (11); next nearest vehs (103, 100).
        let b2 = sched.drain_tick();
        assert_eq!(b2.peds, vec![12, 11]);
        assert_eq!(b2.vehicles, vec![103, 100]);

        // Tick 3: remaining 2 peds (15, 10) + remaining 1 vehicle (104).
        let b3 = sched.drain_tick();
        assert_eq!(b3.peds, vec![15, 10]);
        assert_eq!(b3.vehicles, vec![104]);
        assert_eq!(sched.pending_counts(), (0, 0));
        assert_eq!(sched.dispatched_totals(), (6, 5));
    }

    #[test]
    fn metaped_appearance_lru_reuses_within_30s_expires_after_30s_and_evicts_lru() {
        let t0 = Instant::now();
        let mut lru = MetaPedAppearanceLru::with_capacity_and_ttl(2, METAPED_APPEARANCE_TTL);
        let mk = |m: u64| CachedMetaPedAppearance {
            model_hash: m,
            wardrobe_hashes: vec![0x1111, 0x2222],
            body_kind: 2,
            face_sliders: [0.0; 8],
        };

        lru.put(1, mk(100), t0);
        lru.put(2, mk(200), t0 + Duration::from_secs(1));
        // Scope-edge re-entry hit for peer 1 at t+10s refreshes its LRU order ahead of peer 2.
        assert_eq!(
            lru.get(1, t0 + Duration::from_secs(10)).map(|a| a.model_hash),
            Some(100)
        );

        // Inserting peer 3 at capacity=2 evicts peer 2 (oldest touched), keeping peer 1.
        lru.put(3, mk(300), t0 + Duration::from_secs(12));
        assert_eq!(lru.stats().lru_evictions, 1);
        assert!(lru.get(2, t0 + Duration::from_secs(13)).is_none());
        assert_eq!(
            lru.get(1, t0 + Duration::from_secs(29)).map(|a| a.model_hash),
            Some(100)
        );

        // At t+30s, peer 1's entry expires cleanly!
        assert!(lru.get(1, t0 + Duration::from_secs(30)).is_none());
        assert!(lru.stats().expirations >= 1);

        // Clean teardown on detach / server switch.
        lru.clear();
        assert!(lru.is_empty());
    }
}

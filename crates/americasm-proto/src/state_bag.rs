//! resource-based replicated State Bags (`Global`, `Player(id)`, `Entity(id)`).
//!
//! Server maintains canonical revisions and enforces owner/admin write authorization;
//! clients apply updates monotonically by revision and query bags locally in O(log N).

use std::collections::BTreeMap;
use std::ops::RangeBounds;
use std::sync::atomic::{AtomicU64, Ordering};

use thiserror::Error;

use crate::types::{NetEntityId, PlayerId};

/// Maximum UTF-8 byte length of a State Bag key.
pub const MAX_BAG_KEY_LEN: usize = 128;

/// Maximum UTF-8 byte length of a `BagValue::Str`.
pub const MAX_BAG_STR_LEN: usize = 256;

/// Maximum byte length of a `BagValue::Bytes` payload.
pub const MAX_BAG_BYTES_LEN: usize = 512;

/// Maximum server-authoritative keys stored in a [`StateBagStore`] (dedicated pool never starved
/// by untrusted client writes).
pub const MAX_STATE_BAG_ENTRIES: usize = 4096;

/// Default maximum client-written replicated State Bag keys per connected player.
pub const MAX_CLIENT_KEYS_PER_PLAYER: usize = 32;

/// Default maximum serialized byte size of a single client-written State Bag value.
pub const MAX_CLIENT_BAG_VALUE_BYTES: usize = 256;

/// Global cap on total client-written State Bag entries across all connected players.
pub const MAX_CLIENT_STATE_BAG_ENTRIES: usize = 1024;

/// Errors returned by quota-enforced client State Bag writes.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Error)]
pub enum StateBagError {
    #[error("state bag key is empty or exceeds {limit} bytes")]
    InvalidKey { limit: usize },
    #[error("state bag value exceeds {limit_bytes} bytes or contains non-finite float")]
    ValueTooLarge { limit_bytes: usize },
    #[error("player {owner:?} exceeded client state bag quota ({limit} keys)")]
    QuotaExceeded { owner: PlayerId, limit: usize },
    #[error("global client state bag pool is full ({limit} keys)")]
    GlobalClientPoolFull { limit: usize },
}

/// Entity or scope owning a State Bag key-value pair.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum BagTarget {
    Global,
    Player(PlayerId),
    Entity(NetEntityId),
}

/// Typed value stored inside a State Bag.
#[derive(Clone, Debug, PartialEq)]
pub enum BagValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
}

/// Single replicated (or local-only) State Bag mutation.
#[derive(Clone, Debug, PartialEq)]
pub struct StateBagDelta {
    pub target: BagTarget,
    pub key: String,
    pub value: BagValue,
    pub revision: u64,
    pub replicated: bool,
}

#[derive(Clone, Debug)]
struct StoredEntry {
    value: BagValue,
    revision: u64,
    replicated: bool,
    /// `Some(pid)` when created/owned by an unprivileged client write; `None` for
    /// server-authoritative keys (which draw from the dedicated server pool).
    client_owner: Option<PlayerId>,
}

/// Maximum delete tombstones retained to block stale packet resurrection.
const MAX_TOMBSTONES: usize = MAX_STATE_BAG_ENTRIES;

/// Process-wide source of [`StateBagStore::mutation_epoch`] values. Shared across instances so
/// two different stores (e.g. before and after a reconnect) never report the same epoch for
/// different contents.
static NEXT_MUTATION_EPOCH: AtomicU64 = AtomicU64::new(1);

/// Canonical key-value State Bag store shared by both `americasm-server` and `ClientTransport`.
///
/// Indexed by `BagTarget -> (key -> StoredEntry)` so `&str` reads allocate zero heap memory
/// and per-player / per-entity teardown is O(log N) instead of a full-table scan.
///
/// Server-authoritative entries draw from a dedicated [`MAX_STATE_BAG_ENTRIES`] pool isolated
/// from untrusted client-written keys ([`MAX_CLIENT_KEYS_PER_PLAYER`] per player /
/// [`MAX_CLIENT_STATE_BAG_ENTRIES`] global) so a client can never starve server bags.
#[derive(Clone, Debug)]
pub struct StateBagStore {
    next_revision: u64,
    total_entries: usize,
    total_server_entries: usize,
    total_client_entries: usize,
    server_cap: usize,
    client_cap: usize,
    client_entry_counts: BTreeMap<PlayerId, usize>,
    entries: BTreeMap<BagTarget, BTreeMap<String, StoredEntry>>,
    tombstones: BTreeMap<(BagTarget, String), u64>,
    /// Changes on every mutation (`0` = never mutated). See [`Self::mutation_epoch`].
    mutation_epoch: u64,
}

impl Default for StateBagStore {
    fn default() -> Self {
        Self::new()
    }
}

impl StateBagStore {
    pub fn new() -> Self {
        Self::with_caps(MAX_STATE_BAG_ENTRIES, MAX_CLIENT_STATE_BAG_ENTRIES)
    }

    /// Creates a store with explicit server-authoritative and global client entry caps
    /// (floored at [`MAX_STATE_BAG_ENTRIES`] and [`MAX_CLIENT_STATE_BAG_ENTRIES`]).
    pub fn with_caps(server_cap: usize, client_cap: usize) -> Self {
        Self {
            next_revision: 1,
            total_entries: 0,
            total_server_entries: 0,
            total_client_entries: 0,
            server_cap: server_cap.max(MAX_STATE_BAG_ENTRIES),
            client_cap: client_cap.max(MAX_CLIENT_STATE_BAG_ENTRIES),
            client_entry_counts: BTreeMap::new(),
            entries: BTreeMap::new(),
            tombstones: BTreeMap::new(),
            mutation_epoch: 0,
        }
    }

    /// Creates a store scaled dynamically for `max_players` (`server_cap = (max_players * 32).max(4096)`,
    /// `client_cap = (max_players * 16).max(1024)`).
    pub fn for_max_players(max_players: usize) -> Self {
        let server_cap = max_players.saturating_mul(32).max(MAX_STATE_BAG_ENTRIES);
        let client_cap = max_players
            .saturating_mul(16)
            .max(MAX_CLIENT_STATE_BAG_ENTRIES);
        Self::with_caps(server_cap, client_cap)
    }

    /// Updates the store's server-authoritative and global client caps (floored at defaults).
    pub fn set_caps(&mut self, server_cap: usize, client_cap: usize) {
        self.server_cap = server_cap.max(MAX_STATE_BAG_ENTRIES);
        self.client_cap = client_cap.max(MAX_CLIENT_STATE_BAG_ENTRIES);
    }

    /// Returns the configured server-authoritative entry capacity.
    #[inline]
    pub fn server_cap(&self) -> usize {
        self.server_cap
    }

    /// Returns the configured global client entry capacity.
    #[inline]
    pub fn client_cap(&self) -> usize {
        self.client_cap
    }

    /// Opaque value that changes whenever this store is mutated, and is never shared by two
    /// stores with different contents. Readers that derive caches from the store every frame
    /// can skip the rebuild while it is unchanged.
    #[inline]
    pub fn mutation_epoch(&self) -> u64 {
        self.mutation_epoch
    }

    #[inline]
    fn touch(&mut self) {
        self.mutation_epoch = NEXT_MUTATION_EPOCH.fetch_add(1, Ordering::Relaxed);
    }

    /// Borrowing iterator over the entries whose target lies in `targets`, in target and key
    /// order: `(target, key, value, revision, replicated)`. Allocates nothing.
    fn entries_in<'a>(
        &'a self,
        targets: impl RangeBounds<BagTarget> + 'a,
    ) -> impl Iterator<Item = (BagTarget, &'a str, &'a BagValue, u64, bool)> + 'a {
        self.entries.range(targets).flat_map(|(&target, bag)| {
            bag.iter()
                .map(move |(k, e)| (target, k.as_str(), &e.value, e.revision, e.replicated))
        })
    }

    /// Every entry (replicated or not) of `target` as `(key, value)`. Allocates nothing.
    pub fn target_entries(&self, target: BagTarget) -> impl Iterator<Item = (&str, &BagValue)> {
        self.entries_in(target..=target).map(|(_, k, v, _, _)| (k, v))
    }

    /// Every entry as `(target, key, value, revision, replicated)`, in the same order as
    /// [`Self::all_entries_snapshot`], without cloning keys or values.
    pub fn iter_entries(
        &self,
    ) -> impl Iterator<Item = (BagTarget, &str, &BagValue, u64, bool)> {
        self.entries_in(..)
    }

    /// Replicated `BagTarget::Entity` entries named `key` as `(entity, value, revision)`, in
    /// entity order. Skips global and player bags entirely and allocates nothing.
    pub fn replicated_entity_values<'a>(
        &'a self,
        key: &'a str,
    ) -> impl Iterator<Item = (NetEntityId, &'a BagValue, u64)> + 'a {
        self.entries_in(BagTarget::Entity(NetEntityId(0))..)
            .filter_map(move |(target, k, v, rev, replicated)| match target {
                BagTarget::Entity(id) if replicated && k == key => Some((id, v, rev)),
                _ => None,
            })
    }

    /// Number of replicated entries. Allocates nothing.
    pub fn replicated_len(&self) -> usize {
        self.entries_in(..).filter(|e| e.4).count()
    }

    pub fn clear(&mut self) {
        self.touch();
        self.entries.clear();
        self.tombstones.clear();
        self.client_entry_counts.clear();
        self.total_entries = 0;
        self.total_server_entries = 0;
        self.total_client_entries = 0;
        self.next_revision = 1;
    }

    fn decrement_owner_counters(&mut self, owner: Option<PlayerId>) {
        match owner {
            Some(pid) => {
                self.total_client_entries = self.total_client_entries.saturating_sub(1);
                if let Some(count) = self.client_entry_counts.get_mut(&pid) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        self.client_entry_counts.remove(&pid);
                    }
                }
            }
            None => {
                self.total_server_entries = self.total_server_entries.saturating_sub(1);
            }
        }
    }

    fn increment_owner_counters(&mut self, owner: Option<PlayerId>) {
        match owner {
            Some(pid) => {
                self.total_client_entries = self.total_client_entries.saturating_add(1);
                *self.client_entry_counts.entry(pid).or_insert(0) += 1;
            }
            None => {
                self.total_server_entries = self.total_server_entries.saturating_add(1);
            }
        }
    }

    /// Number of client-owned State Bag keys currently held by `owner`.
    pub fn client_key_count(&self, owner: PlayerId) -> usize {
        self.client_entry_counts.get(&owner).copied().unwrap_or(0)
    }

    fn record_tombstone(&mut self, target: BagTarget, key: String, revision: u64) {
        let map_key = (target, key);
        if let Some(prev) = self.tombstones.get_mut(&map_key) {
            if revision > *prev {
                *prev = revision;
            }
            return;
        }
        let tombstone_cap = self.server_cap.max(MAX_TOMBSTONES);
        if self.tombstones.len() >= tombstone_cap
            && let Some(oldest_key) = self
                .tombstones
                .iter()
                .min_by_key(|&(_, &rev)| rev)
                .map(|(k, _)| k.clone())
        {
            self.tombstones.remove(&oldest_key);
        }
        self.tombstones.insert(map_key, revision);
    }

    pub fn len(&self) -> usize {
        self.total_entries
    }

    pub fn is_empty(&self) -> bool {
        self.total_entries == 0
    }

    /// Reads the current value for `(target, key)`, if present and non-null. Zero allocations.
    #[inline]
    pub fn get(&self, target: BagTarget, key: &str) -> Option<&BagValue> {
        let entry = self.entries.get(&target)?.get(key)?;
        if matches!(entry.value, BagValue::Null) {
            None
        } else {
            Some(&entry.value)
        }
    }

    /// Reads `(target, key)` only if it is a replicated, non-null entry. Zero allocations.
    #[inline]
    pub fn replicated_value(&self, target: BagTarget, key: &str) -> Option<&BagValue> {
        let entry = self.entries.get(&target)?.get(key)?;
        (entry.replicated && !matches!(entry.value, BagValue::Null)).then_some(&entry.value)
    }

    /// Reads `(value, revision)` for `(target, key)`. Zero allocations.
    #[inline]
    pub fn get_with_revision(&self, target: BagTarget, key: &str) -> Option<(&BagValue, u64)> {
        let entry = self.entries.get(&target)?.get(key)?;
        Some((&entry.value, entry.revision))
    }

    /// Server-authoritative mutation that skips unchanged writes (byte/value-equality dedup).
    ///
    /// Returns `None` when `(target, key)` already holds the exact same `(value, replicated)`
    /// state (or is already absent for `BagValue::Null`), eliminating redundant revisions and
    /// network broadcasts.
    pub fn apply_authoritative_if_changed(
        &mut self,
        target: BagTarget,
        key: impl Into<String>,
        value: BagValue,
        replicated: bool,
    ) -> Option<StateBagDelta> {
        let key = key.into();
        let replicated = replicated && Self::may_replicate(target, &key);
        if matches!(value, BagValue::Null) {
            let exists = self
                .entries
                .get(&target)
                .is_some_and(|bag| bag.contains_key(key.as_str()));
            if !exists {
                return None;
            }
        } else if let Some(existing) = self
            .entries
            .get(&target)
            .and_then(|bag| bag.get(key.as_str()))
            && existing.value == value
            && existing.replicated == replicated
        {
            return None;
        }
        self.try_apply_authoritative(target, key, value, replicated)
    }

    /// Capacity-checked server-authoritative mutation that skips unchanged writes.
    ///
    /// Draws from the dedicated server-authoritative pool ([`MAX_STATE_BAG_ENTRIES`]) and is
    /// never starved by untrusted client-owned keys.
    pub fn try_apply_authoritative_if_changed(
        &mut self,
        target: BagTarget,
        key: impl Into<String>,
        value: BagValue,
        replicated: bool,
    ) -> Option<StateBagDelta> {
        self.apply_authoritative_if_changed(target, key, value, replicated)
    }

    /// Capacity-checked server-authoritative mutation.
    ///
    /// Returns `None` without advancing the revision counter or emitting a delta when
    /// server-authoritative entries reach [`MAX_STATE_BAG_ENTRIES`] and `(target, key)` is not
    /// already a server-authoritative key, eliminating server/client cap desync while ensuring
    /// client-owned keys can never block server writes.
    pub fn try_apply_authoritative(
        &mut self,
        target: BagTarget,
        key: impl Into<String>,
        value: BagValue,
        replicated: bool,
    ) -> Option<StateBagDelta> {
        let key = key.into();
        if !matches!(value, BagValue::Null) {
            let is_existing_server_key = self
                .entries
                .get(&target)
                .and_then(|bag| bag.get(key.as_str()))
                .is_some_and(|e| e.client_owner.is_none());
            if !is_existing_server_key && self.total_server_entries >= self.server_cap {
                return None;
            }
        }
        Some(self.apply_authoritative(target, key, value, replicated))
    }

    // The durable owner is an account identifier used by server-side lock checks.
    // Keep it local across restores, scripted changes and deletions as well as spawns.
    fn may_replicate(target: BagTarget, key: &str) -> bool {
        !matches!(target, BagTarget::Entity(_)) || key != "veh:owner_identity"
    }

    /// Server-authoritative mutation: assigns the next canonical monotonic revision,
    /// updates storage, and returns the resulting [`StateBagDelta`] ready for replication.
    pub fn apply_authoritative(
        &mut self,
        target: BagTarget,
        key: impl Into<String>,
        value: BagValue,
        replicated: bool,
    ) -> StateBagDelta {
        self.touch();
        let key = key.into();
        let replicated = replicated && Self::may_replicate(target, &key);
        let revision = self.next_revision;
        self.next_revision = self.next_revision.wrapping_add(1).max(1);

        if matches!(value, BagValue::Null) {
            let mut removed_owner = None;
            let mut was_removed = false;
            if let Some(bag) = self.entries.get_mut(&target) {
                if let Some(old) = bag.remove(key.as_str()) {
                    removed_owner = old.client_owner;
                    was_removed = true;
                    self.total_entries = self.total_entries.saturating_sub(1);
                }
                if bag.is_empty() {
                    self.entries.remove(&target);
                }
            }
            if was_removed {
                self.decrement_owner_counters(removed_owner);
            }
            self.record_tombstone(target, key.clone(), revision);
        } else {
            let existing_owner = self
                .entries
                .get(&target)
                .and_then(|bag| bag.get(key.as_str()))
                .map(|e| e.client_owner);
            let can_write = matches!(existing_owner, Some(None))
                || self.total_server_entries < self.server_cap;
            if can_write {
                self.tombstones.remove(&(target, key.clone()));
                if let Some(prev_owner) = existing_owner {
                    if let Some(prev_pid) = prev_owner {
                        // Promote client-owned key to server-authoritative pool.
                        self.decrement_owner_counters(Some(prev_pid));
                        self.increment_owner_counters(None);
                    }
                    if let Some(existing) = self
                        .entries
                        .get_mut(&target)
                        .and_then(|bag| bag.get_mut(key.as_str()))
                    {
                        existing.value = value.clone();
                        existing.revision = revision;
                        existing.replicated = replicated;
                        existing.client_owner = None;
                    }
                } else {
                    self.entries.entry(target).or_default().insert(
                        key.clone(),
                        StoredEntry {
                            value: value.clone(),
                            revision,
                            replicated,
                            client_owner: None,
                        },
                    );
                    self.total_entries += 1;
                    self.increment_owner_counters(None);
                }
            }
        }

        StateBagDelta {
            target,
            key,
            value,
            revision,
            replicated,
        }
    }

    /// Quota-enforced client-initiated replicated State Bag mutation.
    ///
    /// Enforces key length (`<= MAX_BAG_KEY_LEN`), value byte length (`<= max_value_bytes`),
    /// per-player key count (`<= max_per_player`), and the global client pool
    /// ([`MAX_CLIENT_STATE_BAG_ENTRIES`]), ensuring untrusted client writes can never starve
    /// server-authoritative State Bags.
    pub fn apply_client_write_with_quota(
        &mut self,
        owner: PlayerId,
        target: BagTarget,
        key: String,
        value: BagValue,
        max_per_player: usize,
        max_value_bytes: usize,
    ) -> Result<Option<StateBagDelta>, StateBagError> {
        if key.is_empty() || key.len() > MAX_BAG_KEY_LEN {
            return Err(StateBagError::InvalidKey {
                limit: MAX_BAG_KEY_LEN,
            });
        }
        let val_bytes = match &value {
            BagValue::Null => 0,
            BagValue::Bool(_) => 1,
            BagValue::Int(_) => 8,
            BagValue::Float(f) => {
                if !f.is_finite() {
                    return Err(StateBagError::ValueTooLarge {
                        limit_bytes: max_value_bytes,
                    });
                }
                8
            }
            BagValue::Str(s) => s.len(),
            BagValue::Bytes(b) => b.len(),
        };
        if val_bytes > max_value_bytes {
            return Err(StateBagError::ValueTooLarge {
                limit_bytes: max_value_bytes,
            });
        }

        if matches!(value, BagValue::Null) {
            let mut removed_owner = None;
            let mut was_removed = false;
            if let Some(bag) = self.entries.get_mut(&target) {
                if let Some(old) = bag.remove(key.as_str()) {
                    removed_owner = old.client_owner;
                    was_removed = true;
                    self.total_entries = self.total_entries.saturating_sub(1);
                }
                if bag.is_empty() {
                    self.entries.remove(&target);
                }
            }
            if !was_removed {
                return Ok(None);
            }
            self.touch();
            self.decrement_owner_counters(removed_owner);
            let revision = self.next_revision;
            self.next_revision = self.next_revision.wrapping_add(1).max(1);
            self.record_tombstone(target, key.clone(), revision);
            return Ok(Some(StateBagDelta {
                target,
                key,
                value: BagValue::Null,
                revision,
                replicated: true,
            }));
        }

        let existing_info = self
            .entries
            .get(&target)
            .and_then(|bag| bag.get(key.as_str()))
            .map(|e| (e.client_owner, e.value == value && e.replicated));

        if let Some((prev_owner, unchanged)) = existing_info {
            if unchanged && prev_owner == Some(owner) {
                return Ok(None);
            }
            let needs_new_player_slot = prev_owner != Some(owner);
            let needs_new_global_slot = prev_owner.is_none();
            if needs_new_player_slot && self.client_key_count(owner) >= max_per_player {
                return Err(StateBagError::QuotaExceeded {
                    owner,
                    limit: max_per_player,
                });
            }
            if needs_new_global_slot && self.total_client_entries >= self.client_cap {
                return Err(StateBagError::GlobalClientPoolFull {
                    limit: self.client_cap,
                });
            }
            self.touch();
            if prev_owner != Some(owner) {
                self.decrement_owner_counters(prev_owner);
                self.increment_owner_counters(Some(owner));
            }
            let revision = self.next_revision;
            self.next_revision = self.next_revision.wrapping_add(1).max(1);
            if let Some(existing) = self
                .entries
                .get_mut(&target)
                .and_then(|bag| bag.get_mut(key.as_str()))
            {
                existing.value = value.clone();
                existing.revision = revision;
                existing.replicated = true;
                existing.client_owner = Some(owner);
            }
            return Ok(Some(StateBagDelta {
                target,
                key,
                value,
                revision,
                replicated: true,
            }));
        }

        if self.client_key_count(owner) >= max_per_player {
            return Err(StateBagError::QuotaExceeded {
                owner,
                limit: max_per_player,
            });
        }
        if self.total_client_entries >= self.client_cap {
            return Err(StateBagError::GlobalClientPoolFull {
                limit: self.client_cap,
            });
        }

        self.touch();
        let revision = self.next_revision;
        self.next_revision = self.next_revision.wrapping_add(1).max(1);
        self.tombstones.remove(&(target, key.clone()));
        self.entries.entry(target).or_default().insert(
            key.clone(),
            StoredEntry {
                value: value.clone(),
                revision,
                replicated: true,
                client_owner: Some(owner),
            },
        );
        self.total_entries += 1;
        self.increment_owner_counters(Some(owner));
        Ok(Some(StateBagDelta {
            target,
            key,
            value,
            revision,
            replicated: true,
        }))
    }

    /// Removes every client-owned key written by `owner` across all targets (e.g. on disconnect),
    /// returning deletion deltas suitable for replication.
    pub fn remove_client_owned_keys(&mut self, owner: PlayerId) -> Vec<StateBagDelta> {
        let mut to_remove: Vec<(BagTarget, String)> = Vec::new();
        for (&target, bag) in &self.entries {
            for (k, entry) in bag {
                if entry.client_owner == Some(owner) {
                    to_remove.push((target, k.clone()));
                }
            }
        }
        let mut deltas = Vec::with_capacity(to_remove.len());
        for (target, key) in to_remove {
            let removed = if let Some(bag) = self.entries.get_mut(&target) {
                let old = bag.remove(key.as_str());
                if bag.is_empty() {
                    self.entries.remove(&target);
                }
                old
            } else {
                None
            };
            if let Some(old) = removed {
                self.touch();
                self.total_entries = self.total_entries.saturating_sub(1);
                self.decrement_owner_counters(old.client_owner);
                let revision = self.next_revision;
                self.next_revision = self.next_revision.wrapping_add(1).max(1);
                self.record_tombstone(target, key.clone(), revision);
                if old.replicated {
                    deltas.push(StateBagDelta {
                        target,
                        key,
                        value: BagValue::Null,
                        revision,
                        replicated: true,
                    });
                }
            }
        }
        deltas
    }

    /// Gives a replicated, non-null entry the next revision and returns it as a delta, value and
    /// owner unchanged. A client that saw a delete at the old revision accepts it again.
    pub fn restamp(&mut self, target: BagTarget, key: &str) -> Option<StateBagDelta> {
        let revision = self.next_revision;
        let entry = self.entries.get_mut(&target)?.get_mut(key)?;
        if !entry.replicated || matches!(entry.value, BagValue::Null) {
            return None;
        }
        entry.revision = revision;
        let value = entry.value.clone();
        self.next_revision = revision.wrapping_add(1).max(1);
        self.touch();
        Some(StateBagDelta {
            target,
            key: key.to_owned(),
            value,
            revision,
            replicated: true,
        })
    }

    /// Client-side application of a server-stamped delta. Ignores stale revisions and
    /// prevents stale packets from resurrecting keys deleted at a newer revision.
    /// Returns `true` if the delta updated local state.
    pub fn apply_remote(&mut self, delta: &StateBagDelta) -> bool {
        if let Some(existing) = self
            .entries
            .get(&delta.target)
            .and_then(|bag| bag.get(delta.key.as_str()))
            && delta.revision < existing.revision
        {
            return false;
        }
        if let Some(&deleted_rev) = self.tombstones.get(&(delta.target, delta.key.clone()))
            && delta.revision <= deleted_rev
        {
            return false;
        }
        if delta.revision >= self.next_revision {
            self.next_revision = delta.revision.wrapping_add(1).max(1);
        }
        // Conservative: the only `false` returns below leave the entries unchanged.
        self.touch();
        if matches!(delta.value, BagValue::Null) {
            let mut removed_owner = None;
            let mut was_removed = false;
            if let Some(bag) = self.entries.get_mut(&delta.target) {
                if let Some(old) = bag.remove(delta.key.as_str()) {
                    removed_owner = old.client_owner;
                    was_removed = true;
                    self.total_entries = self.total_entries.saturating_sub(1);
                }
                if bag.is_empty() {
                    self.entries.remove(&delta.target);
                }
            }
            if was_removed {
                self.decrement_owner_counters(removed_owner);
            }
            self.record_tombstone(delta.target, delta.key.clone(), delta.revision);
        } else {
            let exists = self
                .entries
                .get(&delta.target)
                .is_some_and(|bag| bag.contains_key(delta.key.as_str()));
            if !exists && self.total_entries >= self.server_cap.saturating_add(self.client_cap) {
                return false;
            }
            self.tombstones.remove(&(delta.target, delta.key.clone()));
            let bag = self.entries.entry(delta.target).or_default();
            if let Some(existing) = bag.get_mut(delta.key.as_str()) {
                existing.value = delta.value.clone();
                existing.revision = delta.revision;
                existing.replicated = delta.replicated;
            } else {
                bag.insert(
                    delta.key.clone(),
                    StoredEntry {
                        value: delta.value.clone(),
                        revision: delta.revision,
                        replicated: delta.replicated,
                        client_owner: None,
                    },
                );
                self.total_entries += 1;
                self.total_server_entries += 1;
            }
        }
        true
    }

    /// Returns all entries (both replicated and server-private) as [`StateBagDelta`]s for
    /// server-side Lua host synchronization.
    pub fn all_entries_snapshot(&self) -> Vec<StateBagDelta> {
        let mut out = Vec::with_capacity(self.total_entries);
        for (&target, bag) in &self.entries {
            for (key, e) in bag {
                out.push(StateBagDelta {
                    target,
                    key: key.clone(),
                    value: e.value.clone(),
                    revision: e.revision,
                    replicated: e.replicated,
                });
            }
        }
        out
    }

    /// Returns all replicated entries as [`StateBagDelta`]s for full-sync on `PlayerJoin`.
    pub fn replicated_snapshot(&self) -> Vec<StateBagDelta> {
        let mut out = Vec::with_capacity(self.total_entries);
        for (&target, bag) in &self.entries {
            for (key, e) in bag {
                if e.replicated {
                    out.push(StateBagDelta {
                        target,
                        key: key.clone(),
                        value: e.value.clone(),
                        revision: e.revision,
                        replicated: true,
                    });
                }
            }
        }
        out
    }

    /// Removes all keys belonging to a disconnected player in O(log N).
    pub fn remove_player(&mut self, player_id: PlayerId) {
        self.take_player_entries(player_id);
    }

    /// Server teardown. Retire public keys with their own canonical revisions
    /// so observers in other buckets can clear them on the state bag lane.
    /// The caller applies the usual per-recipient key visibility rules.
    pub fn remove_player_with_deltas(&mut self, player_id: PlayerId) -> Vec<StateBagDelta> {
        self.take_player_entries(player_id)
            .into_iter()
            .filter(|(_, entry)| entry.replicated)
            .map(|(key, _)| {
                let revision = self.next_revision;
                self.next_revision = self.next_revision.wrapping_add(1).max(1);
                StateBagDelta {
                    target: BagTarget::Player(player_id),
                    key,
                    value: BagValue::Null,
                    revision,
                    replicated: true,
                }
            })
            .collect()
    }

    fn take_player_entries(&mut self, player_id: PlayerId) -> BTreeMap<String, StoredEntry> {
        self.touch();
        let target = BagTarget::Player(player_id);
        let removed = self.entries.remove(&target).unwrap_or_default();
        self.total_entries = self.total_entries.saturating_sub(removed.len());
        for entry in removed.values() {
            self.decrement_owner_counters(entry.client_owner);
        }
        self.tombstones.retain(|(t, _), _| *t != target);
        removed
    }

    /// Returns all replicated entries for a single [`BagTarget`] in O(log N + K),
    /// avoiding a full-table scan during `V3_SCOPED_STATE_BAGS` lazy enter-scope delivery.
    pub fn replicated_for_target(&self, target: BagTarget) -> Vec<StateBagDelta> {
        let Some(bag) = self.entries.get(&target) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(bag.len());
        for (key, e) in bag {
            if e.replicated {
                out.push(StateBagDelta {
                    target,
                    key: key.clone(),
                    value: e.value.clone(),
                    revision: e.revision,
                    replicated: true,
                });
            }
        }
        out
    }

    /// Prunes cached client entries for a remote `Player` or `Entity` target that left scope
    /// without inserting delete tombstones, so re-entering scope at the same revision repopulates
    /// cleanly. `BagTarget::Global` is never pruned.
    pub fn prune_scoped_target(&mut self, target: BagTarget) -> usize {
        if matches!(target, BagTarget::Global) {
            return 0;
        }
        self.touch();
        let removed_count = if let Some(removed) = self.entries.remove(&target) {
            let n = removed.len();
            self.total_entries = self.total_entries.saturating_sub(n);
            for entry in removed.values() {
                self.decrement_owner_counters(entry.client_owner);
            }
            n
        } else {
            0
        };
        self.tombstones.retain(|(t, _), _| *t != target);
        removed_count
    }

    /// Removes all keys belonging to a despawned networked entity in O(log N).
    pub fn remove_entity(&mut self, entity_id: NetEntityId) {
        self.touch();
        let target = BagTarget::Entity(entity_id);
        if let Some(removed) = self.entries.remove(&target) {
            self.total_entries = self.total_entries.saturating_sub(removed.len());
            for entry in removed.values() {
                self.decrement_owner_counters(entry.client_owner);
            }
        }
        self.tombstones.retain(|(t, _), _| *t != target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vehicle_owner_identity_is_local_even_when_replication_is_requested() {
        let mut bags = StateBagStore::new();
        let target = BagTarget::Entity(NetEntityId(17));
        let identity = BagValue::Str("owner-a".into());
        let delta = bags.apply_authoritative(target, "veh:owner_identity", identity.clone(), true);
        assert_eq!(bags.get(target, "veh:owner_identity"), Some(&identity));
        assert!(!delta.replicated, "owner identity in live replication");
        assert!(bags.apply_authoritative_if_changed(target, "veh:owner_identity", identity, true).is_none());
        let public = bags.apply_authoritative(target, "veh:locked", BagValue::Bool(true), true);
        assert_eq!(bags.replicated_snapshot(), vec![public]);
        let removal = bags.apply_authoritative(target, "veh:owner_identity", BagValue::Null, true);
        assert!(!removal.replicated);
        assert_eq!(bags.get(target, "veh:owner_identity"), None);
    }

    #[test]
    fn restamp_outdates_a_delete_and_keeps_the_writer() {
        let mut store = StateBagStore::new();
        let p1 = PlayerId(1);
        let target = BagTarget::Player(p1);
        let written = store
            .apply_client_write_with_quota(
                p1,
                target,
                "player:custom:note".to_owned(),
                BagValue::Int(1),
                MAX_CLIENT_KEYS_PER_PLAYER,
                MAX_CLIENT_BAG_VALUE_BYTES,
            )
            .unwrap()
            .unwrap();
        let restamped = store.restamp(target, "player:custom:note").unwrap();
        assert!(restamped.revision > written.revision);
        assert_eq!(restamped.value, BagValue::Int(1));
        assert_eq!(store.client_key_count(p1), 1);
        let mut viewer = StateBagStore::new();
        viewer.apply_remote(&written);
        viewer.apply_remote(&StateBagDelta {
            value: BagValue::Null,
            ..written
        });
        assert!(viewer.apply_remote(&restamped));
        assert_eq!(viewer.get(target, "player:custom:note"), Some(&BagValue::Int(1)));

        store.apply_authoritative(target, "hidden", BagValue::Int(2), false);
        assert!(store.restamp(target, "hidden").is_none());
        assert!(store.restamp(target, "missing").is_none());
    }

    #[test]
    fn client_quota_exhaustion_never_blocks_server_authoritative_bags() {
        let mut store = StateBagStore::new();
        let p1 = PlayerId(1);

        // Player 1 writes up to MAX_CLIENT_KEYS_PER_PLAYER (32) keys cleanly.
        for i in 0..MAX_CLIENT_KEYS_PER_PLAYER {
            let delta = store
                .apply_client_write_with_quota(
                    p1,
                    BagTarget::Player(p1),
                    format!("player:custom:k{i}"),
                    BagValue::Str("ok".to_owned()),
                    MAX_CLIENT_KEYS_PER_PLAYER,
                    MAX_CLIENT_BAG_VALUE_BYTES,
                )
                .expect("within per-player quota");
            assert!(delta.is_some());
        }
        assert_eq!(store.client_key_count(p1), MAX_CLIENT_KEYS_PER_PLAYER);

        // Oversized value rejected.
        assert_eq!(
            store.apply_client_write_with_quota(
                p1,
                BagTarget::Player(p1),
                "player:custom:k0".to_owned(),
                BagValue::Str("x".repeat(MAX_CLIENT_BAG_VALUE_BYTES + 1)),
                MAX_CLIENT_KEYS_PER_PLAYER,
                MAX_CLIENT_BAG_VALUE_BYTES,
            ),
            Err(StateBagError::ValueTooLarge {
                limit_bytes: MAX_CLIENT_BAG_VALUE_BYTES,
            })
        );

        // Writes 33..100 MUST fail with QuotaExceeded.
        for i in MAX_CLIENT_KEYS_PER_PLAYER..100 {
            assert_eq!(
                store.apply_client_write_with_quota(
                    p1,
                    BagTarget::Player(p1),
                    format!("player:custom:k{i}"),
                    BagValue::Int(i as i64),
                    MAX_CLIENT_KEYS_PER_PLAYER,
                    MAX_CLIENT_BAG_VALUE_BYTES,
                ),
                Err(StateBagError::QuotaExceeded {
                    owner: p1,
                    limit: MAX_CLIENT_KEYS_PER_PLAYER,
                })
            );
        }

        // Fill the entire global client pool across 32 distinct players.
        for pid in 2u16..=33u16 {
            let owner = PlayerId(pid);
            for i in 0..MAX_CLIENT_KEYS_PER_PLAYER {
                let res = store.apply_client_write_with_quota(
                    owner,
                    BagTarget::Player(owner),
                    format!("player:custom:k{i}"),
                    BagValue::Int(1),
                    MAX_CLIENT_KEYS_PER_PLAYER,
                    MAX_CLIENT_BAG_VALUE_BYTES,
                );
                if pid == 33 {
                    assert_eq!(
                        res,
                        Err(StateBagError::GlobalClientPoolFull {
                            limit: MAX_CLIENT_STATE_BAG_ENTRIES,
                        })
                    );
                } else {
                    assert!(res.is_ok());
                }
            }
        }

        // Server-authoritative writes MUST continue succeeding even when client pool is 100% full!
        let auth_global = store.try_apply_authoritative_if_changed(
            BagTarget::Global,
            "convar:sv_hostname",
            BagValue::Str("AmericasM".to_owned()),
            true,
        );
        assert!(auth_global.is_some());
        let auth_econ = store.try_apply_authoritative_if_changed(
            BagTarget::Player(p1),
            "economy:balance",
            BagValue::Int(5000),
            true,
        );
        assert!(auth_econ.is_some());

        // Disconnect cleanup removes all client-owned keys for Player 1 without touching server bags.
        let removed = store.remove_client_owned_keys(p1);
        assert_eq!(removed.len(), MAX_CLIENT_KEYS_PER_PLAYER);
        assert_eq!(store.client_key_count(p1), 0);
        assert_eq!(
            store.get(BagTarget::Player(p1), "economy:balance"),
            Some(&BagValue::Int(5000))
        );
    }
    #[test]
    fn mutation_epoch_changes_on_every_write_but_not_on_reads_or_no_op_writes() {
        let mut store = StateBagStore::new();
        assert_eq!(store.mutation_epoch(), 0);
        let prop = BagTarget::Entity(NetEntityId(7));
        let mut last = store.mutation_epoch();
        let mut changed = |store: &StateBagStore, what: &str| {
            assert_ne!(store.mutation_epoch(), last, "{what} did not change the epoch");
            last = store.mutation_epoch();
        };
        store.apply_authoritative(prop, "prop:meta", BagValue::Str("a".into()), true);
        changed(&store, "authoritative write");
        // A no-op write and every read leave the epoch alone.
        let before = store.mutation_epoch();
        assert!(
            store
                .apply_authoritative_if_changed(prop, "prop:meta", BagValue::Str("a".into()), true)
                .is_none()
        );
        let _ = store.get(prop, "prop:meta");
        let _ = store.replicated_entity_values("prop:meta").count();
        let _ = store.replicated_len();
        assert_eq!(store.mutation_epoch(), before);
        store
            .apply_client_write_with_quota(
                PlayerId(2),
                BagTarget::Player(PlayerId(2)),
                "k".into(),
                BagValue::Int(1),
                4,
                64,
            )
            .unwrap();
        changed(&store, "client write");
        assert!(store.apply_remote(&StateBagDelta {
            target: prop,
            key: "prop:meta".into(),
            value: BagValue::Str("b".into()),
            revision: 99,
            replicated: true,
        }));
        changed(&store, "remote delta");
        store.remove_player(PlayerId(2));
        changed(&store, "player removal");
        store.remove_entity(NetEntityId(7));
        changed(&store, "entity removal");
        store.clear();
        changed(&store, "clear");
        // Separate stores never share an epoch once written.
        let mut other = StateBagStore::new();
        other.apply_authoritative(prop, "prop:meta", BagValue::Str("a".into()), true);
        assert_ne!(other.mutation_epoch(), store.mutation_epoch());
    }

    #[test]
    fn borrowing_iterators_match_the_cloning_snapshots() {
        let mut store = StateBagStore::new();
        store.apply_authoritative(BagTarget::Global, "world:pop_mode", BagValue::Str("full".into()), true);
        store.apply_authoritative(BagTarget::Global, "private", BagValue::Int(3), false);
        store.apply_authoritative(BagTarget::Player(PlayerId(4)), "prop:meta", BagValue::Int(1), true);
        for id in [9u32, 3, u32::MAX] {
            store.apply_authoritative(
                BagTarget::Entity(NetEntityId(id)),
                "prop:meta",
                BagValue::Str(format!("p{id}")),
                true,
            );
        }
        store.apply_authoritative(BagTarget::Entity(NetEntityId(5)), "prop:meta", BagValue::Int(0), false);
        store.apply_authoritative(BagTarget::Entity(NetEntityId(5)), "ped:meta", BagValue::Int(0), true);

        let expected: Vec<(NetEntityId, BagValue, u64)> = store
            .replicated_snapshot()
            .into_iter()
            .filter_map(|d| match d.target {
                BagTarget::Entity(id) if d.key == "prop:meta" => Some((id, d.value, d.revision)),
                _ => None,
            })
            .collect();
        let borrowed: Vec<(NetEntityId, BagValue, u64)> = store
            .replicated_entity_values("prop:meta")
            .map(|(id, v, rev)| (id, v.clone(), rev))
            .collect();
        assert_eq!(borrowed, expected);
        assert_eq!(borrowed.len(), 3, "player bags and private entries must be skipped");
        assert_eq!(store.replicated_len(), store.replicated_snapshot().len());
        let globals: Vec<(&str, &BagValue)> = store.target_entries(BagTarget::Global).collect();
        assert_eq!(
            globals,
            vec![
                ("private", &BagValue::Int(3)),
                ("world:pop_mode", &BagValue::Str("full".into())),
            ]
        );
    }

    #[test]
    fn p1_9_dynamic_512p_caps_scale_server_and_client_pools() {
        let mut store = StateBagStore::for_max_players(512);
        assert_eq!(store.server_cap(), 512 * 32);
        assert_eq!(store.client_cap(), 512 * 16);

        // Exceed legacy 4096 server cap cleanly.
        for i in 0..4200u32 {
            assert!(
                store
                    .try_apply_authoritative(
                        BagTarget::Entity(NetEntityId(i + 1)),
                        "prop:meta",
                        BagValue::Int(i64::from(i)),
                        true,
                    )
                    .is_some(),
                "server entry {i} should succeed under 512p cap"
            );
        }

        // Exceed legacy 1024 global client cap across 40 players * 30 keys = 1200 keys.
        for p in 1..=40u16 {
            let pid = PlayerId(p);
            for k in 0..30u32 {
                assert!(
                    store
                        .apply_client_write_with_quota(
                            pid,
                            BagTarget::Player(pid),
                            format!("k{k}"),
                            BagValue::Int(i64::from(k)),
                            MAX_CLIENT_KEYS_PER_PLAYER,
                            MAX_CLIENT_BAG_VALUE_BYTES,
                        )
                        .is_ok(),
                    "client write p={p} k={k} should succeed under 512p cap"
                );
            }
        }
        // Default constructor still uses legacy defaults.
        let def = StateBagStore::default();
        assert_eq!(def.server_cap(), MAX_STATE_BAG_ENTRIES);
        assert_eq!(def.client_cap(), MAX_CLIENT_STATE_BAG_ENTRIES);
    }
}

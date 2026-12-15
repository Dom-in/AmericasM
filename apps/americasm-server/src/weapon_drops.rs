//! Server-authoritative registry of ground weapon drops.
//!
//! All drop creation, pickup arbitration (1.5 m radius, bucket-scoped, single-winner),
//! late-join snapshot generation, and TTL expiration are decided exclusively here.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use americasm_proto::game_weapons::{is_handheld_item, is_unarmed};
use americasm_proto::{
    MAX_WEAPON_DROP_AMMO, PlayerId, WeaponDrop, default_weapon_drop_prop_model,
    is_within_pickup_range, sanitize_attachments,
};

/// Hard DoS cap on simultaneously active ground weapon drops across the server.
pub const MAX_ACTIVE_WEAPON_DROPS: usize = 256;

/// Per-player active ground weapon drop cap so no single player can exhaust the global store
/// or evict another player's drops.
pub const MAX_ACTIVE_WEAPON_DROPS_PER_PLAYER: usize = 8;

/// Server-authoritative default ammo count per weapon class when no explicit ammo count was
/// granted (used for `giveweapon`, initial persisted loadout sync, and untracked SP drops).
#[must_use]
pub fn weapon_class_default_ammo(weapon_hash: u32) -> u32 {
    use americasm_proto::game_weapons::{WeaponGroup, weapon_group};
    match weapon_group(weapon_hash) {
        Some(WeaponGroup::Unarmed | WeaponGroup::Melee) => 0,
        Some(WeaponGroup::StunGun | WeaponGroup::Thrown) => 1,
        Some(WeaponGroup::Launcher) => 2,
        Some(WeaponGroup::Sniper) => 20,
        Some(WeaponGroup::Shotgun | WeaponGroup::Revolver) => 24,
        Some(WeaponGroup::Pistol) => 36,
        Some(WeaponGroup::Smg | WeaponGroup::Rifle) => 90,
        Some(WeaponGroup::Heavy) => 150,
        None => 36,
    }
}

/// Hard server-authoritative ammo cap per weapon class (prevents arbitrary ammo minting).
#[must_use]
pub fn weapon_class_max_ammo(weapon_hash: u32) -> u32 {
    use americasm_proto::game_weapons::{WeaponGroup, weapon_group};
    match weapon_group(weapon_hash) {
        Some(WeaponGroup::Unarmed | WeaponGroup::Melee) => 0,
        Some(WeaponGroup::StunGun) => 1,
        Some(WeaponGroup::Thrown | WeaponGroup::Launcher) => 10,
        Some(WeaponGroup::Sniper) => 60,
        Some(WeaponGroup::Shotgun | WeaponGroup::Revolver) => 96,
        Some(WeaponGroup::Pistol) => 180,
        Some(WeaponGroup::Smg | WeaponGroup::Rifle) => 360,
        Some(WeaponGroup::Heavy) => 500,
        None => 120,
    }
}

/// After a drop, the same player cannot drop the same weapon again for this long.
///
/// The server takes the weapon out of the player's hand the moment it lands on the ground, but
/// state packets the player's game sent before it heard about that still name the weapon as
/// held. Without this wait, a death or a second key press inside that round trip would put a
/// second copy of the same gun on the ground.
pub const WEAPON_REDROP_GUARD: Duration = Duration::from_secs(1);

/// Longest the wait lasts while the player's game keeps reporting the dropped weapon as held
/// and has never shown anything else in hand (a slow or stalled connection).
pub const WEAPON_REDROP_UNCONFIRMED_GUARD: Duration = Duration::from_secs(10);

/// The last weapon a player dropped, kept to refuse a second drop of the same weapon.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RecentWeaponDrop {
    /// Canonical game item (`game_item_for(hash)`) that went on the ground.
    pub item: u32,
    pub at: Instant,
    /// A state packet since the drop showed a different item (or nothing) in hand, so the
    /// player's game has caught up with the drop.
    pub client_confirmed: bool,
}

impl RecentWeaponDrop {
    pub const fn new(item: u32, at: Instant) -> Self {
        Self {
            item,
            at,
            client_confirmed: false,
        }
    }

    /// Notes the item the player's game reports as held in a state packet.
    pub fn note_held_item(&mut self, held_item: u32) {
        if held_item != self.item {
            self.client_confirmed = true;
        }
    }

    /// Returns `true` while a drop of `item` must be refused.
    pub fn blocks(&self, item: u32, now: Instant) -> bool {
        if item != self.item {
            return false;
        }
        let since = now.saturating_duration_since(self.at);
        since < WEAPON_REDROP_GUARD
            || (!self.client_confirmed && since < WEAPON_REDROP_UNCONFIRMED_GUARD)
    }
}

/// Why a drop request was rejected by [`WeaponDropStore::spawn`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum WeaponDropError {
    InvalidWeapon,
    InvalidPosition,
    StoreFull,
}

/// Why a pickup request was rejected by [`WeaponDropStore::validate_pickup`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PickupRejectReason {
    NotFound,
    Expired,
    WrongBucket,
    OutOfRange,
}

/// Authoritative server record for one weapon lying on the ground.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerWeaponDrop {
    pub id: u32,
    pub weapon_hash: u32,
    pub ammo: u32,
    pub attachments: Vec<u32>,
    pub position: [f32; 3],
    pub owner: PlayerId,
    pub routing_bucket: u32,
    pub prop_model_hash: u64,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

impl ServerWeaponDrop {
    /// Returns `true` when this drop has reached or passed its expiry timestamp.
    #[must_use]
    pub const fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }

    /// Converts this authoritative record into its wire [`WeaponDrop`] representation at `now_ms`.
    #[must_use]
    pub fn to_wire(&self, now_ms: u64) -> WeaponDrop {
        let ttl_ms = self
            .expires_at_ms
            .saturating_sub(now_ms)
            .min(u64::from(u32::MAX)) as u32;
        WeaponDrop {
            id: self.id,
            weapon_hash: self.weapon_hash,
            ammo: self.ammo,
            attachments: self.attachments.clone(),
            position: self.position,
            owner: self.owner,
            ttl_ms,
            prop_model_hash: self.prop_model_hash,
        }
    }
}

/// Authoritative in-memory store of active ground weapon drops.
#[derive(Debug)]
pub struct WeaponDropStore {
    next_id: u32,
    default_ttl_ms: u64,
    drops: BTreeMap<u32, ServerWeaponDrop>,
}

impl WeaponDropStore {
    /// Creates a new store with `default_ttl_ms` lifetime for newly spawned drops.
    #[must_use]
    pub fn new(default_ttl_ms: u64) -> Self {
        Self {
            next_id: 1,
            default_ttl_ms: default_ttl_ms.max(1_000),
            drops: BTreeMap::new(),
        }
    }

    /// Number of currently active ground weapon drops.
    #[must_use]
    pub fn len(&self) -> usize {
        self.drops.len()
    }

    /// Returns `true` when there are no active ground weapon drops.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.drops.is_empty()
    }

    /// Looks up an active drop by server-assigned ID.
    #[must_use]
    pub fn get(&self, drop_id: u32) -> Option<&ServerWeaponDrop> {
        self.drops.get(&drop_id)
    }

    /// Updates the default drop expiry TTL in milliseconds (clamped to >= 1_000 ms).
    pub fn set_default_ttl_ms(&mut self, ttl_ms: u64) {
        self.default_ttl_ms = ttl_ms.max(1_000);
    }

    /// Returns `true` when [`Self::spawn`] can accept a drop for `owner` without evicting
    /// another player's live drop.
    #[must_use]
    pub fn can_accept_drop(&self, owner: PlayerId, now_ms: u64) -> bool {
        if self.drops.len() < MAX_ACTIVE_WEAPON_DROPS {
            return true;
        }
        if self.drops.values().any(|d| d.is_expired(now_ms)) {
            return true;
        }
        self.drops.values().any(|d| d.owner == owner)
    }

    /// Validates and creates a new ground weapon drop.
    ///
    /// Enforces [`MAX_ACTIVE_WEAPON_DROPS_PER_PLAYER`] per player (evicting only that owner's
    /// oldest drop) and [`MAX_ACTIVE_WEAPON_DROPS`] globally without ever letting one player
    /// evict another player's active drop.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        &mut self,
        weapon_hash: u32,
        ammo: u32,
        attachments: Vec<u32>,
        position: [f32; 3],
        owner: PlayerId,
        routing_bucket: u32,
        now_ms: u64,
        ttl_override_ms: Option<u64>,
    ) -> Result<(ServerWeaponDrop, Option<ServerWeaponDrop>), WeaponDropError> {
        if weapon_hash == 0 || is_unarmed(weapon_hash) || is_handheld_item(weapon_hash) {
            return Err(WeaponDropError::InvalidWeapon);
        }
        if !position.iter().all(|v| v.is_finite()) {
            return Err(WeaponDropError::InvalidPosition);
        }

        let mut evicted = None;
        if owner.is_valid() {
            let owner_count = self.drops.values().filter(|d| d.owner == owner).count();
            if owner_count >= MAX_ACTIVE_WEAPON_DROPS_PER_PLAYER {
                evicted = self
                    .drops
                    .values()
                    .filter(|d| d.owner == owner)
                    .min_by_key(|d| (d.created_at_ms, d.id))
                    .map(|d| d.id)
                    .and_then(|old_id| self.drops.remove(&old_id));
            }
        }

        if self.drops.len() >= MAX_ACTIVE_WEAPON_DROPS {
            // Never evict another player's live drop: first reclaim an expired slot, else evict
            // only the same owner's oldest drop, otherwise reject with StoreFull.
            let reclaim_id = self
                .drops
                .values()
                .filter(|d| d.is_expired(now_ms))
                .min_by_key(|d| (d.created_at_ms, d.id))
                .map(|d| d.id)
                .or_else(|| {
                    self.drops
                        .values()
                        .filter(|d| d.owner == owner)
                        .min_by_key(|d| (d.created_at_ms, d.id))
                        .map(|d| d.id)
                });
            let Some(old_id) = reclaim_id else {
                return Err(WeaponDropError::StoreFull);
            };
            evicted = self.drops.remove(&old_id);
        }

        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        while self.drops.contains_key(&self.next_id) {
            self.next_id = self.next_id.wrapping_add(1).max(1);
        }

        let ttl_ms = ttl_override_ms.unwrap_or(self.default_ttl_ms).max(1_000);
        let ammo_cap = weapon_class_max_ammo(weapon_hash).min(MAX_WEAPON_DROP_AMMO);
        let drop = ServerWeaponDrop {
            id,
            weapon_hash,
            ammo: ammo.min(ammo_cap),
            attachments: sanitize_attachments(&attachments),
            position,
            owner,
            routing_bucket,
            prop_model_hash: default_weapon_drop_prop_model(weapon_hash),
            created_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(ttl_ms),
        };
        self.drops.insert(id, drop.clone());
        Ok((drop, evicted))
    }

    /// Validates whether a player at `picker_pos` in `picker_bucket` may pick up `drop_id` now.
    ///
    /// Does not mutate state so cancellable script hooks (`OnWeaponPickup`) can inspect the drop
    /// and veto via `CancelEvent()` without losing it.
    pub fn validate_pickup(
        &self,
        drop_id: u32,
        picker_pos: [f32; 3],
        picker_bucket: u32,
        now_ms: u64,
    ) -> Result<&ServerWeaponDrop, PickupRejectReason> {
        let Some(drop) = self.drops.get(&drop_id) else {
            return Err(PickupRejectReason::NotFound);
        };
        if drop.is_expired(now_ms) {
            return Err(PickupRejectReason::Expired);
        }
        if drop.routing_bucket != picker_bucket {
            return Err(PickupRejectReason::WrongBucket);
        }
        if !is_within_pickup_range(picker_pos, drop.position) {
            return Err(PickupRejectReason::OutOfRange);
        }
        Ok(drop)
    }

    /// Atomically claims and removes `drop_id`. Only the first caller ever receives `Some`.
    pub fn commit_pickup(&mut self, drop_id: u32) -> Option<ServerWeaponDrop> {
        self.drops.remove(&drop_id)
    }

    /// Removes and returns all drops whose expiry timestamp `<= now_ms`.
    pub fn prune_expired(&mut self, now_ms: u64) -> Vec<ServerWeaponDrop> {
        let expired_ids: Vec<u32> = self
            .drops
            .values()
            .filter(|d| d.is_expired(now_ms))
            .map(|d| d.id)
            .collect();
        let mut out = Vec::with_capacity(expired_ids.len());
        for id in expired_ids {
            if let Some(d) = self.drops.remove(&id) {
                out.push(d);
            }
        }
        out
    }

    /// Builds the ordered wire list of all live (non-expired) drops in `routing_bucket`.
    #[must_use]
    pub fn snapshot_for_bucket(&self, routing_bucket: u32, now_ms: u64) -> Vec<WeaponDrop> {
        self.drops
            .values()
            .filter(|d| d.routing_bucket == routing_bucket && !d.is_expired(now_ms))
            .map(|d| d.to_wire(now_ms))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use americasm_proto::game_weapons::{DEFAULT_PISTOL_ITEM, GTA_UNARMED_HASH};

    #[test]
    fn simultaneous_pickups_yield_single_winner_and_zero_duplicates() {
        let mut store = WeaponDropStore::new(60_000);
        let pos = [10.0, 20.0, 5.0];
        let (drop, evicted) = store
            .spawn(
                DEFAULT_PISTOL_ITEM,
                48,
                vec![0x1234],
                pos,
                PlayerId(1),
                0,
                1_000,
                None,
            )
            .expect("spawn drop");
        assert!(evicted.is_none());

        // Player 2 (within 1.5 m) validates and commits.
        assert!(
            store
                .validate_pickup(drop.id, [11.0, 20.0, 5.0], 0, 1_100)
                .is_ok()
        );
        let winner = store.commit_pickup(drop.id);
        assert!(winner.is_some());

        // Player 3 pressing E at the exact same tick sees NotFound and gets nothing.
        assert_eq!(
            store.validate_pickup(drop.id, [10.2, 20.0, 5.0], 0, 1_100),
            Err(PickupRejectReason::NotFound)
        );
        assert!(store.commit_pickup(drop.id).is_none());
        assert!(store.is_empty());
    }

    #[test]
    fn pickup_enforces_range_bucket_and_expiry() {
        let mut store = WeaponDropStore::new(5_000);
        let pos = [0.0, 0.0, 0.0];
        let (drop, _) = store
            .spawn(
                DEFAULT_PISTOL_ITEM,
                12,
                Vec::new(),
                pos,
                PlayerId(1),
                2,
                1_000,
                None,
            )
            .unwrap();

        assert_eq!(
            store.validate_pickup(drop.id, [2.0, 0.0, 0.0], 2, 1_500),
            Err(PickupRejectReason::OutOfRange)
        );
        assert_eq!(
            store.validate_pickup(drop.id, [0.5, 0.0, 0.0], 0, 1_500),
            Err(PickupRejectReason::WrongBucket)
        );
        assert_eq!(
            store.validate_pickup(drop.id, [0.5, 0.0, 0.0], 2, 6_000),
            Err(PickupRejectReason::Expired)
        );
        let pruned = store.prune_expired(6_000);
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].id, drop.id);
        assert!(store.is_empty());
    }

    #[test]
    fn rejects_unarmed_and_handheld_items_and_filters_bucket_snapshots() {
        let mut store = WeaponDropStore::new(30_000);
        assert_eq!(
            store.spawn(0, 10, Vec::new(), [0.0; 3], PlayerId(1), 0, 0, None),
            Err(WeaponDropError::InvalidWeapon)
        );
        assert_eq!(
            store.spawn(
                GTA_UNARMED_HASH,
                10,
                Vec::new(),
                [0.0; 3],
                PlayerId(1),
                0,
                0,
                None
            ),
            Err(WeaponDropError::InvalidWeapon)
        );
        assert_eq!(
            store.spawn(
                0xEBA4_BBDE, // flashlight handheld
                0,
                Vec::new(),
                [0.0; 3],
                PlayerId(1),
                0,
                0,
                None
            ),
            Err(WeaponDropError::InvalidWeapon)
        );
        let (d1, _) = store
            .spawn(
                DEFAULT_PISTOL_ITEM,
                20,
                Vec::new(),
                [1.0, 2.0, 3.0],
                PlayerId(1),
                0,
                1_000,
                None,
            )
            .unwrap();
        let (d2, _) = store
            .spawn(
                DEFAULT_PISTOL_ITEM,
                30,
                Vec::new(),
                [4.0, 5.0, 6.0],
                PlayerId(2),
                7,
                1_000,
                None,
            )
            .unwrap();
        let snap0 = store.snapshot_for_bucket(0, 2_000);
        assert_eq!(snap0.len(), 1);
        assert_eq!(snap0[0].id, d1.id);
        assert_eq!(snap0[0].ttl_ms, 29_000);
        let snap7 = store.snapshot_for_bucket(7, 2_000);
        assert_eq!(snap7.len(), 1);
        assert_eq!(snap7[0].id, d2.id);
    }

    #[test]
    fn per_player_cap_prevents_one_player_from_evicting_others_drops() {
        let mut store = WeaponDropStore::new(60_000);
        let (alice_drop, _) = store
            .spawn(
                DEFAULT_PISTOL_ITEM,
                36,
                Vec::new(),
                [1.0, 2.0, 3.0],
                PlayerId(1),
                0,
                1_000,
                None,
            )
            .expect("alice drop");

        // Bob floods past the global store cap: must NEVER evict Alice's drop.
        for i in 0..(MAX_ACTIVE_WEAPON_DROPS + 20) {
            let _ = store.spawn(
                DEFAULT_PISTOL_ITEM,
                12,
                Vec::new(),
                [10.0 + i as f32, 0.0, 0.0],
                PlayerId(2),
                0,
                2_000 + i as u64,
                None,
            );
        }

        assert!(
            store.get(alice_drop.id).is_some(),
            "one player's drop flood must never evict another player's active drop"
        );
        let bob_count = store
            .snapshot_for_bucket(0, 5_000)
            .into_iter()
            .filter(|d| d.owner == PlayerId(2))
            .count();
        assert!(
            bob_count <= 16,
            "single player must be bounded by a per-player drop cap (got {bob_count})"
        );
    }

    #[test]
    fn recent_drop_blocks_the_same_weapon_until_the_game_has_caught_up() {
        let t0 = Instant::now();
        let pistol = 0x1111_u32;
        let rifle = 0x2222_u32;
        let mut recent = RecentWeaponDrop::new(pistol, t0);

        // Right after the drop the same weapon is refused, another weapon is not.
        assert!(recent.blocks(pistol, t0));
        assert!(recent.blocks(pistol, t0 + Duration::from_millis(300)));
        assert!(!recent.blocks(rifle, t0 + Duration::from_millis(300)));

        // Packets sent before the game heard about the drop still name the pistol: that is not
        // a confirmation, and the wait goes on past the first second.
        recent.note_held_item(pistol);
        assert!(!recent.client_confirmed);
        assert!(recent.blocks(
            pistol,
            t0 + WEAPON_REDROP_GUARD + Duration::from_millis(500)
        ));

        // The game reports an empty hand: it has caught up, and the wait ends after one second.
        recent.note_held_item(0);
        assert!(recent.client_confirmed);
        assert!(recent.blocks(pistol, t0 + WEAPON_REDROP_GUARD - Duration::from_millis(1)));
        assert!(!recent.blocks(pistol, t0 + WEAPON_REDROP_GUARD));

        // A game that never catches up is not locked out for good.
        let stuck = RecentWeaponDrop::new(pistol, t0);
        assert!(stuck.blocks(
            pistol,
            t0 + WEAPON_REDROP_UNCONFIRMED_GUARD - Duration::from_millis(1)
        ));
        assert!(!stuck.blocks(pistol, t0 + WEAPON_REDROP_UNCONFIRMED_GUARD));
    }
}

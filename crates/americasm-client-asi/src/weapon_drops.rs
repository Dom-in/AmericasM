//! Client-side state for server-authoritative ground weapon drops.
//!
//! Translates active ground drops into:
//! - `ReplicatedWorldProp` entries rendered as real engine objects through the verified
//!   [`crate::world_props::EnginePropMirror`] (zero guessed offsets, zero unverified natives).
//! - Small 3D ground tags (`WorldTextRender`) projected onto the D3D12 overlay, highlighting
//!   the nearest pickable weapon within `1.5 m` with an `[E]` prompt.
//! - Debounced C2S drop (`G` / configurable `drop` keybind) and pickup (`E`) requests.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use americasm_proto::game_weapons::{is_handheld_item, is_unarmed};
use americasm_proto::{
    MAX_WEAPON_DROP_AMMO, NetEntityId, WEAPON_DROP_TAG_DIST_M, WEAPON_PICKUP_RANGE_M, WeaponDrop,
    WeaponDropRemove, WeaponDropRequest, WeaponDropSyncChunk, WeaponPickupDeniedReason,
    WeaponPickupRequest, sanitize_attachments,
};

use crate::overlay_ui::WorldTextRender;
use crate::world_sync::ReplicatedWorldProp;

/// Namespace base for weapon-drop world prop IDs passed to [`crate::world_props::EnginePropMirror`].
pub const WEAPON_DROP_PROP_ID_BASE: u32 = 0x8000_0000;

/// Namespace base for weapon-drop 3D tag handles passed to [`WorldTextRender`].
pub const WEAPON_DROP_TEXT_HANDLE_BASE: u32 = 0x8000_0000;

/// Vertical lift in metres for the floating ground tag above a weapon drop.
pub const WEAPON_DROP_TAG_Z_OFFSET: f32 = 0.35;

/// Default keyboard shortcut for [`crate::keybinds::ACTION_DROP_WEAPON`].
pub const DEFAULT_DROP_WEAPON_KEY: &str = "G";

/// Default Win32 VK code matching [`DEFAULT_DROP_WEAPON_KEY`] (`G`).
pub const VK_DROP_WEAPON_DEFAULT: i32 = 0x47;

/// Win32 VK code for ground-weapon pickup (`E`).
pub const VK_WEAPON_PICKUP: i32 = 0x45;

/// Minimum interval between repeated drop requests from the local player.
pub const DROP_REQUEST_DEBOUNCE: Duration = Duration::from_millis(400);

/// Minimum interval between repeated pickup requests for the same drop ID.
pub const PICKUP_REQUEST_DEBOUNCE: Duration = Duration::from_millis(250);

/// Extra client-side expiry grace so server-authoritative `EVENT_WEAPON_DROP_REMOVE` wins cleanly.
const CLIENT_EXPIRY_GRACE: Duration = Duration::from_secs(2);

/// One active ground weapon drop tracked on the client.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientWeaponDrop {
    pub drop: WeaponDrop,
    pub expires_at: Instant,
}

/// Client-side table of active server-replicated ground weapon drops.
#[derive(Debug, Default)]
pub struct WeaponDropClientState {
    drops: BTreeMap<u32, ClientWeaponDrop>,
    last_drop_req: Option<Instant>,
    last_pickup_req: Option<(u32, Instant)>,
    cached_world_props: BTreeMap<NetEntityId, ReplicatedWorldProp>,
    cached_props_bucket: Option<u32>,
    props_dirty: bool,
    world_props_rebuilds: u64,
}

impl WeaponDropClientState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.drops.clear();
        self.last_drop_req = None;
        self.last_pickup_req = None;
        self.cached_world_props.clear();
        self.cached_props_bucket = None;
        self.props_dirty = false;
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.drops.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.drops.is_empty()
    }

    #[must_use]
    pub fn get(&self, drop_id: u32) -> Option<&WeaponDrop> {
        self.drops.get(&drop_id).map(|e| &e.drop)
    }

    /// Applies one chunk of [`americasm_proto::EVENT_WEAPON_DROP_SYNC`].
    pub fn apply_sync(&mut self, chunk: WeaponDropSyncChunk, now: Instant) {
        if chunk.clear_existing {
            self.drops.clear();
            self.last_pickup_req = None;
            self.props_dirty = true;
        }
        for drop in chunk.drops {
            self.apply_spawn(drop, now);
        }
    }

    /// Inserts or refreshes a single ground drop from [`americasm_proto::EVENT_WEAPON_DROP_SPAWN`].
    pub fn apply_spawn(&mut self, drop: WeaponDrop, now: Instant) {
        let expires_at = now + Duration::from_millis(u64::from(drop.ttl_ms)) + CLIENT_EXPIRY_GRACE;
        self.drops
            .insert(drop.id, ClientWeaponDrop { drop, expires_at });
        self.props_dirty = true;
    }

    /// Removes a drop on [`americasm_proto::EVENT_WEAPON_DROP_REMOVE`].
    pub fn apply_remove(&mut self, rem: WeaponDropRemove) -> bool {
        if self
            .last_pickup_req
            .is_some_and(|(id, _)| id == rem.drop_id)
        {
            self.last_pickup_req = None;
        }
        let removed = self.drops.remove(&rem.drop_id).is_some();
        if removed {
            self.props_dirty = true;
        }
        removed
    }

    /// Prunes drops whose client-side safety expiry elapsed (server removal normally arrives first).
    pub fn prune_expired(&mut self, now: Instant) -> usize {
        let before = self.drops.len();
        self.drops.retain(|_, entry| now < entry.expires_at);
        let removed = before - self.drops.len();
        if removed > 0 {
            self.props_dirty = true;
        }
        removed
    }

    /// Returns the closest ground drop within [`WEAPON_PICKUP_RANGE_M`] (`1.5 m`) of `local_pos`.
    #[must_use]
    pub fn nearest_in_pickup_range(&self, local_pos: [f32; 3]) -> Option<&WeaponDrop> {
        let mut best: Option<(f32, u32, &WeaponDrop)> = None;
        for entry in self.drops.values() {
            let d = americasm_proto::weapon_drops::distance_3d(local_pos, entry.drop.position);
            if d > WEAPON_PICKUP_RANGE_M {
                continue;
            }
            let replace = match best {
                None => true,
                Some((best_d, best_id, _)) => {
                    d < best_d - 1e-4 || ((d - best_d).abs() <= 1e-4 && entry.drop.id < best_id)
                }
            };
            if replace {
                best = Some((d, entry.drop.id, &entry.drop));
            }
        }
        best.map(|(_, _, drop)| drop)
    }

    /// Returns a cached [`BTreeMap`] of [`ReplicatedWorldProp`] entries for
    /// [`crate::world_props::EnginePropMirror`], rebuilding ONLY when drops mutated or
    /// `routing_bucket` changed (zero per-frame allocations when clean).
    pub fn cached_world_props(
        &mut self,
        routing_bucket: u32,
    ) -> &BTreeMap<NetEntityId, ReplicatedWorldProp> {
        if self.props_dirty || self.cached_props_bucket != Some(routing_bucket) {
            self.cached_world_props = self.to_world_props(routing_bucket);
            self.cached_props_bucket = Some(routing_bucket);
            self.props_dirty = false;
            self.world_props_rebuilds = self.world_props_rebuilds.saturating_add(1);
        }
        &self.cached_world_props
    }

    /// Number of times [`Self::cached_world_props`] rebuilt the prop map (telemetry & tests).
    #[must_use]
    pub fn world_props_rebuilds(&self) -> u64 {
        self.world_props_rebuilds
    }

    /// Builds a [`BTreeMap`] of [`ReplicatedWorldProp`] entries for [`crate::world_props::EnginePropMirror`].
    #[must_use]
    pub fn to_world_props(&self, routing_bucket: u32) -> BTreeMap<NetEntityId, ReplicatedWorldProp> {
        let mut out = BTreeMap::new();
        for entry in self.drops.values() {
            let drop = &entry.drop;
            let prop_id = NetEntityId(WEAPON_DROP_PROP_ID_BASE | (drop.id & 0x7FFF_FFFF));
            out.insert(
                prop_id,
                ReplicatedWorldProp {
                    net_id: prop_id,
                    model_hash: drop.prop_model_hash,
                    pos: drop.position,
                    heading: 0.0,
                    routing_bucket,
                    frozen: true,
                    owner_resource: "weapon_drops".to_owned(),
                    meta_json: format!(r#"{{"drop_id":{},"weapon":{}}}"#, drop.id, drop.weapon_hash),
                },
            );
        }
        out
    }

    /// Builds small 3D ground tags rendered above each active drop on the overlay.
    ///
    /// `can_pick_up` is `false` while the local player cannot take a weapon (seated in a
    /// vehicle, dead or downed): the tags still name the weapons, without the `[E]` prompt.
    #[must_use]
    pub fn to_world_texts(&self, local_pos: [f32; 3], can_pick_up: bool) -> Vec<WorldTextRender> {
        let nearest_id = if can_pick_up {
            self.nearest_in_pickup_range(local_pos).map(|d| d.id)
        } else {
            None
        };
        let mut out = Vec::with_capacity(self.drops.len());
        for entry in self.drops.values() {
            let drop = &entry.drop;
            let in_pickup_range = nearest_id == Some(drop.id);
            out.push(WorldTextRender {
                handle: WEAPON_DROP_TEXT_HANDLE_BASE | (drop.id & 0x7FFF_FFFF),
                pos: [
                    drop.position[0],
                    drop.position[1],
                    drop.position[2] + WEAPON_DROP_TAG_Z_OFFSET,
                ],
                text: format_weapon_drop_tag(drop, in_pickup_range),
                max_dist: WEAPON_DROP_TAG_DIST_M,
            });
        }
        out
    }

    /// Builds a debounced C2S drop request for the locally held weapon, or `None` if unarmed / debounced.
    pub fn try_build_drop_request(
        &mut self,
        held_weapon: u32,
        ammo: u32,
        attachments: Vec<u32>,
        now: Instant,
    ) -> Option<WeaponDropRequest> {
        if held_weapon == 0 || is_unarmed(held_weapon) || is_handheld_item(held_weapon) {
            return None;
        }
        if self
            .last_drop_req
            .is_some_and(|prev| now.saturating_duration_since(prev) < DROP_REQUEST_DEBOUNCE)
        {
            return None;
        }
        self.last_drop_req = Some(now);
        Some(WeaponDropRequest {
            weapon_hash: held_weapon,
            ammo: ammo.min(MAX_WEAPON_DROP_AMMO),
            attachments: sanitize_attachments(&attachments),
        })
    }

    /// Builds a debounced C2S pickup request for the closest ground drop within `1.5 m`.
    pub fn try_build_pickup_request(
        &mut self,
        local_pos: [f32; 3],
        now: Instant,
    ) -> Option<WeaponPickupRequest> {
        let drop_id = self.nearest_in_pickup_range(local_pos)?.id;
        if self.last_pickup_req.is_some_and(|(prev_id, prev_at)| {
            prev_id == drop_id && now.saturating_duration_since(prev_at) < PICKUP_REQUEST_DEBOUNCE
        }) {
            return None;
        }
        self.last_pickup_req = Some((drop_id, now));
        Some(WeaponPickupRequest { drop_id })
    }
}

/// Short notice shown to the player when the server refuses a pickup and the weapon stays on
/// the ground.
#[must_use]
pub const fn pickup_denied_notice(reason: WeaponPickupDeniedReason) -> &'static str {
    match reason {
        WeaponPickupDeniedReason::NotSaved => "Pickup failed. Try again.",
        WeaponPickupDeniedReason::InVehicle => "Leave the vehicle to pick this up.",
    }
}

/// Formats the small 3D ground tag shown above a dropped weapon.
#[must_use]
pub fn format_weapon_drop_tag(drop: &WeaponDrop, in_pickup_range: bool) -> String {
    let name = crate::world_sync::weapon_hud_display_name(drop.weapon_hash);
    match (in_pickup_range, drop.ammo > 0) {
        (true, true) => format!("[E] {name} ({})", drop.ammo),
        (true, false) => format!("[E] {name}"),
        (false, true) => format!("{name} ({})", drop.ammo),
        (false, false) => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use americasm_proto::PlayerId;
    use americasm_proto::game_weapons::{DEFAULT_PISTOL_ITEM, GTA_UNARMED_HASH};

    fn make_drop(id: u32, pos: [f32; 3], ammo: u32, ttl_ms: u32) -> WeaponDrop {
        WeaponDrop {
            id,
            weapon_hash: DEFAULT_PISTOL_ITEM,
            ammo,
            attachments: Vec::new(),
            position: pos,
            owner: PlayerId(1),
            ttl_ms,
            prop_model_hash: americasm_proto::default_weapon_drop_prop_model(DEFAULT_PISTOL_ITEM),
        }
    }

    #[test]
    fn sync_spawn_remove_and_expiry_manage_props_and_tags() {
        let mut st = WeaponDropClientState::new();
        let t0 = Instant::now();
        st.apply_sync(
            WeaponDropSyncChunk {
                clear_existing: true,
                drops: vec![
                    make_drop(1, [10.0, 20.0, 5.0], 36, 5_000),
                    make_drop(2, [15.0, 20.0, 5.0], 0, 5_000),
                ],
            },
            t0,
        );
        assert_eq!(st.len(), 2);

        let props = st.to_world_props(0);
        assert_eq!(props.len(), 2);
        let texts = st.to_world_texts([10.5, 20.0, 5.0], true);
        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0].text, "[E] KALINGA .50 (36)");
        assert_eq!(texts[1].text, "KALINGA .50");

        assert!(st.apply_remove(WeaponDropRemove {
            drop_id: 1,
            reason: americasm_proto::WeaponDropRemoveReason::PickedUp,
            picker_id: PlayerId(2),
        }));
        assert_eq!(st.len(), 1);

        // Client-side safety expiry after TTL + grace.
        assert_eq!(st.prune_expired(t0 + Duration::from_secs(8)), 1);
        assert!(st.is_empty());
    }

    #[test]
    fn pickup_selects_nearest_within_1_5m_and_debounces_requests() {
        let mut st = WeaponDropClientState::new();
        let t0 = Instant::now();
        st.apply_spawn(make_drop(1, [0.0, 0.0, 0.0], 12, 60_000), t0);
        st.apply_spawn(make_drop(2, [1.2, 0.0, 0.0], 24, 60_000), t0);

        // Outside 1.5 m -> None.
        assert_eq!(st.try_build_pickup_request([3.0, 0.0, 0.0], t0), None);
        // Closest to drop 2 (0.2 m vs 1.0 m).
        assert_eq!(
            st.try_build_pickup_request([1.0, 0.0, 0.0], t0),
            Some(WeaponPickupRequest { drop_id: 2 })
        );
        // Immediate repeat is debounced.
        assert_eq!(
            st.try_build_pickup_request([1.0, 0.0, 0.0], t0 + Duration::from_millis(50)),
            None
        );
        // After debounce window, allowed again.
        assert_eq!(
            st.try_build_pickup_request([1.0, 0.0, 0.0], t0 + Duration::from_millis(300)),
            Some(WeaponPickupRequest { drop_id: 2 })
        );
    }

    #[test]
    fn drop_request_rejects_unarmed_and_debounces() {
        let mut st = WeaponDropClientState::new();
        let t0 = Instant::now();
        assert_eq!(st.try_build_drop_request(0, 10, Vec::new(), t0), None);
        assert_eq!(
            st.try_build_drop_request(GTA_UNARMED_HASH, 10, Vec::new(), t0),
            None
        );
        let req = st
            .try_build_drop_request(DEFAULT_PISTOL_ITEM, 40, vec![0x55], t0)
            .expect("valid firearm drop");
        assert_eq!(req.weapon_hash, DEFAULT_PISTOL_ITEM);
        assert_eq!(req.ammo, 40);
        assert_eq!(req.attachments, vec![0x55]);
        assert_eq!(
            st.try_build_drop_request(
                DEFAULT_PISTOL_ITEM,
                40,
                Vec::new(),
                t0 + Duration::from_millis(100)
            ),
            None
        );
    }

    #[test]
    fn cached_world_props_rebuilds_only_when_dirty_or_bucket_changes() {
        let mut st = WeaponDropClientState::new();
        let t0 = Instant::now();
        st.apply_spawn(make_drop(1, [1.0, 2.0, 3.0], 24, 60_000), t0);

        assert_eq!(st.cached_world_props(0).len(), 1);
        assert_eq!(st.world_props_rebuilds(), 1);

        // Repeated per-frame reads on the same bucket must reuse the cached map without rebuilding.
        for _ in 0..10 {
            assert_eq!(st.cached_world_props(0).len(), 1);
        }
        assert_eq!(st.world_props_rebuilds(), 1);

        // Bucket change invalidates the cache once.
        assert_eq!(st.cached_world_props(3).len(), 1);
        assert_eq!(st.world_props_rebuilds(), 2);
        assert_eq!(st.cached_world_props(3).len(), 1);
        assert_eq!(st.world_props_rebuilds(), 2);

        // Removing a drop dirties the cache and rebuilds once on next read.
        assert!(st.apply_remove(WeaponDropRemove {
            drop_id: 1,
            reason: americasm_proto::WeaponDropRemoveReason::PickedUp,
            picker_id: PlayerId(2),
        }));
        assert!(st.cached_world_props(3).is_empty());
        assert_eq!(st.world_props_rebuilds(), 3);
    }

    #[test]
    fn pickup_prompt_is_hidden_while_the_player_cannot_pick_up() {
        let mut st = WeaponDropClientState::new();
        st.apply_spawn(make_drop(1, [10.0, 20.0, 5.0], 36, 5_000), Instant::now());

        // On foot next to the drop: the tag carries the pickup key.
        let on_foot = st.to_world_texts([10.5, 20.0, 5.0], true);
        assert_eq!(on_foot.len(), 1);
        assert!(on_foot[0].text.starts_with("[E] "), "{}", on_foot[0].text);

        // Seated in a car at the same spot: the weapon is still named, without the key.
        let seated = st.to_world_texts([10.5, 20.0, 5.0], false);
        assert_eq!(seated.len(), 1);
        assert!(!seated[0].text.contains("[E]"), "{}", seated[0].text);
        assert_eq!(seated[0].text, on_foot[0].text.trim_start_matches("[E] "));
    }

    #[test]
    fn pickup_denied_notices_are_short_plain_sentences() {
        for reason in [
            WeaponPickupDeniedReason::NotSaved,
            WeaponPickupDeniedReason::InVehicle,
        ] {
            let text = pickup_denied_notice(reason);
            assert!(!text.is_empty() && text.len() <= 40, "{text}");
            assert!(text.ends_with('.'));
        }
        assert_ne!(
            pickup_denied_notice(WeaponPickupDeniedReason::NotSaved),
            pickup_denied_notice(WeaponPickupDeniedReason::InVehicle)
        );
    }
}

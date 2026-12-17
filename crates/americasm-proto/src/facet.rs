//! Sync registry (`V4_FACETS`): one table row per synced piece of engine state and one change
//! message, [`FacetDelta`], carried by `ReliableMsg::Facets` (and `UnreliableMsg::Facets` for
//! later high-rate facets). A new synced thing is a row here plus a read and a write function in
//! the client; the server's authority, validation, store, relay and late replay are shared.
//!
//! Not for continuous motion (snapshots) and not a replacement for state bags (script values).
//! Large state is split by the facet into independent sub-keys, never reassembled from chunks.

use crate::types::{NetEntityId, PlayerId};

/// Stable facet id. Never reused.
pub type FacetId = u16;

/// Largest payload of one delta, so one delta plus headers always fits a packet.
pub const FACET_MAX_PAYLOAD: usize = 960;
/// Most deltas in one `Facets` message.
pub const MAX_FACETS_PER_MSG: usize = 32;
/// Senders split batches so one message stays under this many encoded bytes.
pub const FACET_BATCH_BYTES: usize = 1000;
/// Server convar listing facet names to drop (comma or space separated): the kill switch.
pub const DISABLED_FACETS_CONVAR: &str = "sync_disabled_facets";

/// What a delta is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FacetTarget {
    Player(PlayerId),
    Entity(NetEntityId),
    /// A stable hash of a world object (for example model hash and quantised position).
    World(u64),
}

/// One change: `payload` is the new value of `(target, facet, sub)`; empty means back to default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FacetDelta {
    pub target: FacetTarget,
    pub facet: FacetId,
    pub sub: u16,
    /// The sender's view of the target's lease epoch (0 for Player and World targets).
    pub epoch: u32,
    /// Client to server: the sender's own counter per key. Server to client: the server's.
    pub seq: u32,
    pub payload: Vec<u8>,
}

impl FacetDelta {
    /// Encoded size in a `Facets` message.
    pub fn wire_len(&self) -> usize {
        let target = match self.target {
            FacetTarget::Player(_) => 2,
            FacetTarget::Entity(_) => 4,
            FacetTarget::World(_) => 8,
        };
        1 + target + 2 + 2 + 4 + 4 + 2 + self.payload.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    Player,
    Entity,
    World,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FacetKind {
    /// Last value kept by the server and replayed to late viewers.
    State,
    /// Relayed once, never stored.
    Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merge {
    Replace,
    /// One-way bits (for example "broken"): a client can set bits, never clear them.
    BitOr,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Authority {
    /// The target is the sender.
    SelfPlayer,
    /// The entity's owner or its seated driver, in the same routing bucket.
    LeaseOwner,
    /// Anyone within `radius_m` of the target.
    Nearby { radius_m: f32 },
    /// Clients are refused.
    ServerOnly,
}

pub struct FacetSpec {
    pub id: FacetId,
    /// For logs and the kill switch.
    pub name: &'static str,
    pub target: TargetKind,
    pub kind: FacetKind,
    pub merge: Merge,
    pub authority: Authority,
    pub max_bytes: u16,
    pub max_subs: u16,
    /// Per `(sender, target, sub)`.
    pub min_interval_ms: u16,
    /// Per sender: bytes per second, with twice that as burst.
    pub budget_bps: u32,
    /// The client rewrites its engine state when the engine changes it under us.
    pub reassert: bool,
    /// Pure decode and range check of one payload; the empty payload is checked by the caller.
    pub validate: fn(sub: u16, payload: &[u8]) -> bool,
}

/// Dents (`vehicle_deform`): sub = block of 64 cage points.
pub const FACET_VEH_DEFORM: FacetId = 1;

/// The registry. Ids are stable; append only.
pub static FACETS: &[FacetSpec] = &[FacetSpec {
    id: FACET_VEH_DEFORM,
    name: "veh.deform",
    target: TargetKind::Entity,
    kind: FacetKind::State,
    merge: Merge::Replace,
    authority: Authority::LeaseOwner,
    max_bytes: crate::vehicle_deform::MAX_BLOCK_BYTES as u16,
    max_subs: crate::vehicle_deform::MAX_DEFORM_BLOCKS as u16,
    min_interval_ms: 400,
    budget_bps: 4096,
    reassert: true,
    validate: crate::vehicle_deform::validate_block,
}];

/// The row for `id`.
pub fn spec(id: FacetId) -> Option<&'static FacetSpec> {
    FACETS.iter().find(|s| s.id == id)
}

impl FacetSpec {
    /// Whether `d` fits this row's target kind, size, sub range and value checks.
    pub fn accepts(&self, d: &FacetDelta) -> bool {
        let kind_ok = matches!(
            (self.target, d.target),
            (TargetKind::Player, FacetTarget::Player(_))
                | (TargetKind::Entity, FacetTarget::Entity(_))
                | (TargetKind::World, FacetTarget::World(_))
        );
        kind_ok
            && d.payload.len() <= usize::from(self.max_bytes)
            && d.sub < self.max_subs
            && (d.payload.is_empty() || (self.validate)(d.sub, &d.payload))
    }
}

/// Splits `deltas` into messages of at most [`MAX_FACETS_PER_MSG`] deltas and
/// [`FACET_BATCH_BYTES`] encoded bytes each.
pub fn batches(deltas: Vec<FacetDelta>) -> Vec<Vec<FacetDelta>> {
    let mut out: Vec<Vec<FacetDelta>> = Vec::new();
    let mut bytes = 0;
    for d in deltas {
        let len = d.wire_len();
        match out.last_mut() {
            Some(last) if last.len() < MAX_FACETS_PER_MSG && bytes + len <= FACET_BATCH_BYTES => {
                bytes += len;
                last.push(d);
            }
            _ => {
                bytes = len;
                out.push(vec![d]);
            }
        }
    }
    out
}

/// Whether the facet `name` is listed in the kill-switch value `disabled`.
pub fn is_disabled(disabled: &str, name: &str) -> bool {
    disabled
        .split(|c: char| c == ',' || c.is_whitespace())
        .any(|n| n == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facet_table_ids_are_unique_and_rows_fit_a_packet() {
        for (i, a) in FACETS.iter().enumerate() {
            assert!(usize::from(a.max_bytes) <= FACET_MAX_PAYLOAD, "{}", a.name);
            assert!(FACETS[i + 1..].iter().all(|b| b.id != a.id && b.name != a.name));
            assert!(std::ptr::eq(spec(a.id).unwrap(), a));
        }
        assert!(spec(0).is_none());
    }

    #[test]
    fn batches_stay_under_the_size_and_count_caps() {
        let d = |n: usize| FacetDelta {
            target: FacetTarget::Entity(NetEntityId(5)),
            facet: FACET_VEH_DEFORM,
            sub: 0,
            epoch: 1,
            seq: 1,
            payload: vec![0; n],
        };
        let out = batches(vec![d(386), d(386), d(386), d(0), d(0)]);
        assert_eq!(out.iter().map(Vec::len).collect::<Vec<_>>(), vec![2, 3]);
        assert!(out.iter().all(|b| b.iter().map(FacetDelta::wire_len).sum::<usize>()
            <= FACET_BATCH_BYTES));
        assert_eq!(batches((0..40).map(|_| d(0)).collect()).len(), 2);
        assert!(batches(Vec::new()).is_empty());
    }

    #[test]
    fn spec_rejects_wrong_target_kind_oversize_and_bad_subs() {
        let s = spec(FACET_VEH_DEFORM).unwrap();
        let mut d = FacetDelta {
            target: FacetTarget::Entity(NetEntityId(5)),
            facet: FACET_VEH_DEFORM,
            sub: 0,
            epoch: 0,
            seq: 1,
            payload: Vec::new(),
        };
        assert!(s.accepts(&d), "empty payload is a reset");
        d.target = FacetTarget::Player(PlayerId(3));
        assert!(!s.accepts(&d));
        d.target = FacetTarget::World(7);
        assert!(!s.accepts(&d));
        d.target = FacetTarget::Entity(NetEntityId(5));
        d.sub = s.max_subs;
        assert!(!s.accepts(&d));
        d.sub = 0;
        d.payload = vec![0; usize::from(s.max_bytes) + 1];
        assert!(!s.accepts(&d));
        d.payload = vec![1, 2, 3];
        assert!(!s.accepts(&d), "value check runs");
    }

    #[test]
    fn kill_switch_matches_whole_names() {
        assert!(is_disabled("veh.deform", "veh.deform"));
        assert!(is_disabled("world.prop, veh.deform", "veh.deform"));
        assert!(!is_disabled("veh.deformx", "veh.deform"));
        assert!(!is_disabled("", "veh.deform"));
    }
}

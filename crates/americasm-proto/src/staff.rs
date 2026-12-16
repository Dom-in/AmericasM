//! Staff states that `americasm-admin` / `americasm-admin-menu` set on a player's bag:
//! `admin:frozen`, `admin:noclip` and `admin:spectate`. The server owns these keys; the
//! client acts on them (freeze the ped, free flight, follow camera) and the server hides
//! noclip and spectating staff from everyone else.

use crate::state_bag::{BagTarget, BagValue, StateBagStore};
use crate::types::PlayerId;

pub const FROZEN_KEY: &str = "admin:frozen";
pub const NOCLIP_KEY: &str = "admin:noclip";
pub const SPECTATE_KEY: &str = "admin:spectate";

/// One player's staff states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaffBags {
    pub frozen: bool,
    pub noclip: bool,
    /// The player being watched.
    pub spectate: Option<PlayerId>,
}

impl StaffBags {
    /// Noclip or spectate: a staff camera, hidden from other players.
    pub fn camera_active(&self) -> bool {
        self.noclip || self.spectate.is_some()
    }
}

fn truthy(v: Option<&BagValue>) -> bool {
    match v {
        Some(BagValue::Bool(b)) => *b,
        Some(BagValue::Int(i)) => *i != 0,
        _ => false,
    }
}

fn player_id(v: Option<&BagValue>) -> Option<PlayerId> {
    let raw = match v {
        Some(BagValue::Int(i)) => *i,
        Some(BagValue::Float(f)) if f.is_finite() && f.fract() == 0.0 => *f as i64,
        _ => return None,
    };
    u16::try_from(raw).ok().filter(|&id| id > 0).map(PlayerId)
}

/// Reads `player`'s staff states from the bag store.
pub fn staff_bags(store: &StateBagStore, player: PlayerId) -> StaffBags {
    let target = BagTarget::Player(player);
    StaffBags {
        frozen: truthy(store.get(target, FROZEN_KEY)),
        noclip: truthy(store.get(target, NOCLIP_KEY)),
        spectate: player_id(store.get(target, SPECTATE_KEY)).filter(|&t| t != player),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_admin_keys() {
        let mut store = StateBagStore::default();
        let me = PlayerId(3);
        assert_eq!(staff_bags(&store, me), StaffBags::default());
        let t = BagTarget::Player(me);
        store.apply_authoritative(t, FROZEN_KEY, BagValue::Bool(true), true);
        store.apply_authoritative(t, NOCLIP_KEY, BagValue::Bool(true), true);
        store.apply_authoritative(t, SPECTATE_KEY, BagValue::Int(7), true);
        let b = staff_bags(&store, me);
        assert!(b.frozen && b.noclip && b.camera_active());
        assert_eq!(b.spectate, Some(PlayerId(7)));
        // Off values, a float id and nonsense.
        store.apply_authoritative(t, SPECTATE_KEY, BagValue::Int(0), true);
        assert_eq!(staff_bags(&store, me).spectate, None);
        store.apply_authoritative(t, SPECTATE_KEY, BagValue::Float(9.0), true);
        assert_eq!(staff_bags(&store, me).spectate, Some(PlayerId(9)));
        store.apply_authoritative(t, SPECTATE_KEY, BagValue::Int(3), true);
        assert_eq!(staff_bags(&store, me).spectate, None, "not yourself");
        store.apply_authoritative(t, SPECTATE_KEY, BagValue::Int(70_000), true);
        assert_eq!(staff_bags(&store, me).spectate, None);
        store.apply_authoritative(t, NOCLIP_KEY, BagValue::Bool(false), true);
        assert!(!staff_bags(&store, me).camera_active());
        // Someone else's bag is not ours.
        assert_eq!(staff_bags(&store, PlayerId(4)), StaffBags::default());
    }
}

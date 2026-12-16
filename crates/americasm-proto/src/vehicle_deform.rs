//! Dents on other players' cars (`V4_VEHICLE_DEFORM`).
//!
//! The engine keeps a car's dents as a cage of up to [`MAX_DEFORM_POINTS`] points in the car's own
//! frame; the body mesh follows how far each point moved from the model's rest shape. The game
//! that drives a car sends the points that moved, as millimetre offsets from the rest shape, on
//! [`EVENT_LMP3_VEHICLE_DEFORM`]. The server keeps the latest offsets per car (for late joiners)
//! and forwards each event to the players who see the car; their copies take the same shape.
//!
//! Offsets are absolute, not impacts, so applying one twice changes nothing.
//!
//! Plain functions, tested without the game.

use std::collections::BTreeMap;

use crate::types::{MAX_EVENT_PAYLOAD_LEN, NetEntityId};

/// Driver -> server report and server -> viewer forward.
pub const EVENT_LMP3_VEHICLE_DEFORM: &str = "__americasm:lmp3:veh_deform";

/// Largest cage the engine has room for (its GPU slot size).
pub const MAX_DEFORM_POINTS: u16 = 1536;
/// Points per event: `9 + 8 * 100 = 809` bytes, under [`MAX_EVENT_PAYLOAD_LEN`].
pub const MAX_DEFORM_POINTS_PER_EVENT: usize = 100;

const HEADER_LEN: usize = 9;
const POINT_LEN: usize = 8;

/// What an event does to the car's offsets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DeformKind {
    /// Set these points; the rest stay as they are. A zero offset puts a point back.
    #[default]
    Set = 0,
    /// Forget every offset, then set these points (the first event of a full resend).
    Replace = 1,
    /// The car was repaired: no offsets at all. Carries no points.
    Clear = 2,
}

/// One cage point and how far it moved from the rest shape, in millimetres (car frame).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DeformPoint {
    pub index: u16,
    pub offset_mm: [i16; 3],
}

/// One deformation event.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VehicleDeformWire {
    pub net_id: NetEntityId,
    pub kind: DeformKind,
    /// Cage size in the sender's game; a copy with another size is a different model.
    pub point_count: u16,
    pub points: Vec<DeformPoint>,
}

impl VehicleDeformWire {
    /// `net_id u32 | kind u8 | point_count u16 | n u16 | n x (index u16, dx i16, dy i16, dz i16)`.
    pub fn encode(&self) -> Vec<u8> {
        let n = self.points.len().min(MAX_DEFORM_POINTS_PER_EVENT);
        let mut out = Vec::with_capacity(HEADER_LEN + n * POINT_LEN);
        out.extend_from_slice(&self.net_id.raw().to_le_bytes());
        out.push(self.kind as u8);
        out.extend_from_slice(&self.point_count.to_le_bytes());
        out.extend_from_slice(&(n as u16).to_le_bytes());
        for p in &self.points[..n] {
            out.extend_from_slice(&p.index.to_le_bytes());
            for v in p.offset_mm {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        debug_assert!(out.len() <= MAX_EVENT_PAYLOAD_LEN);
        out
    }

    /// Checked decode: `None` for anything malformed, out of range or with trailing bytes.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < HEADER_LEN || bytes.len() > MAX_EVENT_PAYLOAD_LEN {
            return None;
        }
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let net_id = NetEntityId(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        let kind = match bytes[4] {
            0 => DeformKind::Set,
            1 => DeformKind::Replace,
            2 => DeformKind::Clear,
            _ => return None,
        };
        let point_count = u16_at(5);
        let n = usize::from(u16_at(7));
        if !net_id.is_valid()
            || point_count > MAX_DEFORM_POINTS
            || n > MAX_DEFORM_POINTS_PER_EVENT
            || (kind == DeformKind::Clear && n != 0)
            || bytes.len() != HEADER_LEN + n * POINT_LEN
        {
            return None;
        }
        let mut points = Vec::with_capacity(n);
        for k in 0..n {
            let at = HEADER_LEN + k * POINT_LEN;
            let index = u16_at(at);
            if index >= point_count {
                return None;
            }
            let v = |j: usize| u16_at(at + 2 + j * 2) as i16;
            points.push(DeformPoint {
                index,
                offset_mm: [v(0), v(1), v(2)],
            });
        }
        Some(Self {
            net_id,
            kind,
            point_count,
            points,
        })
    }
}

/// The offsets a car has now (server copy for late joiners, client copy for its game's car).
/// Only points that moved are kept.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VehicleDeformState {
    pub point_count: u16,
    pub offsets: BTreeMap<u16, [i16; 3]>,
}

impl VehicleDeformState {
    /// Takes one event; `true` when the offsets changed.
    pub fn apply(&mut self, wire: &VehicleDeformWire) -> bool {
        let before = self.clone();
        // A different cage size is another model: what we had no longer fits.
        if wire.kind != DeformKind::Set || wire.point_count != self.point_count {
            self.offsets.clear();
        }
        self.point_count = wire.point_count;
        for p in &wire.points {
            if p.index >= self.point_count {
                continue;
            }
            if p.offset_mm == [0; 3] {
                self.offsets.remove(&p.index);
            } else {
                self.offsets.insert(p.index, p.offset_mm);
            }
        }
        *self != before
    }

    /// The whole state as events for a viewer who has nothing yet: a `Replace` first, then `Set`s.
    /// Nothing when the car has no dents.
    pub fn to_wires(&self, net_id: NetEntityId) -> Vec<VehicleDeformWire> {
        let points: Vec<DeformPoint> = self
            .offsets
            .iter()
            .map(|(&index, &offset_mm)| DeformPoint { index, offset_mm })
            .collect();
        points
            .chunks(MAX_DEFORM_POINTS_PER_EVENT)
            .enumerate()
            .map(|(i, chunk)| VehicleDeformWire {
                net_id,
                kind: if i == 0 {
                    DeformKind::Replace
                } else {
                    DeformKind::Set
                },
                point_count: self.point_count,
                points: chunk.to_vec(),
            })
            .collect()
    }
}

/// Metres to whole millimetres, clamped to `i16`; non-finite values count as no offset.
pub fn offset_to_mm(m: f32) -> i16 {
    if !m.is_finite() {
        return 0;
    }
    (m * 1000.0)
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}

/// The points of `now` that differ from `sent` (both full arrays, one entry per cage point).
/// A shorter `sent` (nothing sent yet) counts as all zero.
pub fn changed_points(sent: &[[i16; 3]], now: &[[i16; 3]]) -> Vec<DeformPoint> {
    now.iter()
        .enumerate()
        .take(usize::from(MAX_DEFORM_POINTS))
        .filter(|&(i, v)| sent.get(i).copied().unwrap_or([0; 3]) != *v)
        .map(|(i, &offset_mm)| DeformPoint {
            index: i as u16,
            offset_mm,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(index: u16, x: i16) -> DeformPoint {
        DeformPoint {
            index,
            offset_mm: [x, -x, 3],
        }
    }

    #[test]
    fn deform_wire_round_trips_and_rejects_bad_input() {
        let wire = VehicleDeformWire {
            net_id: NetEntityId(77),
            kind: DeformKind::Set,
            point_count: 64,
            points: vec![pt(0, 12), pt(63, -500)],
        };
        let bytes = wire.encode();
        assert_eq!(bytes.len(), 9 + 2 * 8);
        assert_eq!(VehicleDeformWire::decode(&bytes), Some(wire.clone()));

        let full = VehicleDeformWire {
            points: (0..64).cycle().take(MAX_DEFORM_POINTS_PER_EVENT).map(|i| pt(i, 1)).collect(),
            ..wire.clone()
        };
        assert!(full.encode().len() <= MAX_EVENT_PAYLOAD_LEN);

        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(VehicleDeformWire::decode(&trailing), None);
        assert_eq!(VehicleDeformWire::decode(&bytes[..bytes.len() - 1]), None);
        let mut bad_kind = bytes.clone();
        bad_kind[4] = 3;
        assert_eq!(VehicleDeformWire::decode(&bad_kind), None);
        let out_of_cage = VehicleDeformWire {
            points: vec![pt(64, 1)],
            ..wire.clone()
        };
        assert_eq!(VehicleDeformWire::decode(&out_of_cage.encode()), None);
        let too_big = VehicleDeformWire {
            point_count: MAX_DEFORM_POINTS + 1,
            points: vec![],
            ..wire.clone()
        };
        assert_eq!(VehicleDeformWire::decode(&too_big.encode()), None);
        let clear_with_points = VehicleDeformWire {
            kind: DeformKind::Clear,
            ..wire.clone()
        };
        assert_eq!(VehicleDeformWire::decode(&clear_with_points.encode()), None);
        let no_car = VehicleDeformWire {
            net_id: NetEntityId::NONE,
            ..wire
        };
        assert_eq!(VehicleDeformWire::decode(&no_car.encode()), None);
    }

    #[test]
    fn deform_state_keeps_moved_points_and_resends_them_whole() {
        let id = NetEntityId(5);
        let mut state = VehicleDeformState::default();
        let set = VehicleDeformWire {
            net_id: id,
            kind: DeformKind::Set,
            point_count: 300,
            points: (0..250).map(|i| pt(i, 7)).collect(),
        };
        assert!(state.apply(&set));
        assert!(!state.apply(&set), "the same offsets again change nothing");
        assert_eq!(state.offsets.len(), 250);

        // A zero offset puts a point back.
        let undo = VehicleDeformWire {
            points: vec![DeformPoint {
                index: 3,
                offset_mm: [0; 3],
            }],
            ..set.clone()
        };
        assert!(state.apply(&undo));
        assert_eq!(state.offsets.len(), 249);

        // A late joiner gets Replace first, then Sets, and ends up the same.
        let wires = state.to_wires(id);
        assert_eq!(wires.len(), 3);
        assert_eq!(wires[0].kind, DeformKind::Replace);
        assert!(wires[1..].iter().all(|w| w.kind == DeformKind::Set));
        let mut joiner = VehicleDeformState {
            point_count: 300,
            offsets: [(299u16, [1i16, 1, 1])].into_iter().collect(),
        };
        for w in &wires {
            joiner.apply(&VehicleDeformWire::decode(&w.encode()).unwrap());
        }
        assert_eq!(joiner, state);

        // Repair clears; another model size drops what no longer fits.
        let clear = VehicleDeformWire {
            net_id: id,
            kind: DeformKind::Clear,
            point_count: 300,
            points: vec![],
        };
        assert!(state.apply(&clear));
        assert!(state.offsets.is_empty() && state.to_wires(id).is_empty());
        assert!(joiner.apply(&VehicleDeformWire {
            point_count: 40,
            points: vec![pt(1, 2)],
            ..set
        }));
        assert_eq!(joiner.offsets.len(), 1);
    }

    #[test]
    fn deform_offsets_quantise_and_diff() {
        assert_eq!(offset_to_mm(0.0124), 12);
        assert_eq!(offset_to_mm(-0.0126), -13);
        assert_eq!(offset_to_mm(100.0), i16::MAX);
        assert_eq!(offset_to_mm(f32::NAN), 0);
        let now = [[0, 0, 0], [5, 0, 0], [0, 0, 0]];
        assert_eq!(
            changed_points(&[], &now),
            vec![DeformPoint {
                index: 1,
                offset_mm: [5, 0, 0]
            }]
        );
        assert!(changed_points(&now, &now).is_empty());
        let back = [[0, 0, 0]; 3];
        assert_eq!(changed_points(&now, &back).len(), 1, "a point that went back is sent");
    }
}

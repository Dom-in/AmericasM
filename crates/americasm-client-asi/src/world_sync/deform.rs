//! Engine side of dent sync (`V4_VEHICLE_DEFORM`): reads the dent cage of the car this game
//! drives and writes the server's offsets into copies of other players' cars.
//!
//! Layout from the 4.0 static RE (no live check yet): `root = deform_entity_root(car)`,
//! `frag = *(root + 0x170)` (points back to `root` at `+0x100`), `cage = *(frag + 0x118)`, null
//! until the car's first dent. The cage holds `count` float4 points in the car's frame at `+0x140`;
//! the model's rest shape is a packed float3 array at `*(cage + 0x78) + 0x40`. The body is drawn
//! from `point - rest`, and `deform_set_points` bumps the version at `+0xFC` so it is redrawn.
//! Every pointer is checked before use; nothing runs unless the three calls resolved.

use super::local_state::is_plausible_user_ptr;
use super::{read_u32_safe, read_usize_safe};
use crate::discovery::{ResolvedCombatVehicleSync, is_readable_range};
use americasm_proto::types::NetEntityId;
use americasm_proto::vehicle_deform::{
    DeformKind, MAX_DEFORM_POINTS, MAX_DEFORM_POINTS_PER_EVENT, VehicleDeformState,
    VehicleDeformWire, changed_points, offset_to_mm,
};

/// The driven car's cage is read at most this often.
pub(super) const SEND_EVERY_MS: u64 = 500;
/// Events per read: 200 points, so even a fully crushed car is out in about 4 s.
pub(super) const EVENTS_PER_SEND: usize = 2;
/// Copies are checked this often for the engine changing their dents under us.
pub(super) const RECHECK_MS: u64 = 1000;

/// What the local driver last sent for one car.
#[derive(Debug, Default)]
pub(super) struct DeformSent {
    pub key: Option<CageKey>,
    /// Offsets the server has, one entry per cage point (empty: unknown).
    pub sent: Vec<[i16; 3]>,
    /// More changed points wait for the next read.
    pub pending: bool,
    pub next_ms: u64,
}

impl DeformSent {
    /// Starts from what the server already holds for the car.
    pub fn seeded(known: Option<&VehicleDeformState>) -> Self {
        let sent = known
            .map(|s| {
                let mut v = vec![[0; 3]; usize::from(s.point_count)];
                for (&i, &off) in &s.offsets {
                    if let Some(slot) = v.get_mut(usize::from(i)) {
                        *slot = off;
                    }
                }
                v
            })
            .unwrap_or_default();
        Self {
            sent,
            ..Self::default()
        }
    }
}

/// What was written into one copy: which game car, which server change, the cage key after it.
#[derive(Debug, Default)]
pub(super) struct DeformCopy {
    pub veh_ptr: usize,
    pub rev: u32,
    pub key: Option<CageKey>,
    pub next_ms: u64,
}

/// Events that bring the server from `sent` to `now`, at most `max_events`; `true` when more
/// changed points remain. `sent` is updated for what goes out. A cage of another size (or nothing
/// known yet) starts with a `Replace`.
pub(super) fn plan_send(
    net_id: NetEntityId,
    sent: &mut Vec<[i16; 3]>,
    now: &[[i16; 3]],
    max_events: usize,
) -> (Vec<VehicleDeformWire>, bool) {
    let replace = sent.len() != now.len();
    if replace {
        *sent = vec![[0; 3]; now.len()];
    }
    let changed = changed_points(sent, now);
    let take = changed.len().min(max_events * MAX_DEFORM_POINTS_PER_EVENT);
    let wires = changed[..take]
        .chunks(MAX_DEFORM_POINTS_PER_EVENT)
        .enumerate()
        .map(|(i, chunk)| {
            for p in chunk {
                sent[usize::from(p.index)] = p.offset_mm;
            }
            VehicleDeformWire {
                net_id,
                kind: if replace && i == 0 {
                    DeformKind::Replace
                } else {
                    DeformKind::Set
                },
                point_count: now.len() as u16,
                points: chunk.to_vec(),
            }
        })
        .collect();
    (wires, take < changed.len())
}

/// The car lost its cage (repaired): one `Clear` when the server still has dents.
pub(super) fn plan_clear(net_id: NetEntityId, sent: &mut [[i16; 3]]) -> Option<VehicleDeformWire> {
    if sent.iter().all(|v| *v == [0; 3]) {
        return None;
    }
    sent.fill([0; 3]);
    Some(VehicleDeformWire {
        net_id,
        kind: DeformKind::Clear,
        point_count: sent.len() as u16,
        points: Vec::new(),
    })
}

const ROOT_FRAG_OFF: usize = 0x170;
const FRAG_ROOT_OFF: usize = 0x100;
const FRAG_CAGE_OFF: usize = 0x118;
const CAGE_DESC_OFF: usize = 0x78;
const CAGE_GROUP_OFF: usize = 0x98;
const CAGE_VERSION_OFF: usize = 0xFC;
const CAGE_COUNT_OFF: usize = 0x13C;
const CAGE_POINTS_OFF: usize = 0x140;
const DESC_REST_OFF: usize = 0x40;
const NO_GROUP: u32 = 0xFFFF;

/// Which cage a car has and its version: `(0, 0)` when it has none (never dented or repaired).
pub(super) type CageKey = (usize, u32);

struct Cage {
    at: usize,
    count: usize,
    points: usize,
    rest: usize,
}

/// The car's frag instance, or `None` when anything on the way does not check out.
unsafe fn frag_of(base: usize, cv: &ResolvedCombatVehicleSync, veh_ptr: usize) -> Option<usize> {
    let rva = cv.deform_entity_root?;
    if !is_plausible_user_ptr(veh_ptr) {
        return None;
    }
    type RootFn = unsafe extern "C" fn(*mut u8) -> *mut u8;
    // SAFETY: resolved engine call; it checks the entity type itself and returns null otherwise.
    let f: RootFn = unsafe { std::mem::transmute(base + rva) };
    let root = unsafe { f(veh_ptr as *mut u8) } as usize;
    if !is_plausible_user_ptr(root) {
        return None;
    }
    let frag = read_usize_safe(root + ROOT_FRAG_OFF).filter(|&p| is_plausible_user_ptr(p))?;
    (read_usize_safe(frag + FRAG_ROOT_OFF) == Some(root)).then_some(frag)
}

/// `Some(None)` when the car has no active cage, `None` when the memory does not check out.
fn cage_of(frag: usize) -> Option<Option<Cage>> {
    let at = read_usize_safe(frag + FRAG_CAGE_OFF)?;
    if at == 0 {
        return Some(None);
    }
    if !is_plausible_user_ptr(at) {
        return None;
    }
    if read_u32_safe(at + CAGE_GROUP_OFF)? & 0xFFFF == NO_GROUP {
        return Some(None);
    }
    let count = read_u32_safe(at + CAGE_COUNT_OFF)? as usize;
    if count == 0 || count > usize::from(MAX_DEFORM_POINTS) {
        return None;
    }
    let points = read_usize_safe(at + CAGE_POINTS_OFF)
        .filter(|&p| is_plausible_user_ptr(p) && is_readable_range(p, count * 16))?;
    let desc = read_usize_safe(at + CAGE_DESC_OFF).filter(|&p| is_plausible_user_ptr(p))?;
    let rest = read_usize_safe(desc + DESC_REST_OFF)
        .filter(|&p| is_plausible_user_ptr(p) && is_readable_range(p, count * 12))?;
    Some(Some(Cage {
        at,
        count,
        points,
        rest,
    }))
}

fn key_of(cage: Option<&Cage>) -> Option<CageKey> {
    match cage {
        None => Some((0, 0)),
        Some(c) => Some((c.at, read_u32_safe(c.at + CAGE_VERSION_OFF)?)),
    }
}

fn read_f32(addr: usize) -> f32 {
    // SAFETY: callers checked the whole array readable in `cage_of`.
    unsafe { (addr as *const f32).read_unaligned() }
}

/// The car's cage and version; changes whenever the engine dents or repairs it.
///
/// # Safety
/// Main script thread only, with a live `veh_ptr`.
pub(super) unsafe fn cage_key(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    veh_ptr: usize,
) -> Option<CageKey> {
    let frag = unsafe { frag_of(base, cv, veh_ptr) }?;
    key_of(cage_of(frag)?.as_ref())
}

/// How far each cage point moved from the rest shape, in millimetres. `None` without a cage.
///
/// # Safety
/// Main script thread only, with a live `veh_ptr`.
pub(super) unsafe fn read_offsets(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    veh_ptr: usize,
) -> Option<Vec<[i16; 3]>> {
    let frag = unsafe { frag_of(base, cv, veh_ptr) }?;
    let c = cage_of(frag)??;
    Some(
        (0..c.count)
            .map(|i| {
                let now = c.points + i * 16;
                let rest = c.rest + i * 12;
                [0, 1, 2].map(|k| offset_to_mm(read_f32(now + 4 * k) - read_f32(rest + 4 * k)))
            })
            .collect(),
    )
}

/// Gives the copy `want`'s shape: rest shape plus the offsets. Creates the cage when the copy has
/// none and there is a dent to show. Returns the cage key after the write, or `None` when it could
/// not be written (calls not resolved, model without a cage, or another cage size).
///
/// # Safety
/// Main script thread only, with a live `veh_ptr`.
pub(super) unsafe fn write_offsets(
    base: usize,
    cv: &ResolvedCombatVehicleSync,
    veh_ptr: usize,
    want: &VehicleDeformState,
) -> Option<CageKey> {
    let set_rva = cv.deform_set_points?;
    let frag = unsafe { frag_of(base, cv, veh_ptr) }?;
    let mut cage = cage_of(frag)?;
    if cage.is_none() {
        if want.offsets.is_empty() {
            return Some((0, 0));
        }
        type EnsureFn = unsafe extern "C" fn(*mut u8, *mut u8, u32) -> u8;
        // SAFETY: resolved engine call; takes its own lock and does nothing for models
        // without a cage.
        let ensure: EnsureFn = unsafe { std::mem::transmute(base + cv.deform_ensure?) };
        unsafe { ensure(frag as *mut u8, std::ptr::null_mut(), 1) };
        cage = cage_of(frag)?;
    }
    let c = cage?;
    if !want.offsets.is_empty() && c.count != usize::from(want.point_count) {
        return None;
    }
    let buf: Vec<[f32; 4]> = (0..c.count)
        .map(|i| {
            let off = want.offsets.get(&(i as u16)).copied().unwrap_or([0; 3]);
            let rest = c.rest + i * 12;
            let [x, y, z] = [0, 1, 2].map(|k| read_f32(rest + 4 * k) + f32::from(off[k]) / 1000.0);
            [x, y, z, read_f32(c.points + i * 16 + 12)]
        })
        .collect();
    type SetFn = unsafe extern "C" fn(*mut u8, *const [f32; 4], u32, i32);
    // SAFETY: resolved engine call; copies `count` points (clamped to the cage) and bumps the
    // version. Main thread only, like the engine's own callers.
    let set: SetFn = unsafe { std::mem::transmute(base + set_rva) };
    unsafe { set(c.at as *mut u8, buf.as_ptr(), 0, c.count as i32) };
    key_of(Some(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dents_go_out_in_bounded_steps_and_a_repair_clears_once() {
        let id = NetEntityId(9);
        let mut now = vec![[0i16; 3]; 300];
        for v in now.iter_mut().take(250) {
            *v = [4, -2, 1];
        }
        // Nothing known yet: Replace first, 200 points, the rest waits.
        let mut sent = Vec::new();
        let (wires, more) = plan_send(id, &mut sent, &now, EVENTS_PER_SEND);
        assert_eq!(wires.len(), 2);
        assert_eq!(wires[0].kind, DeformKind::Replace);
        assert_eq!(wires[1].kind, DeformKind::Set);
        assert!(wires.iter().all(|w| w.point_count == 300));
        assert!(more);
        let (wires, more) = plan_send(id, &mut sent, &now, EVENTS_PER_SEND);
        assert_eq!((wires.len(), wires[0].points.len(), more), (1, 50, false));
        assert_eq!(wires[0].kind, DeformKind::Set);
        assert!(plan_send(id, &mut sent, &now, EVENTS_PER_SEND).0.is_empty());

        // The server's copy ends up equal to the car.
        let mut server = VehicleDeformState::default();
        let mut replay = Vec::new();
        for w in plan_send(id, &mut replay, &now, 10).0 {
            assert!(server.apply(&w));
        }
        assert_eq!(DeformSent::seeded(Some(&server)).sent, now);

        // A repair: one Clear, then nothing.
        let clear = plan_clear(id, &mut sent).expect("server still has dents");
        assert_eq!((clear.kind, clear.point_count), (DeformKind::Clear, 300));
        assert!(plan_clear(id, &mut sent).is_none());
        assert!(server.apply(&clear) && server.offsets.is_empty());
    }

    #[test]
    fn dent_cage_calls_refuse_bad_pointers_and_unresolved_builds() {
        let cv = ResolvedCombatVehicleSync::default();
        let want = VehicleDeformState::default();
        unsafe {
            assert_eq!(cage_key(0x1000, &cv, 0x10_0000), None);
            assert_eq!(read_offsets(0x1000, &cv, 0x10_0000), None);
            assert_eq!(write_offsets(0x1000, &cv, 0x10_0000, &want), None);
        }
    }
}

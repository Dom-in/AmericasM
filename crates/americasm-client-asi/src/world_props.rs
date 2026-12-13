//! Replicated world props (`SpawnWorldProp`) as real engine objects, made the way the game makes
//! its own (build b99f876b, ported from AmericanM's `objects.rs`).
//!
//! Found on b99f876b:
//! * `object_desc_init(desc, model index, entity type)` fills a creation description (0xa0
//!   bytes: rotation rows at +0x00/+0x10/+0x20, position at +0x30, model index at +0x4c, type at
//!   +0x60, population kind at +0x8c). `object_create_from_desc(desc)` makes the object and
//!   returns it. The game's own spawn clears bit 0 of +0x91 before that call, and then adds the
//!   object to the world with the same call as a new ped (`ped_post_create(entity, 0, 0)`).
//! * `object_delete(object, 1)` takes the object apart now. Without the `1` the game may park it
//!   in a ring of objects to reuse, where it stays standing (seen in a game test).
//! * Objects live in the pool behind the `object_pool` global (entity type 4). An entity handle
//!   is its pool slot (17 bits), type (5) and the slot's generation (10). A handle is good while
//!   the slot's word in the pool's flags (`[pool+0x28]`) has that generation from bit 17 on and
//!   all of the pool's "used" bits (`[pool+0x30]`).
//!
//! A prop is made when the local player comes within [`SHOW_WITHIN_M`] of it, kept where the
//! server has it (put back when knocked more than [`DRIFT_M`] away), and deleted when the server
//! drops it or the player goes past [`HIDE_BEYOND_M`]. Model loading goes through the game's
//! model streaming request by model index, asked again every [`ASK_EVERY`] for at most
//! [`MAX_ASKS`] times.

#![deny(unsafe_op_in_unsafe_fn)]

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use americasm_proto::NetEntityId;

use crate::discovery::{ResolvedWorld3dSync, ResolvedWorldSync};
use crate::world_sync::{
    ENTITY_HANDLE_OFF, MODEL_TYPE_PED, MODEL_TYPE_VEHICLE, ReplicatedWorldProp,
    engine_get_model_info_from_hash, engine_have_assets_loaded, engine_request_vehicle_model,
    engine_set_ped_pos, is_plausible_user_ptr, read_entity_pos, read_u8_safe, read_u32_safe,
    read_u64_safe,
};

/// Props closer than this are made.
pub const SHOW_WITHIN_M: f32 = 150.0;
/// Props farther than this are deleted again (more than [`SHOW_WITHIN_M`], so a player at the
/// edge does not make and delete one every tick).
pub const HIDE_BEYOND_M: f32 = 180.0;
/// How far an object may be from the server's position before it is put back.
pub const DRIFT_M: f32 = 0.25;
/// How often a model that is not loaded is asked for again, and at most how often.
pub const ASK_EVERY: Duration = Duration::from_secs(2);
pub const MAX_ASKS: u32 = 30;
/// Consecutive creation failures allowed for the same prop and model.
pub const MAX_TRIES: u32 = 3;
/// How often made objects are checked against the server's positions.
const CHECK_EVERY: Duration = Duration::from_millis(500);

const ENTITY_TYPE_OBJECT: u32 = 4;
const DESC_POSITION: usize = 0x30;
const DESC_POPULATION: usize = 0x8c;
const DESC_FLAGS: usize = 0x91;
/// A script's own population kind, which the game leaves alone (the default, 0xd, is ambient:
/// counted against a budget and removed as the game likes).
const POPULATION_SCRIPT: u16 = 7;
const MODEL_INFO_TYPE_OFF: usize = 0x99;
const MODEL_TYPE_MASK: u8 = 0x07;
/// Bit 0 of an object's +0xb0: the game is about to free it.
const GOING_OFF: usize = 0xb0;
const POOL_FLAGS_OFF: usize = 0x28;
const POOL_USED_OFF: usize = 0x30;

/// The right, forward and up rows of a matrix turned by `heading` radians about Z.
pub fn heading_rows(heading: f32) -> [[f32; 4]; 3] {
    let (s, c) = if heading.is_finite() {
        heading.sin_cos()
    } else {
        (0.0, 1.0)
    };
    [[c, s, 0.0, 0.0], [-s, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]
}

/// Whether `handle` still names the object it was given for: `word` is its slot's word in the
/// pool's flags, `used` the pool's "used" bits.
pub fn handle_good(handle: u32, word: u32, used: u32) -> bool {
    (word >> 17) & 0x3ff == handle >> 22 && word & used == used
}

/// Planar-and-height distance between two points.
pub fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// What to do about a model that is not loaded yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    First,
    Again,
    GiveUp,
    Wait,
}

/// The models asked for, by model index: when last and how often.
#[derive(Debug, Default)]
pub struct Asks(HashMap<u32, (Instant, u32)>);

impl Asks {
    /// Whether to ask for `model` now: once every [`ASK_EVERY`] until loaded, at most
    /// [`MAX_ASKS`] times. `GiveUp` comes once.
    pub fn due(&mut self, model: u32, now: Instant) -> Ask {
        let Some((last, times)) = self.0.get_mut(&model) else {
            self.0.insert(model, (now, 1));
            return Ask::First;
        };
        if *times > MAX_ASKS || now.saturating_duration_since(*last) < ASK_EVERY {
            return Ask::Wait;
        }
        *last = now;
        *times += 1;
        if *times > MAX_ASKS {
            Ask::GiveUp
        } else {
            Ask::Again
        }
    }

    /// `model` loaded: forget it.
    pub fn loaded(&mut self, model: u32) {
        self.0.remove(&model);
    }
}

#[derive(Debug)]
struct Shown {
    object: usize,
    handle: u32,
    heading: f32,
}

/// The engine objects made for the server's world props.
#[derive(Debug, Default)]
pub struct EnginePropMirror {
    shown: BTreeMap<NetEntityId, Shown>,
    // Model hash and consecutive creation failures for each prop.
    failures: HashMap<NetEntityId, (u64, u32)>,
    asks: Asks,
    last_check: Option<Instant>,
}

impl EnginePropMirror {
    /// How many props stand in the world as engine objects.
    pub fn len(&self) -> usize {
        self.shown.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    fn begin_check(
        &mut self,
        props: &BTreeMap<NetEntityId, ReplicatedWorldProp>,
        now: Instant,
    ) -> bool {
        if props.is_empty() {
            self.failures.clear();
            if self.shown.is_empty() {
                return false;
            }
        }
        if self
            .last_check
            .is_some_and(|t| now.saturating_duration_since(t) < CHECK_EVERY)
        {
            return false;
        }
        self.last_check = Some(now);

        self.failures
            .retain(|id, (model, _)| props.get(id).is_some_and(|prop| prop.model_hash == *model));
        true
    }

    fn spawn_budget(
        failures: &mut HashMap<NetEntityId, (u64, u32)>,
        id: NetEntityId,
        model_hash: u64,
    ) -> Option<&mut u32> {
        let entry = failures.entry(id).or_insert((model_hash, 0));
        if entry.0 != model_hash {
            *entry = (model_hash, 0);
        }
        (entry.1 < MAX_TRIES).then_some(&mut entry.1)
    }

    fn record_creation(failures: &mut u32, handle: Option<u32>) {
        if handle.is_some() {
            *failures = 0;
        } else {
            *failures += 1;
        }
    }

    /// Makes, keeps in place and deletes engine objects to match `props`.
    ///
    /// # Safety
    /// On the game's main script thread with the world running and `base` the game image.
    pub unsafe fn tick(
        &mut self,
        base: usize,
        ws: &ResolvedWorldSync,
        w3d: &ResolvedWorld3dSync,
        props: &BTreeMap<NetEntityId, ReplicatedWorldProp>,
        local_pos: [f32; 3],
        now: Instant,
    ) {
        let (Some(_), Some(_), Some(_), Some(_)) = (
            w3d.object_desc_init,
            w3d.object_create_from_desc,
            w3d.object_delete,
            w3d.object_pool,
        ) else {
            return;
        };
        if !self.begin_check(props, now) {
            return;
        }

        // Gone from the server, or far away: delete ours.
        let drop: Vec<NetEntityId> = self
            .shown
            .keys()
            .filter(|id| {
                props
                    .get(id)
                    .is_none_or(|p| dist(p.pos, local_pos) > HIDE_BEYOND_M)
            })
            .copied()
            .collect();
        for id in drop {
            if let Some(o) = self.shown.remove(&id) {
                let how = unsafe { delete_object(base, w3d, &o) };
                crate::diag_log::log("world_prop_removed", &format!("net_id={id:?} {how}"));
            }
        }

        for (&id, prop) in props {
            if let Some(o) = self.shown.get_mut(&id) {
                if !object_alive(base, w3d, o) {
                    self.shown.remove(&id);
                    crate::diag_log::log(
                        "world_prop_lost",
                        &format!("net_id={id:?}: the game deleted it; made again"),
                    );
                    continue;
                }
                if read_u8_safe(o.object + GOING_OFF).is_some_and(|b| b & 1 != 0) {
                    continue;
                }
                let at = read_entity_pos(o.object);
                if at.is_none_or(|a| dist(a, prop.pos) > DRIFT_M) || o.heading != prop.heading {
                    unsafe {
                        face(o.object, prop.heading);
                        engine_set_ped_pos(base, ws, o.object, prop.pos, false, true);
                    }
                    o.heading = prop.heading;
                }
                continue;
            }
            if dist(prop.pos, local_pos) > SHOW_WITHIN_M {
                continue;
            }
            let Some(failures) = Self::spawn_budget(&mut self.failures, id, prop.model_hash) else {
                continue;
            };
            let Some((info, model_index, _)) =
                (unsafe { engine_get_model_info_from_hash(base, ws, prop.model_hash) })
            else {
                *failures = MAX_TRIES;
                crate::diag_log::log(
                    "world_prop_no_model",
                    &format!(
                        "net_id={id:?} model=0x{:016x}: not in this game",
                        prop.model_hash
                    ),
                );
                continue;
            };
            let model_type =
                read_u8_safe(info + MODEL_INFO_TYPE_OFF).unwrap_or(0) & MODEL_TYPE_MASK;
            if model_type == MODEL_TYPE_PED || model_type == MODEL_TYPE_VEHICLE {
                *failures = MAX_TRIES;
                crate::diag_log::log(
                    "world_prop_no_model",
                    &format!(
                        "net_id={id:?} model=0x{:016x}: a ped or vehicle model (type {model_type})",
                        prop.model_hash
                    ),
                );
                continue;
            }
            if !unsafe { engine_have_assets_loaded(base, ws, model_index) } {
                match self.asks.due(model_index, now) {
                    Ask::First | Ask::Again => unsafe {
                        engine_request_vehicle_model(base, ws, model_index)
                    },
                    Ask::GiveUp => crate::diag_log::log(
                        "world_prop_model_timeout",
                        &format!(
                            "model=0x{:016x} not loaded after {MAX_ASKS} requests",
                            prop.model_hash
                        ),
                    ),
                    Ask::Wait => {}
                }
                continue;
            }
            self.asks.loaded(model_index);
            let object =
                unsafe { create_object(base, w3d, ws, model_index, prop.pos, prop.heading) };
            let handle = read_u32_safe(object + ENTITY_HANDLE_OFF).filter(|_| object != 0);
            Self::record_creation(failures, handle);
            let Some(handle) = handle else {
                crate::diag_log::log(
                    "world_prop_create_failed",
                    &format!("net_id={id:?} model=0x{:016x}", prop.model_hash),
                );
                continue;
            };
            crate::diag_log::log(
                "world_prop_made",
                &format!(
                    "net_id={id:?} model=0x{:016x} index=0x{model_index:x} handle=0x{handle:08x} pos=[{:.1},{:.1},{:.1}]",
                    prop.model_hash, prop.pos[0], prop.pos[1], prop.pos[2]
                ),
            );
            self.shown.retain(|_, o| o.object != object);
            self.shown.insert(
                id,
                Shown {
                    object,
                    handle,
                    heading: prop.heading,
                },
            );
        }
    }

    /// Deletes every object made here (leaving the server, detaching).
    ///
    /// # Safety
    /// As [`Self::tick`].
    pub unsafe fn remove_all(&mut self, base: usize, w3d: &ResolvedWorld3dSync) {
        for (_, o) in std::mem::take(&mut self.shown) {
            let _ = unsafe { delete_object(base, w3d, &o) };
        }
        self.failures.clear();
        self.asks = Asks::default();
        self.last_check = None;
    }

    /// Forgets the objects without touching the game (its world is gone).
    pub fn forget_all(&mut self) {
        *self = Self::default();
    }
}

/// Whether the object we made is still ours: it holds the handle it had, and the pool has not
/// freed or reused the slot.
fn object_alive(base: usize, w3d: &ResolvedWorld3dSync, o: &Shown) -> bool {
    if read_u32_safe(o.object + ENTITY_HANDLE_OFF) != Some(o.handle) {
        return false;
    }
    let Some(pool_rva) = w3d.object_pool else {
        return false;
    };
    let word = || {
        let pool = crate::runtime::untag_ptr(read_u64_safe(base + pool_rva)?);
        if !is_plausible_user_ptr(pool) {
            return None;
        }
        let flags = crate::runtime::untag_ptr(read_u64_safe(pool + POOL_FLAGS_OFF)?);
        if !is_plausible_user_ptr(flags) {
            return None;
        }
        let word = read_u32_safe(flags + (o.handle & 0x1_ffff) as usize * 4)?;
        Some((word, read_u32_safe(pool + POOL_USED_OFF)?))
    };
    word().is_some_and(|(word, used)| handle_good(o.handle, word, used))
}

/// Turns the object to `heading`: the rotation rows of its matrix at +0x40.
///
/// # Safety
/// `object` is a live entity, on the main thread.
unsafe fn face(object: usize, heading: f32) {
    let m = (object + 0x40) as *mut f32;
    for (r, row) in heading_rows(heading).iter().enumerate() {
        for (j, v) in row.iter().take(3).enumerate() {
            unsafe { m.add(r * 4 + j).write_volatile(*v) };
        }
    }
}

#[repr(C, align(16))]
struct Desc([u8; 0xc0]);

/// Makes an object of model `index` at `pos`, adds it to the world and puts it in place.
/// Returns the object, or 0.
///
/// # Safety
/// On the main thread with the world running and the model loaded.
unsafe fn create_object(
    base: usize,
    w3d: &ResolvedWorld3dSync,
    ws: &ResolvedWorldSync,
    index: u32,
    pos: [f32; 3],
    heading: f32,
) -> usize {
    let (Some(init_rva), Some(create_rva)) = (w3d.object_desc_init, w3d.object_create_from_desc)
    else {
        return 0;
    };
    let mut d = Desc([0; 0xc0]);
    let at = d.0.as_mut_ptr() as usize;
    type InitFn = unsafe extern "C" fn(usize, u32, u32) -> usize;
    type CreateFn = unsafe extern "C" fn(usize) -> usize;
    type AddFn = unsafe extern "C" fn(usize, u32, u32);
    let object = unsafe {
        let init: InitFn = std::mem::transmute(base + init_rva);
        init(at, index, ENTITY_TYPE_OBJECT);
        for (r, row) in heading_rows(heading).iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                ((at + r * 16 + j * 4) as *mut f32).write(*v);
            }
        }
        for (j, v) in pos.iter().enumerate() {
            ((at + DESC_POSITION + j * 4) as *mut f32).write(*v);
        }
        ((at + DESC_POPULATION) as *mut u16).write(POPULATION_SCRIPT);
        let flags = (at + DESC_FLAGS) as *mut u8;
        flags.write(flags.read() & !1);
        let create: CreateFn = std::mem::transmute(base + create_rva);
        crate::runtime::untag_ptr(create(at) as u64)
    };
    if !is_plausible_user_ptr(object) {
        return 0;
    }
    unsafe {
        let add: AddFn = std::mem::transmute(base + ws.ped_post_create);
        add(object, 0, 0);
        engine_set_ped_pos(base, ws, object, pos, true, true);
        face(object, heading);
    }
    object
}

/// Deletes an object we made, if it is still ours. Says what came of it.
///
/// # Safety
/// On the main thread.
unsafe fn delete_object(base: usize, w3d: &ResolvedWorld3dSync, o: &Shown) -> &'static str {
    if !object_alive(base, w3d, o) {
        return "the game had deleted it";
    }
    let Some(delete_rva) = w3d.object_delete else {
        return "no delete function";
    };
    type DeleteFn = unsafe extern "C" fn(usize, u32);
    unsafe {
        let f: DeleteFn = std::mem::transmute(base + delete_rva);
        f(o.object, 1);
    }
    if object_alive(base, w3d, o) {
        "delete queued"
    } else {
        "deleted"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_visits_never_exhaust_the_spawn_budget() {
        let mut mirror = EnginePropMirror::default();
        for visit in 1..=5 {
            let budget = EnginePropMirror::spawn_budget(&mut mirror.failures, NetEntityId(1), 7);
            assert!(budget.is_some(), "visit {visit}");
            EnginePropMirror::record_creation(budget.unwrap(), Some(visit));
        }
    }

    #[test]
    fn only_consecutive_failures_of_the_same_model_block_spawns() {
        let mut mirror = EnginePropMirror::default();
        let id = NetEntityId(1);
        for handle in [None, None, Some(1), None, None, None] {
            let budget = EnginePropMirror::spawn_budget(&mut mirror.failures, id, 7).unwrap();
            EnginePropMirror::record_creation(budget, handle);
        }
        assert!(EnginePropMirror::spawn_budget(&mut mirror.failures, id, 7).is_none());
        assert!(EnginePropMirror::spawn_budget(&mut mirror.failures, id, 8).is_some());
    }

    #[test]
    fn removing_last_unshown_prop_clears_its_failures() {
        let mut mirror = EnginePropMirror::default();
        let id = NetEntityId(1);
        *EnginePropMirror::spawn_budget(&mut mirror.failures, id, 7).unwrap() = MAX_TRIES;
        assert!(!mirror.begin_check(&BTreeMap::new(), Instant::now()));
        assert!(EnginePropMirror::spawn_budget(&mut mirror.failures, id, 7).is_some());
    }
}

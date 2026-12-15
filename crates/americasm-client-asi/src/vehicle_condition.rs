//! Game side of car condition sync: reads a car's doors, tyres, windows and health with the
//! game's own queries, and puts a planned set of changes on a copy. The decisions are in
//! [`americasm_proto::vehicle_condition`].

pub use americasm_proto::vehicle_condition::*;
use americasm_proto::vehicle_ext::normalize_rage9_vehicle_health as normalize;

use crate::native_invoker::NativeGuid;

/// Reads a car's condition with the game's own queries. `None` when the core queries are not
/// indexed or the invoker isn't armed.
///
/// # Safety
/// Main script thread only, with `veh` naming a live vehicle.
pub unsafe fn read_sample(veh: NativeGuid) -> Option<ConditionSample> {
    use crate::native_hashes as nh;
    use crate::native_invoker::invoke_sync_optional;

    let mut sample = ConditionSample {
        petrol_health: None,
        burnout: None,
        ..ConditionSample::default()
    };
    let mut args = nh::args_entity_query(veh);
    sample.wrecked =
        unsafe { invoke_sync_optional(nh::IS_ENTITY_DEAD, &mut args) }.is_some_and(|r| r.as_bool());
    if sample.wrecked {
        // A wreck's parts and health say nothing more.
        return Some(sample);
    }
    let mut args = nh::args_entity_query(veh);
    sample.burnout =
        unsafe { invoke_sync_optional(nh::IS_VEHICLE_IN_BURNOUT, &mut args) }.map(|r| r.as_bool());
    let mut args = nh::args_get_vehicle_health_01(veh);
    let body_raw =
        unsafe { invoke_sync_optional(nh::GET_VEHICLE_BODY_HEALTH, &mut args) }?.as_f32();
    let mut args = nh::args_get_vehicle_health_01(veh);
    let engine_raw =
        unsafe { invoke_sync_optional(nh::GET_VEHICLE_ENGINE_HEALTH, &mut args) }?.as_f32();
    let mut args = nh::args_get_vehicle_health_01(veh);
    let petrol_raw =
        unsafe { invoke_sync_optional(nh::GET_VEHICLE_PETROL_TANK_HEALTH, &mut args) }
            .map(|r| r.as_f32());
    // The setters must use the scale the getters show, or a dented copy is put at about 0.
    for raw in [Some(body_raw), Some(engine_raw), petrol_raw].into_iter().flatten() {
        if let Some(thousand) = nh::note_vehicle_health_raw(raw) {
            crate::diag_log::log(
                "vehicle_health_scale",
                &format!(
                    "scale={} raw={raw:.3} body={body_raw:.3} engine={engine_raw:.3}",
                    if thousand { "1000" } else { "1" }
                ),
            );
        }
    }
    sample.body_health = normalize(body_raw);
    sample.engine_health = normalize(engine_raw);
    sample.petrol_health = petrol_raw.map(normalize);
    for i in 0..PART_SLOTS {
        let bit = 1u8 << i;
        let mut args = nh::args_is_vehicle_door_query(veh, i);
        if unsafe { invoke_sync_optional(nh::IS_VEHICLE_DOOR_DAMAGED, &mut args) }?.as_bool() {
            sample.door_missing_mask |= bit;
        } else {
            let mut args = nh::args_is_vehicle_door_query(veh, i);
            if unsafe { invoke_sync_optional(nh::IS_VEHICLE_DOOR_FULLY_OPEN, &mut args) }?.as_bool()
            {
                sample.door_open_mask |= bit;
            }
        }
        let mut args = nh::args_is_vehicle_tyre_burst(veh, i, false);
        if unsafe { invoke_sync_optional(nh::IS_VEHICLE_TYRE_BURST, &mut args) }?.as_bool() {
            sample.tyre_burst_mask |= bit;
        }
        let mut args = nh::args_is_vehicle_window_intact(veh, i);
        if !unsafe { invoke_sync_optional(nh::IS_VEHICLE_WINDOW_INTACT, &mut args) }?.as_bool() {
            sample.window_smash_mask |= bit;
        }
    }
    Some(sample)
}

/// Puts `ops` on a car. Returns how many calls went through. `quiet`: an [`ConditionOp::Explode`]
/// makes no blast (the copy was first seen as a wreck, so the blast happened before we came).
///
/// # Safety
/// Main script thread only, with `veh` naming a live vehicle.
pub unsafe fn apply_ops(veh: NativeGuid, ops: &[ConditionOp], quiet: bool) -> usize {
    use crate::native_hashes as nh;
    use crate::native_invoker::invoke_sync_optional;

    let mut done = 0usize;
    for op in ops {
        if *op == ConditionOp::Explode {
            // Copies may be made damage-proof; a wreck has to be able to burn.
            let mut args = nh::args_set_entity_invincible(veh, false);
            let _ = unsafe { invoke_sync_optional(nh::SET_ENTITY_INVINCIBLE, &mut args) };
        }
        let (hash, mut args) = match *op {
            ConditionOp::Fix => (nh::SET_VEHICLE_FIXED, nh::args_set_vehicle_fixed(veh)),
            ConditionOp::BodyHealth(h) => (
                nh::SET_VEHICLE_BODY_HEALTH,
                nh::args_set_vehicle_health_01(veh, h),
            ),
            ConditionOp::EngineHealth(h) => (
                nh::SET_VEHICLE_ENGINE_HEALTH,
                nh::args_set_vehicle_health_01(veh, h),
            ),
            ConditionOp::PetrolHealth(h) => (
                nh::SET_VEHICLE_PETROL_TANK_HEALTH,
                nh::args_set_vehicle_health_01(veh, h),
            ),
            ConditionOp::BreakDoor(i) => (
                nh::SET_VEHICLE_DOOR_BROKEN,
                nh::args_set_vehicle_door_broken(veh, i, true),
            ),
            ConditionOp::OpenDoor(i) => (
                nh::SET_VEHICLE_DOOR_OPEN,
                nh::args_set_vehicle_door_open(veh, i, false, false),
            ),
            ConditionOp::ShutDoor(i) => (
                nh::SET_VEHICLE_DOOR_SHUT,
                nh::args_set_vehicle_door_shut(veh, i, false),
            ),
            ConditionOp::BurstTyre(i) => (
                nh::SET_VEHICLE_TYRE_BURST,
                nh::args_set_vehicle_tyre_burst(veh, i, false, 1000.0),
            ),
            ConditionOp::RemoveWindow(i) => (
                nh::REMOVE_VEHICLE_WINDOW,
                nh::args_remove_vehicle_window(veh, i),
            ),
            ConditionOp::Burnout(on) => (
                nh::SET_VEHICLE_BURNOUT,
                nh::args_set_vehicle_burnout(veh, on),
            ),
            ConditionOp::Explode => (
                nh::EXPLODE_VEHICLE,
                nh::args_explode_vehicle(veh, !quiet, quiet),
            ),
            ConditionOp::Dirt(d) => (
                nh::SET_VEHICLE_DIRT_LEVEL,
                nh::args_set_vehicle_dirt_level(veh, d * DIRT_NATIVE_MAX),
            ),
        };
        if unsafe { invoke_sync_optional(hash, &mut args) }.is_some() {
            done += 1;
        }
    }
    done
}

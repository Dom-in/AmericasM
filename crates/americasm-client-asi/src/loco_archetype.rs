//! Per-ped `LocoArchetypeGroup` override so MP MetaPed bases move like Jason (male) or Lucia
//! (female) instead of the generic NPC locomotion group.
//!
//! The engine re-resolves the group every component update and prefers the override at
//! `comp + 0x20` over the model record's `LocoArchetypeGroup` (`model_info + 0x110`), so a single
//! `u32` write is enough. All RVAs are AOB-resolved; the call degrades to a no-op when absent.

use crate::discovery::{is_readable_range, is_writable_range};

/// `joaat("jason")`: Jason's locomotion archetype group.
pub const LOCO_GROUP_JASON: u32 = 0x257E_5BAC;
/// `joaat("lucia")`: Lucia's locomotion archetype group.
pub const LOCO_GROUP_LUCIA: u32 = 0x2FE5_AF54;

const MIN_USER_ADDR: usize = 0x1_0000;
const MAX_USER_ADDR: usize = 0x7FFF_FFFF_0000;
/// Ped entity handles carry type bits `0x60000` under mask `0x3E0000`.
const HANDLE_TYPE_MASK: u32 = 0x003E_0000;
const HANDLE_TYPE_PED: u32 = 0x0006_0000;

const COMP_OWNER_PED: usize = 0x08;
const COMP_CURRENT_GROUP: usize = 0x1C;
const COMP_OVERRIDE_GROUP: usize = 0x20;
const COMP_MIN_LEN: usize = 0x24;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum LocoOverrideResult {
    /// Override written this call; the engine applies it on the next component update.
    Applied,
    /// Override was already in place.
    AlreadySet,
    /// Signature missing, bad handle, component not created yet, or group not registered.
    Unavailable,
}

/// Picks the protagonist locomotion group for a ped: `true` = female (Lucia), `false` = male.
#[inline]
pub const fn protagonist_loco_group(is_female: bool) -> u32 {
    if is_female {
        LOCO_GROUP_LUCIA
    } else {
        LOCO_GROUP_JASON
    }
}

#[inline]
fn plausible(ptr: usize) -> bool {
    (MIN_USER_ADDR..MAX_USER_ADDR).contains(&ptr)
}

/// Sets the per-ped locomotion archetype group override. Cheap enough to call every tick; it only
/// writes when the stored override differs.
///
/// `ped_ptr` may be `0` to skip the owner cross-check.
///
/// # Safety
/// Main script tick thread only. `base` must be the game image base, the RVAs must come from the
/// verified signature profile, and `ped_handle` must be a live ped.
pub unsafe fn apply_loco_group_override(
    base: usize,
    comp_getter_rva: Option<usize>,
    group_find_rva: Option<usize>,
    ped_handle: u32,
    ped_ptr: usize,
    group_hash: u32,
) -> LocoOverrideResult {
    let Some(getter_rva) = comp_getter_rva else {
        return LocoOverrideResult::Unavailable;
    };
    if !plausible(base) || group_hash == 0 || ped_handle & HANDLE_TYPE_MASK != HANDLE_TYPE_PED {
        return LocoOverrideResult::Unavailable;
    }
    type CompGetFn = unsafe extern "C" fn(u32) -> *mut u8;
    type GroupFindFn = unsafe extern "C" fn(u32) -> *const u8;

    let get: CompGetFn = unsafe { std::mem::transmute(base + getter_rva) };
    let comp = unsafe { get(ped_handle) } as usize;
    if !plausible(comp) || !is_readable_range(comp, COMP_MIN_LEN) {
        return LocoOverrideResult::Unavailable;
    }
    if ped_ptr != 0 {
        let owner = unsafe { ((comp + COMP_OWNER_PED) as *const usize).read_unaligned() } & !0xF;
        if owner != ped_ptr & !0xF {
            return LocoOverrideResult::Unavailable;
        }
    }
    // Only override with a group the engine has registered; otherwise leave the model default.
    if let Some(find_rva) = group_find_rva {
        let find: GroupFindFn = unsafe { std::mem::transmute(base + find_rva) };
        if (unsafe { find(group_hash) }).is_null() {
            return LocoOverrideResult::Unavailable;
        }
    }
    let slot = (comp + COMP_OVERRIDE_GROUP) as *mut u32;
    if unsafe { slot.read_unaligned() } == group_hash {
        return LocoOverrideResult::AlreadySet;
    }
    if !is_writable_range(slot as usize, 4) {
        return LocoOverrideResult::Unavailable;
    }
    unsafe { slot.write_unaligned(group_hash) };
    LocoOverrideResult::Applied
}

/// Reads `(applied_group, override_group)` for logging and tests.
///
/// # Safety
/// Same contract as [`apply_loco_group_override`].
pub unsafe fn read_loco_group_state(
    base: usize,
    comp_getter_rva: Option<usize>,
    ped_handle: u32,
) -> Option<(u32, u32)> {
    let getter_rva = comp_getter_rva?;
    if !plausible(base) || ped_handle & HANDLE_TYPE_MASK != HANDLE_TYPE_PED {
        return None;
    }
    type CompGetFn = unsafe extern "C" fn(u32) -> *mut u8;
    let get: CompGetFn = unsafe { std::mem::transmute(base + getter_rva) };
    let comp = unsafe { get(ped_handle) } as usize;
    if !plausible(comp) || !is_readable_range(comp, COMP_MIN_LEN) {
        return None;
    }
    Some(unsafe {
        (
            ((comp + COMP_CURRENT_GROUP) as *const u32).read_unaligned(),
            ((comp + COMP_OVERRIDE_GROUP) as *const u32).read_unaligned(),
        )
    })
}

/// MP MetaPed base models (male, female) and Story protagonist models (Lucia, Jason).
pub const MP_BASE_MALE_MODEL: u64 = 0x682F_7549_0EDA_43FB;
pub const MP_BASE_FEMALE_MODEL: u64 = 0x7993_ED5C_A897_8529;
pub const STORY_LUCIA_MODEL: u64 = 0x6B13_B6B4_3F95_9856;
pub const STORY_JASON_MODEL: u64 = 0xFBF1_DAE4_1545_B75D;
const MODEL_INFO_KEY: usize = 0x60;

/// Verified `CPedModelInfo` combat/weapon-handling personality offset (`+0x174`, populated by
/// `CPedModelInfo::SetFromInitData` at `0x01831f45..0x01831f63` from `InitData + 0xE8`, falling
/// back to `+0x170` when unset). Story Lucia (`0xD058_819F`), Story Jason (`0x072B_3FF4`), and
/// Rockstar's own `MP Female 1` (`0xD058_819F`) carry protagonist shooter values at `+0x174` and
/// hip-fire rifles/pistols smoothly; MP Male 1 and civilian/gang NPCs fall back to non-shooter
/// values at `+0x174`, causing rifles to be held upright/sideways and blocking hip-fire (Issue #70).
const MODEL_INFO_COMBAT_PERSONALITY_174: usize = 0x174;
pub const COMBAT_PERSONALITY_JASON: u32 = 0x072B_3FF4;
pub const COMBAT_PERSONALITY_LUCIA: u32 = 0xD058_819F;

/// Picks the protagonist combat/weapon-handling personality hash (`+0x174`) for a ped.
#[inline]
pub const fn protagonist_combat_personality(is_female: bool) -> u32 {
    if is_female {
        COMBAT_PERSONALITY_LUCIA
    } else {
        COMBAT_PERSONALITY_JASON
    }
}

/// Verified `CPedModelInfo` cached metadata pointer offsets (set by `CPedModelInfo::SetFromInitData`
/// at `0x037685b0` -> `0xc80690` for `+0x1C0`, and `0x037685d0` -> `0xc80700` for `+0x1D4`/`+0x1D8`).
/// Both pointers are identical on Story Lucia & Story Jason and read directly by runtime ped motion
/// and weapon-handling getters (`0x00d5d790`, `0x00b452f0`, `0x00c63a70`).
const MODEL_INFO_MOTION_PTR_1C0: usize = 0x1C0;
const MODEL_INFO_COMBAT_PTR_1D8: usize = 0x1D8;

/// Live protagonist metadata pointers read from Story Lucia & Story Jason's own `CPedModelInfo`
/// records (strictly verified `lucia_ptr == jason_ptr` and plausible before use).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct ProtagonistMetaPtrs {
    pub motion_1c0: usize,
    pub combat_1d8: usize,
}

/// Reads the shared protagonist metadata pointers (`+0x1C0`, `+0x1D8`) directly from Story Lucia's
/// and Story Jason's live `CPedModelInfo` records. Returns `None` unless both records match their
/// model keys and agree on identical, plausible, readable pointers at both offsets.
///
/// # Safety
/// Main script tick thread only; `lucia_info` and `jason_info` must come from the engine's model lookup.
pub unsafe fn read_shared_protagonist_meta_ptrs(
    lucia_info: usize,
    jason_info: usize,
) -> Option<ProtagonistMetaPtrs> {
    if !plausible(lucia_info)
        || !plausible(jason_info)
        || !is_readable_range(lucia_info, MODEL_INFO_MIN_LEN)
        || !is_readable_range(jason_info, MODEL_INFO_MIN_LEN)
    {
        return None;
    }
    let lucia_key = unsafe { ((lucia_info + MODEL_INFO_KEY) as *const u64).read_unaligned() };
    let jason_key = unsafe { ((jason_info + MODEL_INFO_KEY) as *const u64).read_unaligned() };
    if lucia_key != STORY_LUCIA_MODEL || jason_key != STORY_JASON_MODEL {
        return None;
    }
    let l1c0 = unsafe { ((lucia_info + MODEL_INFO_MOTION_PTR_1C0) as *const usize).read_unaligned() };
    let j1c0 = unsafe { ((jason_info + MODEL_INFO_MOTION_PTR_1C0) as *const usize).read_unaligned() };
    let l1d8 = unsafe { ((lucia_info + MODEL_INFO_COMBAT_PTR_1D8) as *const usize).read_unaligned() };
    let j1d8 = unsafe { ((jason_info + MODEL_INFO_COMBAT_PTR_1D8) as *const usize).read_unaligned() };
    if l1c0 != j1c0
        || l1d8 != j1d8
        || !plausible(l1c0)
        || !plausible(l1d8)
        || !is_readable_range(l1c0, 8)
        || !is_readable_range(l1d8, 8)
    {
        return None;
    }
    Some(ProtagonistMetaPtrs {
        motion_1c0: l1c0,
        combat_1d8: l1d8,
    })
}

/// Verified pure-hash `CPedModelInfo` fields shared identically by Story Lucia & Story Jason
/// (captured from live `game_scarlett_master.exe` `loco_model_dump`). Model identity (`+0x118`)
/// is NEVER touched.
///
/// Format: `(offset, stock_value, protagonist_value)`:
/// - `+0x228`: `standard_ped` (`0xA122_F760`) -> `player_zero` (`0x0D71_14C9`)
/// - `+0x11C`: `default` (`0xE4DF_46D5`) -> `0x44A6_ED03`
/// - `+0x14C`: `default` (`0xE4DF_46D5`) -> `0x5916_ACAC`
/// - `+0x1D4`: `0xE20F_9B90` -> `0x329A_704E`
/// - `+0x244`: `civ` (`0xE884_F9B9`) -> `0xA448_EF1C`
const PROTAGONIST_MOVEMENT_FIELDS: [(usize, u32, u32); 5] = [
    (0x228, 0xA122_F760, 0x0D71_14C9),
    (0x11C, 0xE4DF_46D5, 0x44A6_ED03),
    (0x14C, 0xE4DF_46D5, 0x5916_ACAC),
    (0x1D4, 0xE20F_9B90, 0x329A_704E),
    (0x244, 0xE884_F9B9, 0xA448_EF1C),
];

/// Stock male/female locomotion archetype group hashes (`+0x110`, `+0x114`) upgraded to
/// `LOCO_GROUP_JASON` (`0x257E_5BAC`) or `LOCO_GROUP_LUCIA` (`0x2FE5_AF54`).
#[cfg(test)]
const STOCK_LOCO_GEN_MALE: u32 = 0x9007_43E9;
#[cfg(test)]
const STOCK_LOCO_MALE_SUB: u32 = 0xFDE1_B414;
const STOCK_LOCO_GEN_FEMALE: u32 = 0x8543_9F41;

/// Gender-paired `CPedModelInfo` locomotion archetype offsets (`+0x110`, `+0x114`).
const GENDER_LOCO_OFFSETS: [usize; 2] = [0x110, 0x114];

/// Total number of `CPedModelInfo` fields patched by [`apply_protagonist_movement_fields_full`]
/// (5 shared hashes + 2 gender locomotion hashes `+0x110/+0x114` + 1 gender combat/weapon
/// personality hash `+0x174` + 2 resolved metadata pointers `+0x1C0/+0x1D8`).
pub const PROTAGONIST_FIELD_COUNT: usize =
    PROTAGONIST_MOVEMENT_FIELDS.len() + GENDER_LOCO_OFFSETS.len() + 1 + 2;

const MODEL_INFO_MIN_LEN: usize = 0x248;

/// Returns `true` when `model_hash` is a valid non-zero ped model eligible for universal
/// protagonist locomotion & movement-field upgrades (MP bases and Creator NPC models alike).
#[inline]
pub fn uses_protagonist_loco_override(model_hash: u64) -> bool {
    model_hash != 0
}

/// Gives any local/Creator ped model record (MP bases AND all NPC groups — Men, Women, Police,
/// Gangs, Workers, Other) all 7 protagonist movement/weapon hashes PLUS both live resolved
/// protagonist metadata pointers (`+0x1C0`, `+0x1D8`) so every model moves smoothly like
/// Jason/Lucia with full hip-fire & sprint support. Must run before the ped is created from the
/// record. Never mutates `+0x118` model identity, zeroed/empty fields, or Story Lucia/Jason.
///
/// # Safety
/// Main script tick thread only; `model_info` must come from the engine's model lookup.
pub unsafe fn apply_protagonist_movement_fields_full(
    model_info: usize,
    model_hash: u64,
    is_female: bool,
    meta_ptrs: Option<ProtagonistMetaPtrs>,
) -> usize {
    if model_hash == 0
        || !plausible(model_info)
        || !is_readable_range(model_info, MODEL_INFO_MIN_LEN)
    {
        return 0;
    }
    // The record must be the exact model we were asked about.
    if unsafe { ((model_info + MODEL_INFO_KEY) as *const u64).read_unaligned() } != model_hash {
        return 0;
    }
    // Story Lucia and Story Jason already carry native protagonist records — never mutate them.
    if model_hash == STORY_LUCIA_MODEL || model_hash == STORY_JASON_MODEL {
        return PROTAGONIST_FIELD_COUNT;
    }
    let mut done = 0;
    for (off, _stock, protagonist) in PROTAGONIST_MOVEMENT_FIELDS {
        let slot = (model_info + off) as *mut u32;
        let cur = unsafe { slot.read_unaligned() };
        if cur == protagonist {
            done += 1;
        } else if cur != 0 && is_writable_range(slot as usize, 4) {
            unsafe { slot.write_unaligned(protagonist) };
            done += 1;
        }
    }
    let loco_group = protagonist_loco_group(is_female);
    for off in GENDER_LOCO_OFFSETS {
        let slot = (model_info + off) as *mut u32;
        let cur = unsafe { slot.read_unaligned() };
        if cur == loco_group {
            done += 1;
        } else if cur != 0 && is_writable_range(slot as usize, 4) {
            unsafe { slot.write_unaligned(loco_group) };
            done += 1;
        }
    }
    // Gender-paired combat/weapon-handling personality (`+0x174`) so every MP & Creator NPC ped
    // points rifles/pistols forward and hip-fires cleanly without touching ambient `+0x170`.
    let combat_personality = protagonist_combat_personality(is_female);
    {
        let slot = (model_info + MODEL_INFO_COMBAT_PERSONALITY_174) as *mut u32;
        let cur = unsafe { slot.read_unaligned() };
        if cur == combat_personality {
            done += 1;
        } else if cur != 0 && is_writable_range(slot as usize, 4) {
            unsafe { slot.write_unaligned(combat_personality) };
            done += 1;
        }
    }
    if let Some(ptrs) = meta_ptrs {
        for (off, target_ptr) in [
            (MODEL_INFO_MOTION_PTR_1C0, ptrs.motion_1c0),
            (MODEL_INFO_COMBAT_PTR_1D8, ptrs.combat_1d8),
        ] {
            if !plausible(target_ptr) {
                continue;
            }
            let slot = (model_info + off) as *mut usize;
            let cur = unsafe { slot.read_unaligned() };
            if cur == target_ptr {
                done += 1;
            } else if plausible(cur) && is_writable_range(slot as usize, std::mem::size_of::<usize>())
            {
                unsafe { slot.write_unaligned(target_ptr) };
                done += 1;
            }
        }
    }
    done
}

/// Convenience wrapper for tests/callers without live protagonist metadata pointers.
///
/// # Safety
/// Same contract as [`apply_protagonist_movement_fields_full`].
pub unsafe fn apply_protagonist_movement_fields(model_info: usize, model_hash: u64) -> usize {
    let is_female = model_hash == MP_BASE_FEMALE_MODEL
        || (plausible(model_info)
            && is_readable_range(model_info, MODEL_INFO_MIN_LEN)
            && unsafe { ((model_info + 0x110) as *const u32).read_unaligned() }
                == STOCK_LOCO_GEN_FEMALE);
    unsafe { apply_protagonist_movement_fields_full(model_info, model_hash, is_female, None) }
}

/// Animation network parameter that picks the movement context (and so the gait profile).
pub const MOVE_CONTEXT_PARAM: u32 = 0xEACE_A4DE;
/// `joaat("default")`: the context whose gait profile runs walk, jog, run and sprint.
pub const MOVE_CONTEXT_DEFAULT: u32 = 0xE4DF_46D5;
/// Walk-only boot movement context observed on MP base peds (`0xFC73_C36B`).
pub const MOVE_CONTEXT_WALK_ONLY: u32 = 0xFC73_C36B;
const ANIM_NET_OFF: usize = 0x40;
const ANIM_PARAM_FLAGS: u16 = 0x8000;

/// Returns `true` ONLY when `cur` is absent, zero, or the walk-only boot context (`0xFC73_C36B`),
/// ensuring [`apply_default_move_context`] never clobbers an active locomotion, aim, or
/// deceleration transition context.
#[inline]
pub const fn should_reset_move_context(cur: Option<u32>) -> bool {
    matches!(cur, None | Some(0) | Some(MOVE_CONTEXT_WALK_ONLY))
}

/// Puts a ped stuck in the walk-only boot movement context (`0xFC73_C36B`, or unset/`0`) back to
/// `default` (`0xE4DF_46D5`) so its gait profile allows run and sprint, while NEVER overwriting
/// any other active locomotion/aim/deceleration transition context. Returns `true` when it wrote.
///
/// # Safety
/// Main script tick thread only. `base` must be the game image base, the RVAs must come from the
/// verified signature profile, and `ped_handle` must be a live ped.
pub unsafe fn apply_default_move_context(
    base: usize,
    anim_comp_rva: Option<usize>,
    get_param_rva: Option<usize>,
    set_param_rva: Option<usize>,
    ped_handle: u32,
) -> bool {
    let (Some(comp_rva), Some(get_rva), Some(set_rva)) =
        (anim_comp_rva, get_param_rva, set_param_rva)
    else {
        return false;
    };
    if !plausible(base) || ped_handle & HANDLE_TYPE_MASK != HANDLE_TYPE_PED {
        return false;
    }
    type AnimCompFn = unsafe extern "C" fn(u32) -> *mut u8;
    type GetParamFn = unsafe extern "C" fn(*mut u8, *mut u32, u32) -> u8;
    type SetParamFn = unsafe extern "C" fn(*mut u8, u32, *const u32, u16);

    let anim_comp: AnimCompFn = unsafe { std::mem::transmute(base + comp_rva) };
    let comp = unsafe { anim_comp(ped_handle) } as usize;
    if !plausible(comp) || !is_readable_range(comp, ANIM_NET_OFF + 8) {
        return false;
    }
    let net = (comp + ANIM_NET_OFF) as *mut u8;
    let get: GetParamFn = unsafe { std::mem::transmute(base + get_rva) };
    let mut cur = 0u32;
    let present = unsafe { get(net, &mut cur, MOVE_CONTEXT_PARAM) } != 0;
    if !should_reset_move_context(present.then_some(cur)) {
        return false;
    }
    let set: SetParamFn = unsafe { std::mem::transmute(base + set_rva) };
    let value = MOVE_CONTEXT_DEFAULT;
    unsafe { set(net, MOVE_CONTEXT_PARAM, &value, ANIM_PARAM_FLAGS) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protagonist_movement_fields_are_the_verified_hashes() {
        use crate::metaped_wardrobe::joaat;
        assert_eq!(PROTAGONIST_FIELD_COUNT, 10);
        assert_eq!(joaat("standard_ped"), PROTAGONIST_MOVEMENT_FIELDS[0].1);
        assert_eq!(joaat("player_zero"), PROTAGONIST_MOVEMENT_FIELDS[0].2);
        assert_eq!(joaat("default"), PROTAGONIST_MOVEMENT_FIELDS[1].1);
        assert_eq!(joaat("default"), PROTAGONIST_MOVEMENT_FIELDS[2].1);
        assert_eq!(joaat("civ"), PROTAGONIST_MOVEMENT_FIELDS[4].1);
        assert_eq!(joaat("gen_male"), STOCK_LOCO_MALE_SUB);
        assert_eq!(joaat("gen_female"), STOCK_LOCO_GEN_FEMALE);
        assert_eq!(protagonist_combat_personality(false), COMBAT_PERSONALITY_JASON);
        assert_eq!(protagonist_combat_personality(true), COMBAT_PERSONALITY_LUCIA);
    }

    #[test]
    fn protagonist_movement_fields_patch_all_9_for_mp_and_any_npc_while_preserving_identity() {
        let npc_ptr_1c0 = 0x0000_0001_1530_5698usize;
        let npc_ptr_1d8 = 0x0000_0001_15AD_8AF8usize;
        let target_1c0 = [0u64; 2];
        let target_1d8 = [0u64; 2];
        let protag_ptr_1c0 = target_1c0.as_ptr() as usize;
        let protag_ptr_1d8 = target_1d8.as_ptr() as usize;
        let sentinel_id_118 = 0xFDE1_B414u32;

        // Build synthetic Story Lucia & Story Jason records sharing identical +0x1C0/+0x1D8 ptrs.
        let mut lucia = vec![0u8; 0x2A0];
        let mut jason = vec![0u8; 0x2A0];
        let lp = lucia.as_mut_ptr() as usize;
        let jp = jason.as_mut_ptr() as usize;
        unsafe {
            ((lp + MODEL_INFO_KEY) as *mut u64).write_unaligned(STORY_LUCIA_MODEL);
            ((jp + MODEL_INFO_KEY) as *mut u64).write_unaligned(STORY_JASON_MODEL);
            ((lp + MODEL_INFO_MOTION_PTR_1C0) as *mut usize).write_unaligned(protag_ptr_1c0);
            ((jp + MODEL_INFO_MOTION_PTR_1C0) as *mut usize).write_unaligned(protag_ptr_1c0);
            ((lp + MODEL_INFO_COMBAT_PTR_1D8) as *mut usize).write_unaligned(protag_ptr_1d8);
            ((jp + MODEL_INFO_COMBAT_PTR_1D8) as *mut usize).write_unaligned(protag_ptr_1d8);
        }
        let meta_ptrs = unsafe { read_shared_protagonist_meta_ptrs(lp, jp) }
            .expect("matching Lucia & Jason pointers must resolve");
        assert_eq!(meta_ptrs.motion_1c0, protag_ptr_1c0);
        assert_eq!(meta_ptrs.combat_1d8, protag_ptr_1d8);

        // 1. Male MP base & non-generic Police/Gang NPC model: all 9 fields patched (even non-stock NPC hashes!).
        for (model_hash, init_110, init_228) in [
            (MP_BASE_MALE_MODEL, STOCK_LOCO_GEN_MALE, 0xA122_F760),
            (0x37E4_6824_DE00_01A9u64, 0xCAFE_BABEu32, 0x1122_3344u32),
        ] {
            let mut rec = vec![0u8; 0x2A0];
            let p = rec.as_mut_ptr() as usize;
            let put = |off: usize, v: u32| unsafe { ((p + off) as *mut u32).write_unaligned(v) };
            let get = |off: usize| unsafe { ((p + off) as *const u32).read_unaligned() };
            let put_ptr =
                |off: usize, v: usize| unsafe { ((p + off) as *mut usize).write_unaligned(v) };
            let get_ptr = |off: usize| unsafe { ((p + off) as *const usize).read_unaligned() };
            unsafe { ((p + MODEL_INFO_KEY) as *mut u64).write_unaligned(model_hash) };
            put(0x110, init_110);
            put(0x114, STOCK_LOCO_MALE_SUB);
            put(0x118, sentinel_id_118);
            put(0x11C, 0xE4DF_46D5);
            put(0x14C, 0xE4DF_46D5);
            put(0x170, 0x5CF8_2C83);
            put(0x174, 0x5CF8_2C83);
            put_ptr(0x1C0, npc_ptr_1c0);
            put(0x1D4, 0xE20F_9B90);
            put_ptr(0x1D8, npc_ptr_1d8);
            put(0x228, init_228);
            put(0x244, 0xE884_F9B9);

            // Mismatched hash must never touch the record.
            assert_eq!(
                unsafe {
                    apply_protagonist_movement_fields_full(p, model_hash ^ 1, false, Some(meta_ptrs))
                },
                0
            );
            assert_eq!(
                unsafe {
                    apply_protagonist_movement_fields_full(p, model_hash, false, Some(meta_ptrs))
                },
                10
            );
            assert_eq!(get(0x110), LOCO_GROUP_JASON);
            assert_eq!(get(0x114), LOCO_GROUP_JASON);
            assert_eq!(get(0x11C), 0x44A6_ED03);
            assert_eq!(get(0x14C), 0x5916_ACAC);
            assert_eq!(get(0x170), 0x5CF8_2C83); // ambient +0x170 untouched
            assert_eq!(get(0x174), COMBAT_PERSONALITY_JASON);
            assert_eq!(get(0x1D4), 0x329A_704E);
            assert_eq!(get(0x228), 0x0D71_14C9);
            assert_eq!(get(0x244), 0xA448_EF1C);
            assert_eq!(get_ptr(0x1C0), protag_ptr_1c0);
            assert_eq!(get_ptr(0x1D8), protag_ptr_1d8);
            // Identity (+0x118) strictly untouched!
            assert_eq!(get(0x118), sentinel_id_118);
            // Idempotent re-run reports all 10 ready.
            assert_eq!(
                unsafe {
                    apply_protagonist_movement_fields_full(p, model_hash, false, Some(meta_ptrs))
                },
                10
            );
        }

        // 2. Female MP base & Female NPC model: all 10 fields patched to Lucia + protagonist ptrs.
        for model_hash in [MP_BASE_FEMALE_MODEL, 0x05FE_32FB_3876_D61Du64] {
            let mut rec = vec![0u8; 0x2A0];
            let p = rec.as_mut_ptr() as usize;
            let put = |off: usize, v: u32| unsafe { ((p + off) as *mut u32).write_unaligned(v) };
            let get = |off: usize| unsafe { ((p + off) as *const u32).read_unaligned() };
            let put_ptr =
                |off: usize, v: usize| unsafe { ((p + off) as *mut usize).write_unaligned(v) };
            let get_ptr = |off: usize| unsafe { ((p + off) as *const usize).read_unaligned() };
            unsafe { ((p + MODEL_INFO_KEY) as *mut u64).write_unaligned(model_hash) };
            put(0x110, STOCK_LOCO_GEN_FEMALE);
            put(0x114, STOCK_LOCO_GEN_FEMALE);
            put(0x118, STOCK_LOCO_GEN_FEMALE);
            put(0x11C, 0xE4DF_46D5);
            put(0x14C, 0x5916_ACAC);
            put(0x170, 0x671A_40A7);
            put(0x174, 0x671A_40A7);
            put_ptr(0x1C0, npc_ptr_1c0);
            put(0x1D4, 0xE20F_9B90);
            put_ptr(0x1D8, npc_ptr_1d8);
            put(0x228, 0xA122_F760);
            put(0x244, 0xE884_F9B9);

            assert_eq!(
                unsafe {
                    apply_protagonist_movement_fields_full(p, model_hash, true, Some(meta_ptrs))
                },
                10
            );
            assert_eq!(get(0x110), LOCO_GROUP_LUCIA);
            assert_eq!(get(0x114), LOCO_GROUP_LUCIA);
            assert_eq!(get(0x118), STOCK_LOCO_GEN_FEMALE);
            assert_eq!(get(0x170), 0x671A_40A7);
            assert_eq!(get(0x174), COMBAT_PERSONALITY_LUCIA);
            assert_eq!(get_ptr(0x1C0), protag_ptr_1c0);
            assert_eq!(get_ptr(0x1D8), protag_ptr_1d8);
        }

        // 3. Zeroed fields (e.g. placeholder/animal records) are strictly left untouched.
        let mut rec = vec![0u8; 0x2A0];
        let p = rec.as_mut_ptr() as usize;
        let put = |off: usize, v: u32| unsafe { ((p + off) as *mut u32).write_unaligned(v) };
        let get = |off: usize| unsafe { ((p + off) as *const u32).read_unaligned() };
        unsafe { ((p + MODEL_INFO_KEY) as *mut u64).write_unaligned(MP_BASE_MALE_MODEL) };
        put(0x228, 0xA122_F760);
        assert_eq!(
            unsafe {
                apply_protagonist_movement_fields_full(p, MP_BASE_MALE_MODEL, false, Some(meta_ptrs))
            },
            1
        );
        assert_eq!(get(0x228), 0x0D71_14C9);
        assert_eq!(get(0x11C), 0);
        assert_eq!(get(0x110), 0);
    }

    #[test]
    fn move_context_reset_only_rewrites_walk_only_or_unset_contexts() {
        assert!(should_reset_move_context(None));
        assert!(should_reset_move_context(Some(0)));
        assert!(should_reset_move_context(Some(MOVE_CONTEXT_WALK_ONLY)));
        // Default and any active aim / transition / deceleration contexts are left untouched.
        assert!(!should_reset_move_context(Some(MOVE_CONTEXT_DEFAULT)));
        assert!(!should_reset_move_context(Some(0x44A6_ED03)));
        assert!(!should_reset_move_context(Some(0x1234_5678)));
    }

    #[test]
    fn protagonist_groups_are_lowercase_joaat() {
        assert_eq!(crate::metaped_wardrobe::joaat("jason"), LOCO_GROUP_JASON);
        assert_eq!(crate::metaped_wardrobe::joaat("lucia"), LOCO_GROUP_LUCIA);
        assert_eq!(protagonist_loco_group(false), LOCO_GROUP_JASON);
        assert_eq!(protagonist_loco_group(true), LOCO_GROUP_LUCIA);
    }

    #[test]
    fn missing_signature_or_bad_handle_is_a_noop() {
        let r = unsafe {
            apply_loco_group_override(0x1_4000_0000, None, None, 0x86_0000, 0, LOCO_GROUP_JASON)
        };
        assert_eq!(r, LocoOverrideResult::Unavailable);
        // 0x86_0000 has ped type bits; 0x4_0000 (vehicle) does not.
        let r = unsafe {
            apply_loco_group_override(
                0x1_4000_0000,
                Some(0x10),
                None,
                0x4_0000,
                0,
                LOCO_GROUP_JASON,
            )
        };
        assert_eq!(r, LocoOverrideResult::Unavailable);
    }
}

//! ECS Component 26 (`0x1a`) last-damage record: source handle (`+0x470`) and cause hash
//! (`+0x4e8`), read through `FakeMemory`.

use americasm::discovery::ResolvedExtendedSync;
use americasm::process_mem::FakeMemory;
use americasm::world_sync::{
    PED_COMP_DAMAGE_CAUSE_OFF, PED_COMP_DAMAGE_SLOT, PED_COMP_DAMAGE_SOURCE_OFF, PedDamageRecord,
    WEAPON_FALL_SPEC_HASH, read_ped_ecs_damage_record,
};

const BASE: usize = 0x0000_0001_4000_0000;
const STRIDE_RVA: usize = 0x0ABB_EECC;
const MAP_RVA: usize = 0x0ABB_EED8;
const POOLS_RVA: usize = 0x0ABB_EEE8;
const MAP_PTR: usize = 0x0000_0002_1000_0000;
const POOLS_PTR: usize = 0x0000_0002_2000_0000;
const POOL_BASE: usize = 0x0000_0002_3000_0000;
const ELEM_SIZE: usize = 0x600;
const STRIDE: usize = 80;
const PED_IDX: usize = 7;
const PED_HANDLE: u32 = 0x0006_0000 | PED_IDX as u32;
const COMP_IDX: u16 = 2;

fn ext() -> ResolvedExtendedSync {
    ResolvedExtendedSync {
        ped_comp_stride: Some(STRIDE_RVA),
        ped_comp_map: Some(MAP_RVA),
        ped_comp_pools: Some(POOLS_RVA),
        ..ResolvedExtendedSync::default()
    }
}

fn setup(elem_size: usize) -> (FakeMemory, usize) {
    let mut mem = FakeMemory::new();
    mem.write_u32(BASE + STRIDE_RVA, STRIDE as u32);
    mem.write_u64(BASE + MAP_RVA, MAP_PTR as u64 | 0x3);
    mem.write_u64(BASE + POOLS_RVA, POOLS_PTR as u64);
    mem.write_u16(
        MAP_PTR + (PED_IDX * STRIDE + PED_COMP_DAMAGE_SLOT) * 2,
        COMP_IDX,
    );
    mem.write_u64(POOLS_PTR + PED_COMP_DAMAGE_SLOT * 16, POOL_BASE as u64);
    mem.write_u64(POOLS_PTR + PED_COMP_DAMAGE_SLOT * 16 + 8, elem_size as u64);
    let comp = POOL_BASE + usize::from(COMP_IDX) * elem_size;
    (mem, comp)
}

#[test]
fn reads_fall_death_record() {
    let (mut mem, comp) = setup(ELEM_SIZE);
    mem.write_u32(comp + PED_COMP_DAMAGE_SOURCE_OFF, PED_HANDLE);
    mem.write_u32(comp + PED_COMP_DAMAGE_CAUSE_OFF, WEAPON_FALL_SPEC_HASH);
    let rec = read_ped_ecs_damage_record(&mem, BASE, &ext(), PED_HANDLE).unwrap();
    assert_eq!(rec.source_handle, Some(PED_HANDLE));
    assert_eq!(rec.cause_hash, Some(WEAPON_FALL_SPEC_HASH));
    // The ped hurt itself: no killer.
    assert_eq!(rec.other_source(PED_HANDLE), None);
}

#[test]
fn reads_attacker_and_drops_empty_values() {
    let (mut mem, comp) = setup(ELEM_SIZE);
    let attacker = 0x0806_0011;
    mem.write_u32(comp + PED_COMP_DAMAGE_SOURCE_OFF, attacker);
    mem.write_u32(comp + PED_COMP_DAMAGE_CAUSE_OFF, 0);
    let rec = read_ped_ecs_damage_record(&mem, BASE, &ext(), PED_HANDLE).unwrap();
    assert_eq!(rec.other_source(PED_HANDLE), Some(attacker));
    assert_eq!(rec.cause_hash, None);

    // 0x1ffff in the slot bits means no source.
    mem.write_u32(comp + PED_COMP_DAMAGE_SOURCE_OFF, 0x0001_ffff);
    let rec = read_ped_ecs_damage_record(&mem, BASE, &ext(), PED_HANDLE).unwrap();
    assert_eq!(rec.source_handle, None);
}

#[test]
fn refuses_small_pools_missing_patterns_and_bad_handles() {
    let (mem, _) = setup(PED_COMP_DAMAGE_CAUSE_OFF);
    assert_eq!(
        read_ped_ecs_damage_record(&mem, BASE, &ext(), PED_HANDLE),
        None
    );
    let (mem, _) = setup(ELEM_SIZE);
    assert_eq!(
        read_ped_ecs_damage_record(&mem, BASE, &ResolvedExtendedSync::default(), PED_HANDLE),
        None
    );
    // A vehicle handle.
    assert_eq!(
        read_ped_ecs_damage_record(&mem, BASE, &ext(), 0x0004_0007),
        None
    );
}

#[test]
fn from_raw_filters_nothing_values() {
    assert_eq!(PedDamageRecord::from_raw(0, 0), PedDamageRecord::default());
    assert_eq!(
        PedDamageRecord::from_raw(u32::MAX, u32::MAX),
        PedDamageRecord::default()
    );
}

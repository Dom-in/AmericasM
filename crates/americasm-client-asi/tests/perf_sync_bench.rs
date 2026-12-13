//! Per-frame cost of deriving world props / server peds from the State Bag store, and of the
//! script host's State Bag copy, on a busy 64-player server.
//!
//! Run (optimized): `cargo test --release -p americasm-client-asi --test perf_sync_bench -- --ignored --nocapture`
//!
//! The `legacy` columns replay what the previous code did every frame (clone every replicated
//! bag into a `Vec`, rebuild the derived maps / clear and refill the host copy). The `current`
//! columns call the real code paths.

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use americasm::world_sync::{
    ReplicatedWorldProp, SERVER_PED_META_BAG_KEY, StandaloneWorldSync, WORLD_PROP_META_BAG_KEY,
    parse_world_prop_meta_json,
};
use americasm_proto::{BagTarget, BagValue, NetEntityId, PlayerId, StateBagStore};
use americasm_script_lua::LuaScriptRuntime;
use americasm_script_lua::sandbox::LuaSandboxConfig;
use americasm_scripting::{InMemoryHostApi, ScriptRuntime, ScriptSide};

const PLAYERS: u16 = 64;
const BAGS_PER_PLAYER: usize = 12;
const PROPS: u32 = 300;
const PEDS: u32 = 40;
const FRAMES: u32 = 2_000;

fn busy_server_bags() -> StateBagStore {
    let mut bags = StateBagStore::new();
    for pid in 1..=PLAYERS {
        for k in 0..BAGS_PER_PLAYER {
            bags.apply_authoritative(
                BagTarget::Player(PlayerId(pid)),
                format!("player:key{k}"),
                BagValue::Str(format!("{{\"value\":{k},\"owner\":{pid},\"pad\":\"{}\"}}", "x".repeat(120))),
                true,
            );
        }
    }
    for id in 1..=PROPS {
        bags.apply_authoritative(
            BagTarget::Entity(NetEntityId(10_000 + id)),
            WORLD_PROP_META_BAG_KEY,
            BagValue::Str(format!(
                r#"{{"model":{},"pos":[{}.0,2.0,3.0],"heading":0.5,"bucket":{}}}"#,
                1000 + id,
                id,
                id % 3
            )),
            true,
        );
    }
    for id in 1..=PEDS {
        bags.apply_authoritative(
            BagTarget::Entity(NetEntityId(20_000 + id)),
            SERVER_PED_META_BAG_KEY,
            BagValue::Str(format!(r#"{{"model":{},"pos":[{}.0,2.0,3.0],"heading":0.5,"bucket":0}}"#, 2000 + id, id)),
            true,
        );
    }
    bags.apply_authoritative(BagTarget::Global, "world:pop_mode", BagValue::Str("full".into()), true);
    bags
}

/// What `sync_replicated_props_for_bucket` + `sync_replicated_peds_for_bucket` did per frame
/// before this change (the parse cache is warm, as in steady state).
fn legacy_frame(
    bags: &StateBagStore,
    props: &mut BTreeMap<NetEntityId, ReplicatedWorldProp>,
    revs: &mut HashMap<NetEntityId, u64>,
) -> usize {
    let mut next = BTreeMap::new();
    let mut next_revs = HashMap::new();
    for delta in bags.replicated_snapshot() {
        if let BagTarget::Entity(id) = delta.target
            && delta.key == WORLD_PROP_META_BAG_KEY
            && let BagValue::Str(ref json) = delta.value
        {
            if revs.get(&id) == Some(&delta.revision)
                && let Some(existing) = props.get(&id)
            {
                if existing.routing_bucket == 0 {
                    next.insert(id, existing.clone());
                }
                next_revs.insert(id, delta.revision);
                continue;
            }
            if let Some(p) = parse_world_prop_meta_json(id, json) {
                next_revs.insert(id, delta.revision);
                if p.routing_bucket == 0 {
                    next.insert(id, p);
                }
            }
        }
    }
    // The peds pass walked (and cloned) the whole snapshot a second time.
    let peds = bags
        .replicated_snapshot()
        .into_iter()
        .filter(|d| matches!(d.target, BagTarget::Entity(_)) && d.key == SERVER_PED_META_BAG_KEY)
        .count();
    *props = next;
    *revs = next_revs;
    props.len() + peds
}

fn per_frame_us(start: Instant, frames: u32) -> f64 {
    start.elapsed().as_secs_f64() * 1e6 / f64::from(frames)
}

#[test]
#[ignore = "timing benchmark; run optimized with --ignored --nocapture"]
fn world_bag_derivation_and_host_copy_per_frame_cost() {
    let mut bags = busy_server_bags();
    println!(
        "bags: {} replicated ({} players x {BAGS_PER_PLAYER}, {PROPS} props, {PEDS} peds)",
        bags.replicated_len(),
        PLAYERS
    );

    // --- world props / peds, nothing changed between frames (the common case) ---
    let (mut props, mut revs) = (BTreeMap::new(), HashMap::new());
    legacy_frame(&bags, &mut props, &mut revs);
    let t = Instant::now();
    let mut sink = 0usize;
    for _ in 0..FRAMES {
        sink += legacy_frame(&bags, &mut props, &mut revs);
    }
    let legacy_idle = per_frame_us(t, FRAMES);

    let mut ws = StandaloneWorldSync::new();
    ws.sync_replicated_props_for_bucket(&bags, 0);
    ws.sync_replicated_peds_for_bucket(&bags, 0);
    let t = Instant::now();
    for _ in 0..FRAMES {
        ws.sync_replicated_props_for_bucket(&bags, 0);
        ws.sync_replicated_peds_for_bucket(&bags, 0);
        sink += ws.replicated_props().len();
    }
    let current_idle = per_frame_us(t, FRAMES);

    // --- one player bag changes every frame (worst case churn) ---
    let t = Instant::now();
    for f in 0..FRAMES {
        bags.apply_authoritative(
            BagTarget::Player(PlayerId(1)),
            "player:hp",
            BagValue::Int(i64::from(f)),
            true,
        );
        sink += legacy_frame(&bags, &mut props, &mut revs);
    }
    let legacy_churn = per_frame_us(t, FRAMES);
    let t = Instant::now();
    for f in 0..FRAMES {
        bags.apply_authoritative(
            BagTarget::Player(PlayerId(1)),
            "player:hp",
            BagValue::Int(i64::from(f) + 1),
            true,
        );
        ws.sync_replicated_props_for_bucket(&bags, 0);
        ws.sync_replicated_peds_for_bucket(&bags, 0);
        sink += ws.replicated_props().len();
    }
    let current_churn = per_frame_us(t, FRAMES);

    // --- script host State Bag copy (20 Hz client Lua tick, every server script sync) ---
    let host_frames = FRAMES / 4;
    let t = Instant::now();
    for _ in 0..host_frames {
        let mut copy = StateBagStore::new();
        copy.clear();
        for d in bags.all_entries_snapshot() {
            copy.apply_remote(&d);
        }
        let mut committed: BTreeMap<BagTarget, HashMap<String, bool>> = BTreeMap::new();
        for d in copy.all_entries_snapshot() {
            committed.entry(d.target).or_default().insert(d.key, d.replicated);
        }
        sink += committed.len();
    }
    let legacy_host = per_frame_us(t, host_frames);
    let host = InMemoryHostApi::new();
    host.sync_state_bags_from(&bags);
    let t = Instant::now();
    for _ in 0..host_frames {
        host.sync_state_bags_from(&bags);
    }
    let current_host = per_frame_us(t, host_frames);

    // --- Lua bridge bag cache sync + live tick() loop (20 Hz client & server script ticks) ---
    let lua_rt = LuaScriptRuntime::new(ScriptSide::Server, LuaSandboxConfig::default());
    let players_map: HashMap<PlayerId, [f32; 3]> = (1..=PLAYERS)
        .map(|pid| (PlayerId(pid), [f32::from(pid), 0.0, 20.0]))
        .collect();
    let t = Instant::now();
    for _ in 0..host_frames {
        let entries: Vec<_> = bags
            .all_entries_snapshot()
            .into_iter()
            .map(|d| (d.target, d.key, d.value, d.replicated))
            .collect();
        lua_rt.replace_host_cache_full(players_map.clone(), entries);
    }
    let legacy_lua = per_frame_us(t, host_frames);
    let mut lua_rt_opt = LuaScriptRuntime::new(ScriptSide::Server, LuaSandboxConfig::default());
    host.sync_state_bags_from(&bags);
    lua_rt_opt.replace_host_cache_full_if_changed(
        players_map.clone(),
        bags.mutation_epoch(),
        || {
            bags.iter_entries()
                .map(|(t, k, v, _, rep)| (t, k.to_owned(), v.clone(), rep))
                .collect::<Vec<_>>()
        },
    );
    lua_rt_opt.tick(40, &host).expect("warmup tick");
    let rebuilds_after_warmup = lua_rt_opt.bag_cache_rebuild_count();
    let t = Instant::now();
    for _ in 0..host_frames {
        host.sync_state_bags_from(&bags);
        let rebuilt = lua_rt_opt.replace_host_cache_full_if_changed(
            players_map.clone(),
            bags.mutation_epoch(),
            || {
                bags.iter_entries()
                    .map(|(t, k, v, _, rep)| (t, k.to_owned(), v.clone(), rep))
                    .collect::<Vec<_>>()
            },
        );
        lua_rt_opt.tick(40, &host).expect("steady tick");
        sink += usize::from(rebuilt);
    }
    let current_lua = per_frame_us(t, host_frames);
    assert_eq!(
        lua_rt_opt.bag_cache_rebuild_count(),
        rebuilds_after_warmup,
        "SYNC-QA-02: live tick() loop must achieve 100% bag-cache epoch hit rate on unchanged ticks"
    );

    println!("{:<44} {:>12} {:>12}", "per call (us)", "legacy", "current");
    println!("{:<44} {:>12.1} {:>12.2}", "props+peds, bags unchanged", legacy_idle, current_idle);
    println!("{:<44} {:>12.1} {:>12.1}", "props+peds, 1 player bag changed", legacy_churn, current_churn);
    println!("{:<44} {:>12.1} {:>12.2}", "host bag copy, bags unchanged", legacy_host, current_host);
    println!("{:<44} {:>12.1} {:>12.2}", "lua bag cache, bags unchanged", legacy_lua, current_lua);
    assert!(sink > 0);
    assert!(current_idle < legacy_idle, "unchanged frames must be cheaper");
    assert!(current_host < legacy_host, "unchanged host syncs must be cheaper");
    assert!(current_lua < legacy_lua, "unchanged lua cache syncs must be cheaper");
}

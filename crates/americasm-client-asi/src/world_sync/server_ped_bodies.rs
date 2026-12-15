//! Bodies for script-spawned server peds (`SpawnServerPed`) on every client.
//!
//! Each client spawns one engine ped per replicated server ped near the local player, at the
//! server's position and heading. The server owns health: when the local player hurts a body,
//! the drop is measured, the body goes straight back to the server's health and the hit is
//! reported ([`americasm_proto::EVENT_SERVER_PED_DAMAGE`]). The server's answer comes back in the
//! ped's state bag, so every player sees the same health and the same death. A hit made by
//! another player is never reported here; that player's game reports it.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use americasm_proto::{NetEntityId, NpcDamageWire, PlayerId};

use super::*;

/// Most server ped bodies drawn at once on one client.
pub const MAX_SERVER_PED_BODIES: usize = 32;
/// Server peds within this distance of the local player get a body.
pub const SERVER_PED_BODY_RADIUS_M: f32 = 150.0;
/// A body is removed only once it is this much farther out, so one at the edge does not blink.
pub const SERVER_PED_BODY_HYSTERESIS_M: f32 = 15.0;
/// Bodies spawned per frame at most.
const MAX_SERVER_PED_SPAWNS_PER_TICK: usize = 2;
/// A living body that drifts farther than this from the server's position is put back.
const SERVER_PED_BODY_MAX_DRIFT_M: f32 = 1.0;
/// Shortest gap between two hit reports on the same body.
const SERVER_PED_HIT_REPORT_COOLDOWN: Duration = Duration::from_millis(60);

/// A server ped's body in the local game.
#[derive(Copy, Clone, Debug)]
pub struct ServerPedBody {
    pub model: u64,
    pub ped_ptr: usize,
    pub handle: u32,
    pub vtable: usize,
    pub spawned_at: Instant,
    pub ticks_since_spawn: u8,
    /// Health percent the body was last set to from the server.
    pub applied_health: u8,
    pub death_applied: bool,
    /// Damage protection last applied (`true` = players cannot hurt it).
    pub protected_applied: Option<bool>,
    pub last_engine_health: Option<f32>,
    pub last_report_at: Option<Instant>,
    /// The last-damage record still named the local player after the previous drop was settled.
    pub stale_local_damage_record: bool,
}

/// What to do about a body's health this frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BodyHealthStep {
    Nothing,
    /// Set the body to this health percent.
    Set(u8),
    /// The server says it died: play the death once.
    Kill,
    /// The server revived a ped whose body already died: spawn the body again.
    Respawn,
}

/// Picks the server peds that should have a body: nearest first, within the draw radius (with
/// hysteresis for bodies already out), at most [`MAX_SERVER_PED_BODIES`].
pub fn select_server_ped_bodies(
    peds: &BTreeMap<NetEntityId, ReplicatedServerPed>,
    existing: &BTreeMap<NetEntityId, ServerPedBody>,
    local_pos: [f32; 3],
    out: &mut Vec<(f32, NetEntityId)>,
) {
    out.clear();
    for (&id, ped) in peds {
        let radius = if existing.contains_key(&id) {
            SERVER_PED_BODY_RADIUS_M + SERVER_PED_BODY_HYSTERESIS_M
        } else {
            SERVER_PED_BODY_RADIUS_M
        };
        let d2 = dist_sq_3d(ped.pos, local_pos);
        if d2 <= radius * radius {
            out.push((d2, id));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out.truncate(MAX_SERVER_PED_BODIES);
}

/// Decides the body's health step from the server's latest word.
pub fn plan_body_health(body: &ServerPedBody, ped: &ReplicatedServerPed) -> BodyHealthStep {
    let server_dead = ped.dead || ped.health_pct == 0;
    match (server_dead, body.death_applied) {
        (true, false) => BodyHealthStep::Kill,
        (true, true) => BodyHealthStep::Nothing,
        (false, true) => BodyHealthStep::Respawn,
        (false, false) if body.applied_health != ped.health_pct => {
            BodyHealthStep::Set(ped.health_pct)
        }
        (false, false) => BodyHealthStep::Nothing,
    }
}

/// Whether players may hurt the body at all.
pub fn body_is_protected(ped: &ReplicatedServerPed) -> bool {
    !ped.damageable || ped.invincible
}

impl StandaloneWorldSync {
    /// Number of server ped bodies standing in the local game.
    pub fn server_ped_body_count(&self) -> usize {
        self.server_ped_bodies.len()
    }

    /// Destroys every server ped body (disconnect, world reset).
    ///
    /// # Safety
    /// Main script thread only while `title` is valid.
    pub(crate) unsafe fn despawn_server_ped_bodies(&mut self, base: usize, ws: &ResolvedWorldSync) {
        for (_, body) in std::mem::take(&mut self.server_ped_bodies) {
            if is_valid_ped_entity(body.ped_ptr, body.handle, body.vtable) {
                unsafe { engine_destroy_ped(base, ws, body.ped_ptr) };
            }
        }
    }

    /// One frame of server ped bodies: spawns and removes bodies near the local player, keeps
    /// them at the server's position, applies the server's health and death, and returns the
    /// hits the local player made, ready to send.
    ///
    /// # Safety
    /// Main script thread only while `title` and `local_ped` are valid.
    pub unsafe fn step_server_ped_bodies(
        &mut self,
        title: DiscoveredTitle,
        local_pid: PlayerId,
        local_ped: usize,
        local_pos: [f32; 3],
        held_weapon: u32,
        now: Instant,
    ) -> Vec<NpcDamageWire> {
        let mut reports = Vec::new();
        let Some(ws) = title.world_sync else {
            return reports;
        };
        let core = title.resolved;
        let ext = title.extended_sync;
        let cv = title.combat_veh_sync;
        let w3d = title.world_3d_sync;
        let base = title.base;

        // 1. Which peds get a body.
        let mut wanted = std::mem::take(&mut self.scratch_server_ped_wanted);
        select_server_ped_bodies(
            &self.replicated_peds,
            &self.server_ped_bodies,
            local_pos,
            &mut wanted,
        );
        let gone: Vec<NetEntityId> = self
            .server_ped_bodies
            .iter()
            .filter(|(id, body)| {
                !wanted.iter().any(|(_, w)| w == *id)
                    || self
                        .replicated_peds
                        .get(id)
                        .is_none_or(|p| p.model_hash != body.model)
                    || !is_valid_ped_entity(body.ped_ptr, body.handle, body.vtable)
            })
            .map(|(&id, _)| id)
            .collect();
        for id in gone {
            if let Some(body) = self.server_ped_bodies.remove(&id)
                && is_valid_ped_entity(body.ped_ptr, body.handle, body.vtable)
            {
                unsafe { engine_destroy_ped(base, &ws, body.ped_ptr) };
            }
        }

        // 2. Spawn missing bodies, nearest first.
        let mut spawned = 0usize;
        for &(_, id) in &wanted {
            if spawned >= MAX_SERVER_PED_SPAWNS_PER_TICK {
                break;
            }
            if self.server_ped_bodies.contains_key(&id) {
                continue;
            }
            let Some(ped) = self.replicated_peds.get(&id).cloned() else {
                continue;
            };
            let Some((ped_ptr, handle, vtable)) = (unsafe {
                self.try_spawn_npc_body(
                    base,
                    &core,
                    &ws,
                    &ext,
                    &w3d,
                    ped.model_hash,
                    ped.pos,
                    ped.heading,
                    now,
                )
            }) else {
                continue;
            };
            spawned += 1;
            let protected = body_is_protected(&ped);
            let dead = ped.dead || ped.health_pct == 0;
            let _ = unsafe {
                engine_apply_remote_ped_pvp(
                    base,
                    &cv,
                    ped_ptr,
                    plan_remote_ped_pvp(!protected, dead),
                )
            };
            let mut body = ServerPedBody {
                model: ped.model_hash,
                ped_ptr,
                handle,
                vtable,
                spawned_at: now,
                ticks_since_spawn: 0,
                applied_health: 100,
                death_applied: false,
                protected_applied: Some(protected),
                last_engine_health: None,
                last_report_at: None,
                stale_local_damage_record: false,
            };
            if dead {
                unsafe { apply_npc_death_to_ped(base, &cv, ped_ptr) };
                body.death_applied = true;
                body.applied_health = 0;
            } else {
                let _ = unsafe {
                    engine_set_ped_health(base, &cv, ped_ptr, f32::from(ped.health_pct), false)
                };
                body.applied_health = ped.health_pct;
                body.last_engine_health = unsafe { engine_read_ped_health(base, &cv, ped_ptr) };
            }
            self.server_ped_bodies.insert(id, body);
        }
        self.scratch_server_ped_wanted = wanted;

        // 3. Keep each body in step with the server.
        let local_handle = if is_plausible_user_ptr(local_ped) {
            read_u32_safe(local_ped + ENTITY_HANDLE_OFF).unwrap_or(0)
        } else {
            0
        };
        let local_guid = (local_handle != 0)
            .then(|| unsafe { entity_ptr_to_native_guid(base, &cv, local_ped) })
            .flatten();
        let mem = crate::process_mem::SelfProcessMemory::new();
        let flag_proven = self.shared_npcs.hit_flag_proven();
        let mut flag_proven_now = false;
        let mut respawn = Vec::new();
        for (&id, body) in &mut self.server_ped_bodies {
            let Some(ped) = self.replicated_peds.get(&id) else {
                continue;
            };
            if is_in_spawn_visibility_grace(body.spawned_at, now, body.ticks_since_spawn) {
                body.ticks_since_spawn = body.ticks_since_spawn.saturating_add(1);
                continue;
            }
            body.ticks_since_spawn = body.ticks_since_spawn.saturating_add(1);
            let guid = unsafe { entity_ptr_to_native_guid(base, &cv, body.ped_ptr) };

            match plan_body_health(body, ped) {
                BodyHealthStep::Kill => {
                    unsafe { apply_npc_death_to_ped(base, &cv, body.ped_ptr) };
                    body.death_applied = true;
                    body.applied_health = 0;
                    continue;
                }
                BodyHealthStep::Respawn => {
                    respawn.push(id);
                    continue;
                }
                BodyHealthStep::Nothing if body.death_applied => continue,
                _ => {}
            }

            let protected = body_is_protected(ped);
            if body.protected_applied != Some(protected) {
                let _ = unsafe {
                    engine_apply_remote_ped_pvp(
                        base,
                        &cv,
                        body.ped_ptr,
                        plan_remote_ped_pvp(!protected, false),
                    )
                };
                body.protected_applied = Some(protected);
            }
            // Hold the server's position; a ped that is not frozen may finish a hit reaction
            // first.
            let cur = read_entity_pos(body.ped_ptr).unwrap_or(ped.pos);
            let reacting = !ped.frozen
                && unsafe { has_active_hit_reaction_or_ragdoll(base, &ext, body.handle) };
            if !reacting
                && dist_sq_3d(cur, ped.pos)
                    > SERVER_PED_BODY_MAX_DRIFT_M * SERVER_PED_BODY_MAX_DRIFT_M
            {
                unsafe { engine_set_ped_pos(base, &ws, body.ped_ptr, ped.pos, true, true) };
                unsafe { engine_set_ped_heading(base, &ws, body.ped_ptr, ped.heading) };
            }

            // Measure a local drop, report it if it was the local player's, then put the body
            // back at the server's health.
            let cur_hp = unsafe { engine_read_ped_health(base, &cv, body.ped_ptr) };
            let prev_hp = body.last_engine_health;
            body.last_engine_health = cur_hp;
            let dropped = has_measured_engine_health_drop(prev_hp, cur_hp);
            if dropped && !protected && local_handle != 0 {
                let rec = read_ped_ecs_damage_record(&mem, base, &ext, body.handle);
                let record_names_local = rec
                    .and_then(|r| r.other_source(body.handle))
                    .is_some_and(|src| src == local_handle);
                let flag_names_local = match (guid, local_guid) {
                    (Some(bg), Some(lg)) => {
                        let mut args =
                            crate::native_hashes::args_has_entity_been_damaged_by_entity(bg, lg);
                        unsafe {
                            crate::native_invoker::invoke_sync_optional(
                                crate::native_hashes::HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY,
                                &mut args,
                            )
                        }
                        .map(|r| r.as_bool())
                    }
                    _ => None,
                };
                if flag_names_local == Some(true) {
                    flag_proven_now = true;
                }
                let by_local = crate::shared_npcs::local_player_caused_drop(
                    body.stale_local_damage_record,
                    crate::shared_npcs::RemoteNpcHitEvidence {
                        record_names_local,
                        flag_names_local,
                    },
                    flag_proven || flag_proven_now,
                );
                let cooled = body
                    .last_report_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= SERVER_PED_HIT_REPORT_COOLDOWN);
                if by_local && cooled {
                    let max_hp = unsafe { engine_read_ped_max_health(base, &cv, body.ped_ptr) }
                        .unwrap_or(100.0);
                    let dead_thresh =
                        unsafe { engine_read_ped_dead_threshold(base, &cv, body.ped_ptr) };
                    if let Some(damage) =
                        measure_remote_npc_damage_drop(prev_hp, cur_hp, dead_thresh, max_hp)
                    {
                        let weapon_hash = rec
                            .and_then(|r| r.cause_hash)
                            .filter(|&h| h != 0)
                            .unwrap_or(held_weapon);
                        body.last_report_at = Some(now);
                        reports.push(NpcDamageWire {
                            net_id: id,
                            owner_epoch: 0,
                            attacker: local_pid,
                            damage,
                            weapon_hash,
                            hit_pos: read_entity_pos(body.ped_ptr)
                                .filter(|p| is_valid_world_pos(*p))
                                .unwrap_or(ped.pos),
                        });
                    }
                }
            }
            let target = match plan_body_health(body, ped) {
                BodyHealthStep::Set(pct) => Some(pct),
                _ if dropped => Some(body.applied_health),
                _ => None,
            };
            if let Some(pct) = target {
                unsafe { clear_ped_last_damage_state(guid) };
                let _ = unsafe {
                    engine_set_ped_health(base, &cv, body.ped_ptr, f32::from(pct.max(1)), false)
                };
                unsafe { clear_ped_last_damage_state(guid) };
                body.applied_health = pct;
                body.last_engine_health = unsafe { engine_read_ped_health(base, &cv, body.ped_ptr) };
                body.stale_local_damage_record = local_handle != 0
                    && read_ped_ecs_damage_record(&mem, base, &ext, body.handle)
                        .and_then(|r| r.other_source(body.handle))
                        .is_some_and(|src| src == local_handle);
            }
        }
        if flag_proven_now {
            self.shared_npcs.note_hit_flag_proven();
        }
        for id in respawn {
            if let Some(body) = self.server_ped_bodies.remove(&id)
                && is_valid_ped_entity(body.ped_ptr, body.handle, body.vtable)
            {
                unsafe { engine_destroy_ped(base, &ws, body.ped_ptr) };
            }
        }
        reports
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ped(x: f32, hp: u8, dead: bool) -> ReplicatedServerPed {
        ReplicatedServerPed {
            net_id: NetEntityId(1),
            model_hash: 0x1234,
            pos: [x, 0.0, 0.0],
            heading: 0.0,
            frozen: false,
            invincible: false,
            routing_bucket: 0,
            scenario: String::new(),
            owner_resource: "city".into(),
            meta_json: String::new(),
            health_pct: hp,
            dead,
            damageable: true,
        }
    }

    fn body(applied: u8, died: bool) -> ServerPedBody {
        ServerPedBody {
            model: 0x1234,
            ped_ptr: 0x10_0000,
            handle: 1,
            vtable: 0x20_0000,
            spawned_at: Instant::now(),
            ticks_since_spawn: 0,
            applied_health: applied,
            death_applied: died,
            protected_applied: None,
            last_engine_health: None,
            last_report_at: None,
            stale_local_damage_record: false,
        }
    }

    #[test]
    fn nearest_bodies_within_the_radius_with_hysteresis() {
        let mut peds = BTreeMap::new();
        for i in 0..40u32 {
            peds.insert(NetEntityId(i + 1), ped(i as f32 * 3.0, 100, false));
        }
        peds.insert(NetEntityId(100), ped(SERVER_PED_BODY_RADIUS_M + 5.0, 100, false));
        let mut existing = BTreeMap::new();
        let mut out = Vec::new();
        select_server_ped_bodies(&peds, &existing, [0.0; 3], &mut out);
        assert_eq!(out.len(), MAX_SERVER_PED_BODIES);
        assert_eq!(out[0].1, NetEntityId(1));
        assert!(!out.iter().any(|(_, id)| *id == NetEntityId(100)));

        // A body already out stays until it is past the hysteresis band.
        let mut few = BTreeMap::new();
        few.insert(NetEntityId(100), ped(SERVER_PED_BODY_RADIUS_M + 5.0, 100, false));
        existing.insert(NetEntityId(100), body(100, false));
        select_server_ped_bodies(&few, &existing, [0.0; 3], &mut out);
        assert_eq!(out, vec![(out[0].0, NetEntityId(100))]);
        existing.clear();
        select_server_ped_bodies(&few, &existing, [0.0; 3], &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn health_steps_follow_the_server() {
        assert_eq!(plan_body_health(&body(100, false), &ped(0.0, 100, false)), BodyHealthStep::Nothing);
        assert_eq!(plan_body_health(&body(100, false), &ped(0.0, 60, false)), BodyHealthStep::Set(60));
        assert_eq!(plan_body_health(&body(60, false), &ped(0.0, 0, true)), BodyHealthStep::Kill);
        assert_eq!(plan_body_health(&body(0, true), &ped(0.0, 0, true)), BodyHealthStep::Nothing);
        assert_eq!(plan_body_health(&body(0, true), &ped(0.0, 50, false)), BodyHealthStep::Respawn);
    }

    #[test]
    fn protection() {
        let mut p = ped(0.0, 100, false);
        assert!(!body_is_protected(&p));
        p.invincible = true;
        assert!(body_is_protected(&p));
        p.invincible = false;
        p.damageable = false;
        assert!(body_is_protected(&p));
    }
}

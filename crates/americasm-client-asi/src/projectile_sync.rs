use crate::overlay_ui::WorldMarkerRender;
use americasm_proto::{PlayerId, SyncedProjectileEvent};
use std::time::{Duration, Instant};

#[derive(Default)]
struct ProjectileSync {}

impl ProjectileSync {
    fn receive(&mut self, _: PlayerId, _: PlayerId, _: &[u8], _: Instant) {}

    fn append_markers(&mut self, _: Instant, _: &mut Vec<WorldMarkerRender>) {}

    fn sample(&mut self, _: PlayerId, _: u32, _: usize, _: Instant) -> Vec<SyncedProjectileEvent> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: u32) -> SyncedProjectileEvent {
        SyncedProjectileEvent {
            shooter_id: PlayerId(4),
            weapon_hash: 0,
            projectile_hash: id,
            origin: [0.0, 0.0, 10.0],
            velocity: [2.0, 0.0, 0.0],
            target_net_id: None,
            fuse_ms: 1000,
        }
    }

    fn markers(sync: &mut ProjectileSync, now: Instant) -> Vec<WorldMarkerRender> {
        let mut out = Vec::new();
        sync.append_markers(now, &mut out);
        out
    }

    #[test]
    fn projectile_visual_only_accepts_remote_server_reports_then_settles_and_expires() {
        let mut sync = ProjectileSync::default();
        let now = Instant::now();
        let local = PlayerId(5);
        let bytes = event(2).encode_array().unwrap();
        sync.receive(PlayerId(4), local, &bytes, now);
        sync.receive(PlayerId::SERVER, PlayerId(4), &bytes, now);
        sync.receive(PlayerId::SERVER, local, &bytes[..39], now);
        assert!(markers(&mut sync, now).is_empty());
        sync.receive(PlayerId::SERVER, local, &bytes, now);
        let later = now + Duration::from_millis(500);
        let moving = markers(&mut sync, later);
        assert_eq!(moving.len(), 1);
        assert!((moving[0].pos[0] - 1.0).abs() < 0.001);
        let mut stop = event(2);
        stop.origin = [1.0, 0.0, 8.0];
        stop.velocity = [0.0; 3];
        sync.receive(
            PlayerId::SERVER,
            local,
            &stop.encode_array().unwrap(),
            later,
        );
        let settled = markers(&mut sync, later + Duration::from_secs(1));
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].handle, moving[0].handle);
        assert_eq!(settled[0].pos[0], 1.0);
        assert!(markers(&mut sync, now + Duration::from_secs(4)).is_empty());
    }

    #[test]
    fn projectile_visual_live_cap_evicts_oldest_without_reusing_active_handles() {
        let mut sync = ProjectileSync::default();
        let now = Instant::now();
        for id in 1..=40 {
            let mut item = event(id);
            item.origin[0] = id as f32;
            sync.receive(
                PlayerId::SERVER,
                PlayerId(5),
                &item.encode_array().unwrap(),
                now,
            );
        }
        let out = markers(&mut sync, now);
        assert_eq!(out.len(), 32);
        assert!(out.iter().all(|m| m.pos[0] >= 9.0));
        let ids: std::collections::HashSet<_> = out.iter().map(|m| m.handle).collect();
        assert_eq!(ids.len(), 32);
    }

    #[test]
    fn projectile_visual_samples_only_local_live_slots_and_sends_once_per_generation() {
        let mut sync = ProjectileSync::default();
        let mut pool = [0_u64; 8];
        let mut slot = [0_u64; 96];
        #[repr(align(16))]
        struct Entity([u64; 32]);
        let mut entity = Entity([0; 32]);
        let mut flag = 1_u32 | (1 << 17);
        pool[0] = slot.as_ptr() as u64;
        pool[1] = (1_u64 << 32) | 768;
        pool[2] = 1;
        pool[5] = std::ptr::addr_of!(flag) as u64;
        pool[6] = 1;
        slot[1] = entity.0.as_ptr() as u64 | 3;
        slot[2] = 17;
        slot[5] = 123_u64 << 32;
        entity.0[14] = u64::from(1.0_f32.to_bits());
        let ptr = pool.as_ptr() as usize;
        let now = Instant::now();
        let mut step =
            |owner, ms| sync.sample(PlayerId(4), owner, ptr, now + Duration::from_millis(ms));
        assert!(step(111, 0).is_empty());
        assert!(step(123, 10).is_empty());
        entity.0[14] = u64::from(2.0_f32.to_bits());
        let first = step(123, 60);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].projectile_hash, 17);
        assert_eq!(first[0].origin[0], 1.0);
        assert!((first[0].velocity[0] - 20.0).abs() < 0.01);
        entity.0[14] = u64::from(3.0_f32.to_bits());
        assert!(step(123, 110).is_empty());
        flag = 1 | (2 << 17);
        std::hint::black_box(&flag);
        assert!(step(123, 160).is_empty());
        entity.0[14] = u64::from(4.0_f32.to_bits());
        assert_eq!(step(123, 210).len(), 1);
        flag = 0;
        assert!(step(123, 260).is_empty());
        std::hint::black_box((flag, entity, slot));
    }
}

//! Shots on other players' cars.
//!
//! A copy of someone else's car can't take damage in our game (it is driven by physics we don't
//! own, so it is made damage-proof). Without this a bullet on another player's car did nothing.
//!
//! The shooter's game checks its shot against the boxes of the cars it sees and sends the hit,
//! in the car's own frame, on [`EVENT_LMP3_VEHICLE_SHOT`]. The server checks it, works out the
//! damage from the shooter's weapon, and forwards it to the car's driver (or owner, when parked).
//! That game takes the damage on the real car, and the normal condition sync shows it to everyone.
//!
//! Plain functions, tested without the game.

use crate::game_weapons::{WeaponGroup, weapon_group};
use crate::types::{NetEntityId, PlayerId};

/// Shooter -> server report and server -> owner forward.
pub const EVENT_LMP3_VEHICLE_SHOT: &str = "__americasm:lmp3:veh_shot";

/// Car box used for hits, in the car's own frame (x right, y forward, z up), metres.
/// One size for every car: close enough for cars and vans, generous for bikes.
pub const CAR_HALF_EXTENTS: [f32; 3] = [1.0, 2.4, 0.75];
/// The box centre sits this far above the car's origin.
pub const CAR_BOX_CENTRE_Z: f32 = 0.25;

/// Hits ahead of this (local y) are in the engine bay.
pub const ENGINE_BAY_Y: f32 = 1.0;

/// The server takes at most this many car hits per shooter per second.
pub const MAX_VEHICLE_SHOTS_PER_SEC: u32 = 20;
/// The car must be at most this far from the shooter.
pub const MAX_VEHICLE_SHOT_RANGE_M: f32 = 300.0;

/// Damage one hit does, as `(body, engine)` on the `0..=1` health scale, by weapon group.
pub fn group_damage(group: WeaponGroup) -> f32 {
    match group {
        WeaponGroup::Pistol => 0.010,
        WeaponGroup::Revolver => 0.020,
        WeaponGroup::Smg => 0.008,
        WeaponGroup::Rifle => 0.012,
        WeaponGroup::Shotgun => 0.030,
        WeaponGroup::Sniper => 0.050,
        WeaponGroup::Heavy => 0.015,
        WeaponGroup::Unarmed
        | WeaponGroup::Melee
        | WeaponGroup::Launcher
        | WeaponGroup::Thrown
        | WeaponGroup::StunGun => 0.0,
    }
}

/// What a hit does to the car.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleShotDamage {
    pub body: f32,
    pub engine: f32,
    /// Tyre index (the condition sync's), or `None`.
    pub tyre: Option<u8>,
}

/// Damage for a hit at `local` (car frame) with `weapon_hash`. `None` for weapons that do none.
pub fn shot_damage(weapon_hash: u32, local: [f32; 3]) -> Option<VehicleShotDamage> {
    let base = group_damage(weapon_group(weapon_hash)?);
    if base <= 0.0 {
        return None;
    }
    let in_bay = local[1] >= ENGINE_BAY_Y;
    let tyre = tyre_at(local);
    Some(VehicleShotDamage {
        body: base,
        engine: if in_bay { base * 1.5 } else { base * 0.25 },
        tyre,
    })
}

/// The tyre a low hit at a wheel corner lands on: 0 front left, 1 front right, 4 rear left,
/// 5 rear right (the game's tyre indices; needs an in-game check on this build).
pub fn tyre_at(local: [f32; 3]) -> Option<u8> {
    let low = local[2] < CAR_BOX_CENTRE_Z - 0.4;
    let side = local[0].abs() > 0.6;
    let along = local[1].abs();
    if !(low && side && (1.0..=2.0).contains(&along)) {
        return None;
    }
    Some(match (local[1] > 0.0, local[0] < 0.0) {
        (true, true) => 0,
        (true, false) => 1,
        (false, true) => 4,
        (false, false) => 5,
    })
}

fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [x, y, z, w] = q;
    let u = [x, y, z];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let t = cross(u, v).map(|c| 2.0 * c);
    let ut = cross(u, t);
    [
        v[0] + w * t[0] + ut[0],
        v[1] + w * t[1] + ut[1],
        v[2] + w * t[2] + ut[2],
    ]
}

fn normalized(q: [f32; 4]) -> Option<[f32; 4]> {
    let n = q.iter().map(|c| c * c).sum::<f32>().sqrt();
    (n.is_finite() && n > 1e-3).then(|| q.map(|c| c / n))
}

/// World vector into the car frame.
pub fn world_to_local(rot_quat: [f32; 4], v: [f32; 3]) -> Option<[f32; 3]> {
    let q = normalized(rot_quat)?;
    Some(quat_rotate([-q[0], -q[1], -q[2], q[3]], v))
}

/// Ray (`origin`, unit `dir`, up to `max_dist`) against a car's box. Returns the distance along
/// the ray and the hit point in the car frame.
pub fn ray_hits_car(
    origin: [f32; 3],
    dir: [f32; 3],
    max_dist: f32,
    car_pos: [f32; 3],
    car_rot: [f32; 4],
) -> Option<(f32, [f32; 3])> {
    let rel = [
        origin[0] - car_pos[0],
        origin[1] - car_pos[1],
        origin[2] - car_pos[2] - CAR_BOX_CENTRE_Z,
    ];
    let o = world_to_local(car_rot, rel)?;
    let d = world_to_local(car_rot, dir)?;
    let mut t_min = 0.0f32;
    let mut t_max = max_dist;
    for k in 0..3 {
        let h = CAR_HALF_EXTENTS[k];
        if d[k].abs() < 1e-6 {
            if o[k].abs() > h {
                return None;
            }
            continue;
        }
        let a = (-h - o[k]) / d[k];
        let b = (h - o[k]) / d[k];
        let (lo, hi) = if a < b { (a, b) } else { (b, a) };
        t_min = t_min.max(lo);
        t_max = t_max.min(hi);
        if t_min > t_max {
            return None;
        }
    }
    // Starting inside the box (shooting from a seat): not a hit on this car.
    if t_min <= 0.0 {
        return None;
    }
    let local = [
        o[0] + d[0] * t_min,
        o[1] + d[1] * t_min,
        o[2] + d[2] * t_min + CAR_BOX_CENTRE_Z,
    ];
    Some((t_min, local))
}

/// One hit on a car. The shooter sends it with zero damage; the server fills damage in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleShotWire {
    pub net_id: NetEntityId,
    pub attacker: PlayerId,
    pub weapon_hash: u32,
    /// Hit point in the car frame (origin at the car's origin).
    pub local_hit: [f32; 3],
    /// Body and engine damage, `0..=1` scale, quantized to 1/65535.
    pub body: f32,
    pub engine: f32,
    /// Tyre index or `None`.
    pub tyre: Option<u8>,
}

impl VehicleShotWire {
    /// `4 + 2 + 4 + 12 + 2 + 2 + 1 = 27 B`.
    pub const WIRE_LEN: usize = 27;

    pub fn encode(&self) -> Option<Vec<u8>> {
        if !self.net_id.is_valid()
            || !self.local_hit.iter().all(|v| v.is_finite() && v.abs() <= 8.0)
        {
            return None;
        }
        let q = |v: f32| ((v.clamp(0.0, 1.0) * 65_535.0).round() as u16).to_le_bytes();
        let mut out = Vec::with_capacity(Self::WIRE_LEN);
        out.extend_from_slice(&self.net_id.raw().to_le_bytes());
        out.extend_from_slice(&self.attacker.raw().to_le_bytes());
        out.extend_from_slice(&self.weapon_hash.to_le_bytes());
        for c in self.local_hit {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&q(self.body));
        out.extend_from_slice(&q(self.engine));
        out.push(self.tyre.unwrap_or(u8::MAX));
        Some(out)
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != Self::WIRE_LEN {
            return None;
        }
        let net_id = NetEntityId(u32::from_le_bytes(b[0..4].try_into().ok()?));
        if !net_id.is_valid() {
            return None;
        }
        let f = |i: usize| -> Option<f32> {
            let v = f32::from_le_bytes(b[i..i + 4].try_into().ok()?);
            (v.is_finite() && v.abs() <= 8.0).then_some(v)
        };
        let uq = |i: usize| f32::from(u16::from_le_bytes([b[i], b[i + 1]])) / 65_535.0;
        Some(Self {
            net_id,
            attacker: PlayerId(u16::from_le_bytes([b[4], b[5]])),
            weapon_hash: u32::from_le_bytes(b[6..10].try_into().ok()?),
            local_hit: [f(10)?, f(14)?, f(18)?],
            body: uq(22),
            engine: uq(24),
            tyre: (b[26] < 6).then_some(b[26]),
        })
    }
}

/// Per-shooter rate limit: at most [`MAX_VEHICLE_SHOTS_PER_SEC`] in each one-second window.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShotRate {
    window_start_ms: u64,
    count: u32,
}

impl ShotRate {
    /// `true` when one more hit is allowed at `now_ms` (and counts it).
    pub fn allow(&mut self, now_ms: u64) -> bool {
        if now_ms.saturating_sub(self.window_start_ms) >= 1_000 {
            self.window_start_ms = now_ms;
            self.count = 0;
        }
        if self.count >= MAX_VEHICLE_SHOTS_PER_SEC {
            return false;
        }
        self.count += 1;
        true
    }

    pub fn window_start_ms(&self) -> u64 {
        self.window_start_ms
    }
}

/// Server check of a shooter's report. `weapon_hash` is the server's own idea of the shooter's
/// weapon. Returns the forward for the car's owner, or `None` to drop it.
pub fn validate(
    report: &VehicleShotWire,
    shooter: PlayerId,
    shooter_pos: [f32; 3],
    shooter_alive: bool,
    weapon_hash: u32,
    car_pos: [f32; 3],
) -> Option<VehicleShotWire> {
    if !shooter_alive {
        return None;
    }
    let d2: f32 = (0..3).map(|k| (car_pos[k] - shooter_pos[k]).powi(2)).sum();
    if !d2.is_finite() || d2 > MAX_VEHICLE_SHOT_RANGE_M * MAX_VEHICLE_SHOT_RANGE_M {
        return None;
    }
    let h = CAR_HALF_EXTENTS;
    let l = report.local_hit;
    let slack = 0.25;
    if l[0].abs() > h[0] + slack
        || l[1].abs() > h[1] + slack
        || (l[2] - CAR_BOX_CENTRE_Z).abs() > h[2] + slack
    {
        return None;
    }
    let dmg = shot_damage(weapon_hash, l)?;
    Some(VehicleShotWire {
        net_id: report.net_id,
        attacker: shooter,
        weapon_hash,
        local_hit: l,
        body: dmg.body,
        engine: dmg.engine,
        tyre: dmg.tyre,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_weapons::GROUP_ITEMS;

    fn item(g: WeaponGroup) -> u32 {
        GROUP_ITEMS.iter().find(|(gg, _)| *gg == g).unwrap().1[0]
    }

    const IDENT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

    #[test]
    fn ray_from_the_side_hits_the_door() {
        let (t, local) =
            ray_hits_car([10.0, 0.0, 0.5], [-1.0, 0.0, 0.0], 50.0, [0.0; 3], IDENT).unwrap();
        assert!((t - 9.0).abs() < 1e-4);
        assert!((local[0] - 1.0).abs() < 1e-4);
        assert!(local[1].abs() < 1e-4);
    }

    #[test]
    fn ray_that_passes_by_misses_and_range_counts() {
        assert!(ray_hits_car([10.0, 5.0, 0.5], [-1.0, 0.0, 0.0], 50.0, [0.0; 3], IDENT).is_none());
        assert!(ray_hits_car([10.0, 0.0, 0.5], [-1.0, 0.0, 0.0], 5.0, [0.0; 3], IDENT).is_none());
        // From inside the car (a passenger shooting out).
        assert!(ray_hits_car([0.0, 0.0, 0.5], [-1.0, 0.0, 0.0], 50.0, [0.0; 3], IDENT).is_none());
    }

    #[test]
    fn rotated_car_uses_its_own_frame() {
        // Car turned 90 degrees about z: its forward (+y) points along world -x.
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let rot = [0.0, 0.0, s, s];
        let (_, local) =
            ray_hits_car([-10.0, 0.0, 0.5], [1.0, 0.0, 0.0], 50.0, [0.0; 3], rot).unwrap();
        // Coming from world -x = the car's front.
        assert!((local[1] - CAR_HALF_EXTENTS[1]).abs() < 1e-3, "{local:?}");
        let dmg = shot_damage(item(WeaponGroup::Rifle), local).unwrap();
        assert!(dmg.engine > dmg.body);
    }

    #[test]
    fn damage_by_weapon_and_spot() {
        let rifle = item(WeaponGroup::Rifle);
        let side = shot_damage(rifle, [1.0, 0.0, 0.5]).unwrap();
        assert!(side.engine < side.body && side.tyre.is_none());
        assert!(shot_damage(item(WeaponGroup::Melee), [1.0, 0.0, 0.5]).is_none());
        let wheel = shot_damage(rifle, [-1.0, 1.5, -0.4]).unwrap();
        assert_eq!(wheel.tyre, Some(0));
        assert_eq!(tyre_at([1.0, -1.5, -0.4]), Some(5));
    }

    #[test]
    fn wire_round_trip_and_rejects() {
        let w = VehicleShotWire {
            net_id: NetEntityId(77),
            attacker: PlayerId(3),
            weapon_hash: 0xDEAD_BEEF,
            local_hit: [1.0, -0.5, 0.25],
            body: 0.012,
            engine: 0.003,
            tyre: Some(4),
        };
        let b = w.encode().unwrap();
        assert_eq!(b.len(), VehicleShotWire::WIRE_LEN);
        let d = VehicleShotWire::decode(&b).unwrap();
        assert_eq!(d.net_id, w.net_id);
        assert_eq!(d.tyre, Some(4));
        assert!((d.body - 0.012).abs() < 1e-4);
        assert!(VehicleShotWire::decode(&b[1..]).is_none());
        let mut bad = w;
        bad.local_hit[0] = f32::NAN;
        assert!(bad.encode().is_none());
    }

    #[test]
    fn server_checks_range_box_life_and_rate() {
        let rifle = item(WeaponGroup::Rifle);
        let r = VehicleShotWire {
            net_id: NetEntityId(5),
            attacker: PlayerId::NONE,
            weapon_hash: 0,
            local_hit: [1.0, 2.0, 0.3],
            body: 1.0,
            engine: 1.0,
            tyre: None,
        };
        let fwd = validate(&r, PlayerId(9), [0.0; 3], true, rifle, [10.0, 0.0, 0.0]).unwrap();
        assert_eq!(fwd.attacker, PlayerId(9));
        assert!(fwd.body < 0.1, "server sets the damage, not the shooter");
        assert!(validate(&r, PlayerId(9), [0.0; 3], false, rifle, [10.0, 0.0, 0.0]).is_none());
        assert!(validate(&r, PlayerId(9), [0.0; 3], true, rifle, [400.0, 0.0, 0.0]).is_none());
        let mut far = r;
        far.local_hit = [5.0, 0.0, 0.0];
        assert!(validate(&far, PlayerId(9), [0.0; 3], true, rifle, [10.0, 0.0, 0.0]).is_none());

        let mut rate = ShotRate::default();
        let allowed = (0..30).filter(|_| rate.allow(5_000)).count();
        assert_eq!(allowed as u32, MAX_VEHICLE_SHOTS_PER_SEC);
        assert!(rate.allow(6_000));
    }
}

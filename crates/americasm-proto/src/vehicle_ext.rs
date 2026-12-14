//! Change-only `V3_VEHICLE_EXTENDED` (`1 << 12`) vehicle state replication codec.
//!
//! Zero idle cost: unchanged fields occupy 0 bytes and idle vehicles emit 0 packets.
//! Health values use RAGE9's normalized `0.0..=1.0` range (with automatic backwards-compatible
//! normalization if a 2.0 sender supplies `0.0..=1000.0`).

use crate::codec::CodecError;
use crate::types::{MAX_EVENT_PAYLOAD_LEN, NetEntityId};

/// Built-in reliable NetEvent name carrying compact change-only [`VehicleExtendedDelta`] payloads.
pub const EVENT_LMP3_VEHICLE_EXT: &str = "__americasm:lmp3:veh_ext";

/// Maximum ASCII byte length of a synced vehicle license plate.
pub const MAX_VEHICLE_PLATE_LEN: usize = 8;

/// Dirty-mask bits for [`VehicleExtendedDelta`].
pub mod veh_ext_dirty {
    pub const ENGINE_HEALTH: u16 = 1 << 0;
    pub const BODY_HEALTH: u16 = 1 << 1;
    pub const PETROL_HEALTH: u16 = 1 << 2;
    pub const TYRE_BURST_MASK: u16 = 1 << 3;
    pub const WINDOW_SMASH_MASK: u16 = 1 << 4;
    pub const DOOR_OPEN_MASK: u16 = 1 << 5;
    pub const DOOR_MISSING_MASK: u16 = 1 << 6;
    pub const DIRT_LEVEL: u16 = 1 << 7;
    pub const SIREN_PATTERN: u16 = 1 << 8;
    pub const INDICATORS: u16 = 1 << 9;
    pub const PLATE: u16 = 1 << 10;
    pub const LOOK_RECIPE: u16 = 1 << 11;
    /// One [`super::veh_status`] byte: burnout, wrecked.
    pub const STATUS: u16 = 1 << 12;

    pub const ALL_KNOWN: u16 = (1 << 13) - 1;
}

/// Bits of [`VehicleExtendedState::status`].
pub mod veh_status {
    /// The driver is doing a burnout (wheels spinning on the spot).
    pub const BURNOUT: u8 = 1 << 0;
    /// The car blew up in its driver's game; its copies blow up too.
    pub const WRECKED: u8 = 1 << 1;

    pub const ALL_KNOWN: u8 = BURNOUT | WRECKED;
}

/// Normalizes a vehicle health value onto RAGE9's `0.0..=1.0` scale.
/// Legacy 2.0 values (`> 1.0`, e.g. `0.0..=1000.0`) are scaled by `1 / 1000` cleanly.
#[inline]
pub fn normalize_rage9_vehicle_health(raw: f32) -> f32 {
    if !raw.is_finite() || raw <= 0.0 {
        return 0.0;
    }
    if raw > 1.0 {
        (raw / 1_000.0).clamp(0.0, 1.0)
    } else {
        raw.clamp(0.0, 1.0)
    }
}

/// Sanitizes a vehicle license plate into `<= 8` uppercase ASCII characters (`A-Z`, `0-9`, ` `, `-`).
pub fn sanitize_vehicle_plate(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == ' ' || *c == '-')
        .take(MAX_VEHICLE_PLATE_LEN)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// 5-category vehicle look recipe (`PAINT1/2/3_COLOUR`, `PAINT1_TYPE`, `LIVERY`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct VehicleLookRecipe {
    pub paint1_colour: u32,
    pub paint2_colour: u32,
    pub paint3_colour: u32,
    pub paint1_type: u8,
    pub livery_hash: u64,
}

/// Full authoritative extended state for a networked vehicle (`V3_VEHICLE_EXTENDED`).
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleExtendedState {
    pub net_id: NetEntityId,
    /// Normalized engine health (`0.0..=1.0`).
    pub engine_health: f32,
    /// Normalized body health (`0.0..=1.0`).
    pub body_health: f32,
    /// Normalized petrol tank health (`0.0..=1.0`).
    pub petrol_health: f32,
    pub tyre_burst_mask: u8,
    pub window_smash_mask: u8,
    pub door_open_mask: u8,
    pub door_missing_mask: u8,
    /// Surface dirtiness (`0.0..=1.0`).
    pub dirt_level: f32,
    pub siren_pattern: u8,
    /// Turn signals (`0 = off`, `1 = left`, `2 = right`, `3 = hazard`).
    pub indicators: u8,
    pub plate: String,
    pub look_recipe: VehicleLookRecipe,
    /// [`veh_status`] bits.
    pub status: u8,
}

impl Default for VehicleExtendedState {
    fn default() -> Self {
        Self {
            net_id: NetEntityId::NONE,
            engine_health: 1.0,
            body_health: 1.0,
            petrol_health: 1.0,
            tyre_burst_mask: 0,
            window_smash_mask: 0,
            door_open_mask: 0,
            door_missing_mask: 0,
            dirt_level: 0.0,
            siren_pattern: 0,
            indicators: 0,
            plate: String::new(),
            look_recipe: VehicleLookRecipe::default(),
            status: 0,
        }
    }
}

#[inline]
fn quantize_unit_f32_u16(v: f32) -> u16 {
    let clamped = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    (clamped * 65_535.0).round() as u16
}

#[inline]
fn dequantize_unit_u16_f32(q: u16) -> f32 {
    f32::from(q) / 65_535.0
}

#[inline]
fn quantize_unit_f32_u8(v: f32) -> u8 {
    let clamped = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    (clamped * 255.0).round() as u8
}

#[inline]
fn dequantize_unit_u8_f32(q: u8) -> f32 {
    f32::from(q) / 255.0
}

impl VehicleExtendedState {
    /// Creates a healthy default extended state for `net_id`.
    pub fn new(net_id: NetEntityId) -> Self {
        Self {
            net_id,
            ..Self::default()
        }
    }

    /// Normalizes all floating-point bounds and sanitizes plate text in-place.
    pub fn sanitize(&mut self) {
        self.engine_health = normalize_rage9_vehicle_health(self.engine_health);
        self.body_health = normalize_rage9_vehicle_health(self.body_health);
        self.petrol_health = normalize_rage9_vehicle_health(self.petrol_health);
        self.dirt_level = if self.dirt_level.is_finite() {
            self.dirt_level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.indicators &= 0x03;
        self.plate = sanitize_vehicle_plate(&self.plate);
    }

    /// Computes a minimal change-only [`VehicleExtendedDelta`] from `self` to `next`.
    /// Returns `None` when every quantized field is identical (zero idle network cost).
    pub fn diff(&self, next: &Self) -> Option<VehicleExtendedDelta> {
        let mut mask = 0u16;
        let self_eng = normalize_rage9_vehicle_health(self.engine_health);
        let self_body = normalize_rage9_vehicle_health(self.body_health);
        let self_petrol = normalize_rage9_vehicle_health(self.petrol_health);
        let self_dirt = if self.dirt_level.is_finite() {
            self.dirt_level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let self_plate = sanitize_vehicle_plate(&self.plate);

        let next_eng = normalize_rage9_vehicle_health(next.engine_health);
        let next_body = normalize_rage9_vehicle_health(next.body_health);
        let next_petrol = normalize_rage9_vehicle_health(next.petrol_health);
        let next_dirt = if next.dirt_level.is_finite() {
            next.dirt_level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let next_ind = next.indicators & 0x03;
        let next_plate = sanitize_vehicle_plate(&next.plate);

        if quantize_unit_f32_u16(self_eng) != quantize_unit_f32_u16(next_eng) {
            mask |= veh_ext_dirty::ENGINE_HEALTH;
        }
        if quantize_unit_f32_u16(self_body) != quantize_unit_f32_u16(next_body) {
            mask |= veh_ext_dirty::BODY_HEALTH;
        }
        if quantize_unit_f32_u16(self_petrol) != quantize_unit_f32_u16(next_petrol) {
            mask |= veh_ext_dirty::PETROL_HEALTH;
        }
        if self.tyre_burst_mask != next.tyre_burst_mask {
            mask |= veh_ext_dirty::TYRE_BURST_MASK;
        }
        if self.window_smash_mask != next.window_smash_mask {
            mask |= veh_ext_dirty::WINDOW_SMASH_MASK;
        }
        if self.door_open_mask != next.door_open_mask {
            mask |= veh_ext_dirty::DOOR_OPEN_MASK;
        }
        if self.door_missing_mask != next.door_missing_mask {
            mask |= veh_ext_dirty::DOOR_MISSING_MASK;
        }
        if quantize_unit_f32_u8(self_dirt) != quantize_unit_f32_u8(next_dirt) {
            mask |= veh_ext_dirty::DIRT_LEVEL;
        }
        if self.siren_pattern != next.siren_pattern {
            mask |= veh_ext_dirty::SIREN_PATTERN;
        }
        if (self.indicators & 0x03) != next_ind {
            mask |= veh_ext_dirty::INDICATORS;
        }
        if self_plate != next_plate {
            mask |= veh_ext_dirty::PLATE;
        }
        if self.look_recipe != next.look_recipe {
            mask |= veh_ext_dirty::LOOK_RECIPE;
        }
        let next_status = next.status & veh_status::ALL_KNOWN;
        if (self.status & veh_status::ALL_KNOWN) != next_status {
            mask |= veh_ext_dirty::STATUS;
        }
        if mask == 0 {
            return None;
        }
        Some(VehicleExtendedDelta {
            net_id: next.net_id,
            dirty_mask: mask,
            engine_health: next_eng,
            body_health: next_body,
            petrol_health: next_petrol,
            tyre_burst_mask: next.tyre_burst_mask,
            window_smash_mask: next.window_smash_mask,
            door_open_mask: next.door_open_mask,
            door_missing_mask: next.door_missing_mask,
            dirt_level: next_dirt,
            siren_pattern: next.siren_pattern,
            indicators: next_ind,
            plate: next_plate,
            look_recipe: next.look_recipe,
            status: next_status,
        })
    }

    /// Computes a non-default snapshot delta suitable for `entityEnteredScope` initial catch-up.
    pub fn to_non_default_delta(&self) -> Option<VehicleExtendedDelta> {
        Self::new(self.net_id).diff(self)
    }

    /// Applies `delta` in-place to `self`, returning `true` if any field actually changed.
    pub fn apply_delta(&mut self, delta: &VehicleExtendedDelta) -> bool {
        let mut next = self.clone();
        next.net_id = delta.net_id;
        let m = delta.dirty_mask;
        if (m & veh_ext_dirty::ENGINE_HEALTH) != 0 {
            next.engine_health = normalize_rage9_vehicle_health(delta.engine_health);
        }
        if (m & veh_ext_dirty::BODY_HEALTH) != 0 {
            next.body_health = normalize_rage9_vehicle_health(delta.body_health);
        }
        if (m & veh_ext_dirty::PETROL_HEALTH) != 0 {
            next.petrol_health = normalize_rage9_vehicle_health(delta.petrol_health);
        }
        if (m & veh_ext_dirty::TYRE_BURST_MASK) != 0 {
            next.tyre_burst_mask = delta.tyre_burst_mask;
        }
        if (m & veh_ext_dirty::WINDOW_SMASH_MASK) != 0 {
            next.window_smash_mask = delta.window_smash_mask;
        }
        if (m & veh_ext_dirty::DOOR_OPEN_MASK) != 0 {
            next.door_open_mask = delta.door_open_mask;
        }
        if (m & veh_ext_dirty::DOOR_MISSING_MASK) != 0 {
            next.door_missing_mask = delta.door_missing_mask;
        }
        if (m & veh_ext_dirty::DIRT_LEVEL) != 0 {
            next.dirt_level = if delta.dirt_level.is_finite() {
                delta.dirt_level.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        if (m & veh_ext_dirty::SIREN_PATTERN) != 0 {
            next.siren_pattern = delta.siren_pattern;
        }
        if (m & veh_ext_dirty::INDICATORS) != 0 {
            next.indicators = delta.indicators & 0x03;
        }
        if (m & veh_ext_dirty::PLATE) != 0 {
            next.plate = sanitize_vehicle_plate(&delta.plate);
        }
        if (m & veh_ext_dirty::LOOK_RECIPE) != 0 {
            next.look_recipe = delta.look_recipe;
        }
        if (m & veh_ext_dirty::STATUS) != 0 {
            next.status = delta.status & veh_status::ALL_KNOWN;
        }
        let changed = self.diff(&next).is_some();
        *self = next;
        changed
    }
}

/// Compact change-only wire delta for [`EVENT_LMP3_VEHICLE_EXT`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VehicleExtendedDelta {
    pub net_id: NetEntityId,
    pub dirty_mask: u16,
    pub engine_health: f32,
    pub body_health: f32,
    pub petrol_health: f32,
    pub tyre_burst_mask: u8,
    pub window_smash_mask: u8,
    pub door_open_mask: u8,
    pub door_missing_mask: u8,
    pub dirt_level: f32,
    pub siren_pattern: u8,
    pub indicators: u8,
    pub plate: String,
    pub look_recipe: VehicleLookRecipe,
    pub status: u8,
}

impl VehicleExtendedDelta {
    #[inline]
    pub const fn is_empty(&self) -> bool {
        (self.dirty_mask & veh_ext_dirty::ALL_KNOWN) == 0
    }

    /// Encodes only fields present in `dirty_mask` into a compact binary payload (`<= 56 B`).
    pub fn encode(&self) -> Vec<u8> {
        let mask = self.dirty_mask & veh_ext_dirty::ALL_KNOWN;
        let mut out = Vec::with_capacity(6 + 48);
        out.extend_from_slice(&self.net_id.raw().to_le_bytes());
        out.extend_from_slice(&mask.to_le_bytes());
        if (mask & veh_ext_dirty::ENGINE_HEALTH) != 0 {
            out.extend_from_slice(
                &quantize_unit_f32_u16(normalize_rage9_vehicle_health(self.engine_health))
                    .to_le_bytes(),
            );
        }
        if (mask & veh_ext_dirty::BODY_HEALTH) != 0 {
            out.extend_from_slice(
                &quantize_unit_f32_u16(normalize_rage9_vehicle_health(self.body_health))
                    .to_le_bytes(),
            );
        }
        if (mask & veh_ext_dirty::PETROL_HEALTH) != 0 {
            out.extend_from_slice(
                &quantize_unit_f32_u16(normalize_rage9_vehicle_health(self.petrol_health))
                    .to_le_bytes(),
            );
        }
        if (mask & veh_ext_dirty::TYRE_BURST_MASK) != 0 {
            out.push(self.tyre_burst_mask);
        }
        if (mask & veh_ext_dirty::WINDOW_SMASH_MASK) != 0 {
            out.push(self.window_smash_mask);
        }
        if (mask & veh_ext_dirty::DOOR_OPEN_MASK) != 0 {
            out.push(self.door_open_mask);
        }
        if (mask & veh_ext_dirty::DOOR_MISSING_MASK) != 0 {
            out.push(self.door_missing_mask);
        }
        if (mask & veh_ext_dirty::DIRT_LEVEL) != 0 {
            out.push(quantize_unit_f32_u8(self.dirt_level));
        }
        if (mask & veh_ext_dirty::SIREN_PATTERN) != 0 {
            out.push(self.siren_pattern);
        }
        if (mask & veh_ext_dirty::INDICATORS) != 0 {
            out.push(self.indicators & 0x03);
        }
        if (mask & veh_ext_dirty::PLATE) != 0 {
            let clean = sanitize_vehicle_plate(&self.plate);
            out.push(clean.len() as u8);
            out.extend_from_slice(clean.as_bytes());
        }
        if (mask & veh_ext_dirty::LOOK_RECIPE) != 0 {
            out.extend_from_slice(&self.look_recipe.paint1_colour.to_le_bytes());
            out.extend_from_slice(&self.look_recipe.paint2_colour.to_le_bytes());
            out.extend_from_slice(&self.look_recipe.paint3_colour.to_le_bytes());
            out.push(self.look_recipe.paint1_type);
            out.extend_from_slice(&self.look_recipe.livery_hash.to_le_bytes());
        }
        if (mask & veh_ext_dirty::STATUS) != 0 {
            out.push(self.status & veh_status::ALL_KNOWN);
        }
        debug_assert!(out.len() <= MAX_EVENT_PAYLOAD_LEN);
        out
    }

    /// Decodes a bounds-checked [`VehicleExtendedDelta`] payload with zero panics.
    pub fn decode(bytes: &[u8]) -> Result<Self, CodecError> {
        if bytes.len() > MAX_EVENT_PAYLOAD_LEN {
            return Err(CodecError::LengthLimitExceeded {
                len: bytes.len(),
                limit: MAX_EVENT_PAYLOAD_LEN,
            });
        }
        if bytes.len() < 6 {
            return Err(CodecError::Truncated {
                needed: 6,
                remaining: bytes.len(),
            });
        }
        let mut pos = 0usize;
        let take = |pos: &mut usize, n: usize| -> Result<&[u8], CodecError> {
            let rem = bytes.len().saturating_sub(*pos);
            if rem < n {
                return Err(CodecError::Truncated {
                    needed: n,
                    remaining: rem,
                });
            }
            let slice = &bytes[*pos..*pos + n];
            *pos += n;
            Ok(slice)
        };

        let nid_b = take(&mut pos, 4)?;
        let net_id = NetEntityId(u32::from_le_bytes([nid_b[0], nid_b[1], nid_b[2], nid_b[3]]));
        let mask_b = take(&mut pos, 2)?;
        let dirty_mask = u16::from_le_bytes([mask_b[0], mask_b[1]]);
        if (dirty_mask & !veh_ext_dirty::ALL_KNOWN) != 0 {
            return Err(CodecError::InvalidFlags((dirty_mask >> 8) as u8));
        }

        let mut delta = Self {
            net_id,
            dirty_mask,
            ..Self::default()
        };

        if (dirty_mask & veh_ext_dirty::ENGINE_HEALTH) != 0 {
            let b = take(&mut pos, 2)?;
            delta.engine_health = dequantize_unit_u16_f32(u16::from_le_bytes([b[0], b[1]]));
        }
        if (dirty_mask & veh_ext_dirty::BODY_HEALTH) != 0 {
            let b = take(&mut pos, 2)?;
            delta.body_health = dequantize_unit_u16_f32(u16::from_le_bytes([b[0], b[1]]));
        }
        if (dirty_mask & veh_ext_dirty::PETROL_HEALTH) != 0 {
            let b = take(&mut pos, 2)?;
            delta.petrol_health = dequantize_unit_u16_f32(u16::from_le_bytes([b[0], b[1]]));
        }
        if (dirty_mask & veh_ext_dirty::TYRE_BURST_MASK) != 0 {
            delta.tyre_burst_mask = take(&mut pos, 1)?[0];
        }
        if (dirty_mask & veh_ext_dirty::WINDOW_SMASH_MASK) != 0 {
            delta.window_smash_mask = take(&mut pos, 1)?[0];
        }
        if (dirty_mask & veh_ext_dirty::DOOR_OPEN_MASK) != 0 {
            delta.door_open_mask = take(&mut pos, 1)?[0];
        }
        if (dirty_mask & veh_ext_dirty::DOOR_MISSING_MASK) != 0 {
            delta.door_missing_mask = take(&mut pos, 1)?[0];
        }
        if (dirty_mask & veh_ext_dirty::DIRT_LEVEL) != 0 {
            delta.dirt_level = dequantize_unit_u8_f32(take(&mut pos, 1)?[0]);
        }
        if (dirty_mask & veh_ext_dirty::SIREN_PATTERN) != 0 {
            delta.siren_pattern = take(&mut pos, 1)?[0];
        }
        if (dirty_mask & veh_ext_dirty::INDICATORS) != 0 {
            delta.indicators = take(&mut pos, 1)?[0] & 0x03;
        }
        if (dirty_mask & veh_ext_dirty::PLATE) != 0 {
            let len = usize::from(take(&mut pos, 1)?[0]);
            if len > MAX_VEHICLE_PLATE_LEN {
                return Err(CodecError::LengthLimitExceeded {
                    len,
                    limit: MAX_VEHICLE_PLATE_LEN,
                });
            }
            let raw_plate = take(&mut pos, len)?;
            let s = std::str::from_utf8(raw_plate).map_err(|_| CodecError::InvalidUtf8)?;
            delta.plate = sanitize_vehicle_plate(s);
        }
        if (dirty_mask & veh_ext_dirty::LOOK_RECIPE) != 0 {
            let p1 = take(&mut pos, 4)?;
            let p2 = take(&mut pos, 4)?;
            let p3 = take(&mut pos, 4)?;
            let pt = take(&mut pos, 1)?[0];
            let liv = take(&mut pos, 8)?;
            delta.look_recipe = VehicleLookRecipe {
                paint1_colour: u32::from_le_bytes([p1[0], p1[1], p1[2], p1[3]]),
                paint2_colour: u32::from_le_bytes([p2[0], p2[1], p2[2], p2[3]]),
                paint3_colour: u32::from_le_bytes([p3[0], p3[1], p3[2], p3[3]]),
                paint1_type: pt,
                livery_hash: u64::from_le_bytes([
                    liv[0], liv[1], liv[2], liv[3], liv[4], liv[5], liv[6], liv[7],
                ]),
            };
        }
        if (dirty_mask & veh_ext_dirty::STATUS) != 0 {
            delta.status = take(&mut pos, 1)?[0] & veh_status::ALL_KNOWN;
        }
        if pos != bytes.len() {
            return Err(CodecError::TrailingBytes(bytes.len() - pos));
        }
        Ok(delta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_byte_round_trips_and_drops_unknown_bits() {
        let base = VehicleExtendedState::new(NetEntityId(9));
        let mut next = base.clone();
        next.status = veh_status::WRECKED | 0x80;
        let delta = base.diff(&next).expect("status change is sent");
        assert_eq!(delta.dirty_mask, veh_ext_dirty::STATUS);
        let wire = delta.encode();
        assert_eq!(wire.len(), 7);
        let back = VehicleExtendedDelta::decode(&wire).unwrap();
        assert_eq!(back.status, veh_status::WRECKED);
        let mut copy = base.clone();
        assert!(copy.apply_delta(&back));
        assert_eq!(copy.status, veh_status::WRECKED);
    }

    #[test]
    fn change_only_diff_zero_idle_cost_and_roundtrip() {
        let base = VehicleExtendedState::new(NetEntityId(42));
        assert!(base.diff(&base).is_none(), "idle vehicle must produce no delta");
        assert!(base.to_non_default_delta().is_none());

        let mut next = base.clone();
        next.engine_health = 750.0; // legacy 0..1000 scale normalizes cleanly to 0.75
        next.tyre_burst_mask = 0b0000_0101;
        next.plate = "am-v3 01!!".to_owned();
        next.look_recipe = VehicleLookRecipe {
            paint1_colour: 0x0068_A829,
            paint2_colour: 0x0017_1A21,
            paint3_colour: 0x00FF_FFFF,
            paint1_type: 3,
            livery_hash: 0xDEAD_BEEF_CAFE_0001,
        };

        let delta = base.diff(&next).expect("changes must produce delta");
        assert_eq!(
            delta.dirty_mask,
            veh_ext_dirty::ENGINE_HEALTH
                | veh_ext_dirty::TYRE_BURST_MASK
                | veh_ext_dirty::PLATE
                | veh_ext_dirty::LOOK_RECIPE
        );

        let wire = delta.encode();
        // Compact: 6 header + 2 eng + 1 tyre + 1+8 plate + 21 look = 39 B!
        assert_eq!(wire.len(), 39);

        let decoded = VehicleExtendedDelta::decode(&wire).expect("decode");
        let mut applied = base.clone();
        assert!(applied.apply_delta(&decoded));
        assert!((applied.engine_health - 0.75).abs() < 1e-4);
        assert_eq!(applied.tyre_burst_mask, 0b0000_0101);
        assert_eq!(applied.plate, "AM-V3 01");
        assert_eq!(applied.look_recipe, next.look_recipe);
        // Re-applying same delta is a no-op!
        assert!(!applied.apply_delta(&decoded));
    }

    #[test]
    fn decode_rejects_truncated_unknown_flags_and_trailing_bytes() {
        assert!(VehicleExtendedDelta::decode(&[1, 2, 3]).is_err());
        // Unknown high dirty bit `1 << 15`
        let bad_mask = [42, 0, 0, 0, 0, 0x80];
        assert!(matches!(
            VehicleExtendedDelta::decode(&bad_mask),
            Err(CodecError::InvalidFlags(_))
        ));
        let mut delta = VehicleExtendedDelta {
            net_id: NetEntityId(7),
            dirty_mask: veh_ext_dirty::SIREN_PATTERN,
            siren_pattern: 2,
            ..VehicleExtendedDelta::default()
        };
        let mut wire = delta.encode();
        wire.push(0xFF);
        assert!(matches!(
            VehicleExtendedDelta::decode(&wire),
            Err(CodecError::TrailingBytes(1))
        ));
        delta.dirty_mask = veh_ext_dirty::PLATE;
        delta.plate = "1234567890".to_owned();
        let clean_wire = delta.encode();
        let dec = VehicleExtendedDelta::decode(&clean_wire).unwrap();
        assert_eq!(dec.plate, "12345678");
    }

    #[test]
    fn p2_2_diff_normalizes_both_self_and_next_identically() {
        let mut raw = VehicleExtendedState::new(NetEntityId(11));
        raw.engine_health = 500.0; // raw 0..=1000 scale -> 0.5
        raw.body_health = 250.0; // -> 0.25
        raw.petrol_health = 1000.0; // -> 1.0
        raw.plate = "am-01".to_owned();

        let mut norm = VehicleExtendedState::new(NetEntityId(11));
        norm.engine_health = 0.5;
        norm.body_health = 0.25;
        norm.petrol_health = 1.0;
        norm.plate = "AM-01".to_owned();

        assert!(
            raw.diff(&norm).is_none(),
            "equivalent raw and normalized VehicleExtendedState must produce no false diff"
        );
        assert!(norm.diff(&raw).is_none());
    }
}

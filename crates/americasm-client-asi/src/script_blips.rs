//! Script blips on the game's map: keeps each blip a resource made (`AddBlipForCoord`,
//! `AddBlipForEntity`, `AddBlipForRadius`) as the game's own blip, and gives it what the blip
//! setters asked for.
//!
//! Each script tick [`ScriptBlipSync::reconcile`] compares a script's blip with what was last
//! given to the game's blip ([`Applied`]):
//! - a new blip is made (a place, or a place with a radius); a gone one is removed;
//! - a new style goes through `blip_set_style`, the game's own "give a blip this style";
//! - a new name goes through the game's blip-name functions;
//! - a new place (or the followed player moving) goes through `blip_set_coords`;
//! - colour, alpha, scale and range are written into the blip every frame, because the game
//!   sets them again from the blip's styles now and then.
//!
//! When a setter's signature is missing, that setter alone is off (a moved blip is then made
//! again at its new place; a style stays the default) and the miss is logged once.
//!
//! Blip fields used (b99f876b): scale (two `f32`) at `+0xe8`, colour (RGBA words, icons fill
//! with the first two) at `+0xf0`, range (`f32`) at [`BLIP_RANGE_OFF`], handle at `+0x140`.

use std::collections::{HashMap, HashSet};

use americasm_scripting::ScriptBlip;
use americasm_scripting::blips::BlipLook;

use crate::discovery::{ResolvedWorld3dSync, is_writable_range};
use crate::overlay_ui::{COL_ACCENT_BLUE, RadarBlipRender};
use crate::runtime::{mp_blip_allowlist_insert, mp_blip_allowlist_remove};
use crate::world_sync::{
    BLIP_RANGE_ALWAYS, BLIP_RANGE_OFF, engine_create_area_blip, engine_create_coord_blip,
    engine_remove_native_blip, engine_set_blip_name, is_plausible_user_ptr, is_valid_world_pos,
    read_u32_safe,
};

/// Where a blip keeps its scale: two `f32`, 1.0 as the game draws it.
const BLIP_SCALE_OFF: usize = 0xe8;
/// Where a blip keeps its colours: RGBA words; icons fill with the first two.
const BLIP_COLOUR_OFF: usize = 0xf0;
/// How far a short-range blip is seen, in metres.
pub const SHORT_RANGE_M: f32 = 400.0;
/// How far a blip moves before it is made again when `blip_set_coords` is missing, in metres.
const REMAKE_MOVE_M: f32 = 5.0;
/// How far a blip moves before it is moved, in metres.
const MOVE_EPSILON_M: f32 = 0.05;

/// What was last given to a game blip.
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    pub handle: u32,
    pub style: u32,
    pub label: String,
    pub pos: [f32; 3],
    pub radius: Option<f32>,
    /// Whether a script's colour, alpha, scale or range was written into the blip.
    pub dressed: bool,
}

/// What a script blip should be now.
#[derive(Clone, Debug, PartialEq)]
pub struct Want<'a> {
    pub style: u32,
    pub label: &'a str,
    pub pos: [f32; 3],
    pub radius: Option<f32>,
}

/// The game calls a change needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Remove the blip and make it again (or make it, when there is none).
    pub make: bool,
    pub style: Option<u32>,
    pub name: bool,
    pub move_to: Option<[f32; 3]>,
}

/// Which setters resolved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Abilities {
    pub set_style: bool,
    pub set_coords: bool,
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// The calls that take `applied` to `want`.
pub fn plan(applied: Option<&Applied>, want: &Want<'_>, can: Abilities) -> Plan {
    let Some(a) = applied else {
        return Plan {
            make: true,
            style: (want.style != 0).then_some(want.style),
            ..Plan::default()
        };
    };
    let moved = dist(a.pos, want.pos);
    let remake = a.radius != want.radius || (!can.set_coords && moved > REMAKE_MOVE_M);
    if remake {
        return Plan {
            make: true,
            style: (want.style != 0).then_some(want.style),
            ..Plan::default()
        };
    }
    Plan {
        make: false,
        style: (can.set_style && a.style != want.style).then_some(want.style),
        name: a.label != want.label,
        move_to: (can.set_coords && moved > MOVE_EPSILON_M).then_some(want.pos),
    }
}

/// A blip's two colour words with a script's colour and alpha: RGB from `rgb` where set, alpha
/// from `alpha` where set, the rest as the game had it.
pub fn dress_colour(cur: [u32; 2], rgb: Option<[u8; 3]>, alpha: Option<u8>) -> [u32; 2] {
    cur.map(|word| {
        let [mut r, mut g, mut b, mut a] = word.to_le_bytes();
        if let Some([nr, ng, nb]) = rgb {
            (r, g, b) = (nr, ng, nb);
            if alpha.is_none() {
                a = 0xff;
            }
        }
        if let Some(na) = alpha {
            a = na;
        }
        u32::from_le_bytes([r, g, b, a])
    })
}

/// The range a blip is given: [`SHORT_RANGE_M`] for a short-range one.
pub fn range_for(look: &BlipLook) -> f32 {
    if look.short_range {
        SHORT_RANGE_M
    } else {
        BLIP_RANGE_ALWAYS
    }
}

/// Script blips and the game blips made for them.
#[derive(Debug, Default)]
pub struct ScriptBlipSync {
    applied: HashMap<u32, Applied>,
    logged: HashSet<&'static str>,
}

impl ScriptBlipSync {
    /// Clears cached applied blip state on session teardown so nothing lingers across disconnects.
    pub fn clear(&mut self) {
        self.applied.clear();
    }

    fn log_once(&mut self, what: &'static str, detail: &str) {
        if self.logged.insert(what) {
            crate::diag_log::log("script_blips", &format!("{what}: {detail}"));
        }
    }

    /// Makes the game's blips match `blips`. `natives` maps script ids to game handles (owned
    /// by the runtime, which also removes them on teardown); `player_pos` gives a player's
    /// position for blips that follow one and `vehicle_pos` a vehicle's (by network id). Returns the blips no game blip could be made for,
    /// to draw on the overlay's radar instead.
    ///
    /// # Safety
    /// Must run on the game's main script tick thread while `base` is valid.
    pub unsafe fn reconcile(
        &mut self,
        base: usize,
        w3d: &ResolvedWorld3dSync,
        natives: &mut HashMap<u32, u32>,
        blips: &[ScriptBlip],
        player_pos: &dyn Fn(u16) -> Option<[f32; 3]>,
        vehicle_pos: &dyn Fn(u32) -> Option<[f32; 3]>,
    ) -> Vec<RadarBlipRender> {
        let live: HashSet<u32> = blips.iter().map(|b| b.id).collect();
        natives.retain(|sid, handle| {
            if live.contains(sid) {
                return true;
            }
            mp_blip_allowlist_remove(*handle);
            // SAFETY: the caller's promise.
            let _ = unsafe { engine_remove_native_blip(base, w3d, *handle) };
            false
        });
        // What the runtime dropped (teardown) is no longer applied.
        self.applied
            .retain(|sid, a| natives.get(sid) == Some(&a.handle));

        let can = Abilities {
            set_style: w3d.blip_set_style.is_some() && w3d.blip_from_handle.is_some(),
            set_coords: w3d.blip_set_coords.is_some(),
        };
        if !can.set_style {
            self.log_once("blip_set_style", "missing: blips keep the default style");
        }
        if !can.set_coords {
            self.log_once("blip_set_coords", "missing: a moved blip is made again");
        }
        if w3d.blip_from_handle.is_none() {
            self.log_once(
                "blip_from_handle",
                "missing: colour, alpha, scale and range off",
            );
        }
        if w3d.vtable_blip_target_area.is_none() && blips.iter().any(|b| b.look.radius.is_some()) {
            self.log_once(
                "vtable_blip_target_area",
                "missing: radius blips are not drawn",
            );
        }

        let mut fallback = Vec::new();
        for b in blips {
            // A blip that follows a player or a vehicle is where it is, or stays where it was while
            // it is not known; one never placed waits for it.
            let followed = match (b.look.entity, b.look.vehicle) {
                (Some(pid), _) => Some(player_pos(pid)),
                (None, Some(net)) => Some(vehicle_pos(net)),
                (None, None) => None,
            };
            let pos = match followed {
                None => b.pos,
                Some(now) => match now.or_else(|| self.applied.get(&b.id).map(|a| a.pos)) {
                    Some(p) => p,
                    None => continue,
                },
            };
            let want = Want {
                style: b.sprite,
                label: &b.label,
                pos,
                radius: b.look.radius,
            };
            let step = plan(self.applied.get(&b.id), &want, can);
            if step.make {
                if let Some(old) = natives.remove(&b.id) {
                    mp_blip_allowlist_remove(old);
                    // SAFETY: the caller's promise.
                    let _ = unsafe { engine_remove_native_blip(base, w3d, old) };
                }
                self.applied.remove(&b.id);
                // SAFETY: the caller's promise.
                let made = unsafe {
                    match want.radius {
                        Some(r) => engine_create_area_blip(base, w3d, pos, r, &b.label),
                        None => engine_create_coord_blip(base, w3d, pos, &b.label),
                    }
                };
                let Some(handle) = made else {
                    fallback.push(RadarBlipRender {
                        id: b.id,
                        pos,
                        label: b.label.clone(),
                        color: b
                            .look
                            .rgb
                            .map_or(COL_ACCENT_BLUE, |[r, g, bl]| [r, g, bl, 0xff]),
                    });
                    continue;
                };
                mp_blip_allowlist_insert(handle);
                natives.insert(b.id, handle);
                self.applied.insert(
                    b.id,
                    Applied {
                        handle,
                        style: 0,
                        label: b.label.clone(),
                        pos,
                        radius: want.radius,
                        dressed: false,
                    },
                );
            }
            let Some(a) = self.applied.get_mut(&b.id) else {
                continue;
            };
            let handle = a.handle;
            if let Some(style) = step.style {
                // SAFETY: the caller's promise; a handle made here. Kept as asked even when the
                // game has no such style, so it is not tried every frame.
                let _ = unsafe { set_style(base, w3d, handle, style) };
                a.style = style;
            }
            if step.name {
                // SAFETY: the caller's promise; a handle made here.
                if let Some(ptr) = unsafe { blip_ptr(base, w3d, handle) } {
                    // SAFETY: as above; a live blip of the game's.
                    let _ = unsafe { engine_set_blip_name(base, w3d, ptr, &b.label) };
                }
                a.label = b.label.clone();
            }
            if let Some(to) = step.move_to {
                // SAFETY: the caller's promise; a handle made here.
                let _ = unsafe { set_coords(base, w3d, handle, to) };
                a.pos = to;
            }
            if b.look.dresses() || a.dressed {
                // SAFETY: the caller's promise; a handle made here.
                if let Some(ptr) = unsafe { blip_ptr(base, w3d, handle) } {
                    // SAFETY: as above; a live blip of the game's, 0x150 bytes checked.
                    unsafe { dress(ptr, &b.look, a.dressed && !b.look.dresses()) };
                    a.dressed = b.look.dresses();
                }
            }
        }
        fallback
    }
}

/// The game's blip for a handle, checked to be writable.
///
/// # Safety
/// The game's main thread while `base` is valid.
unsafe fn blip_ptr(base: usize, w3d: &ResolvedWorld3dSync, handle: u32) -> Option<usize> {
    let rva = w3d.blip_from_handle?;
    if handle == 0 || !is_plausible_user_ptr(base) {
        return None;
    }
    type FromHandleFn = unsafe extern "C" fn(u32) -> usize;
    // SAFETY: the caller's promise: the resolved function, as the blip natives call it.
    let ptr = unsafe {
        let f: FromHandleFn = std::mem::transmute(base + rva);
        crate::runtime::untag_ptr(f(handle) as u64)
    };
    (is_plausible_user_ptr(ptr) && is_writable_range(ptr, 0x150)).then_some(ptr)
}

/// Gives a blip a style; a zero style is the game's default. False when the setter is missing
/// or the blip is gone.
///
/// # Safety
/// The game's main thread while `base` is valid.
unsafe fn set_style(base: usize, w3d: &ResolvedWorld3dSync, handle: u32, style: u32) -> bool {
    let Some(rva) = w3d.blip_set_style else {
        return false;
    };
    let style = if style == 0 {
        match w3d
            .default_ped_blip_style_hash
            .and_then(|r| read_u32_safe(base + r))
        {
            Some(h) if h != 0 => h,
            _ => return false,
        }
    } else {
        style
    };
    // SAFETY: the caller's promise.
    let Some(ptr) = (unsafe { blip_ptr(base, w3d, handle) }) else {
        return false;
    };
    type SetStyleFn = unsafe extern "C" fn(usize, u32);
    // SAFETY: the resolved function, with a live blip, as the game's set-style native calls it.
    unsafe {
        let f: SetStyleFn = std::mem::transmute(base + rva);
        f(ptr, style);
    }
    true
}

/// A position as the game's vector registers hold it.
#[repr(C, align(16))]
struct Vec4([f32; 4]);

/// Moves a blip through the game's own "move a blip" (its target's place).
///
/// # Safety
/// The game's main thread while `base` is valid.
unsafe fn set_coords(base: usize, w3d: &ResolvedWorld3dSync, handle: u32, pos: [f32; 3]) -> bool {
    let Some(rva) = w3d.blip_set_coords else {
        return false;
    };
    if handle == 0 || !is_plausible_user_ptr(base) || !is_valid_world_pos(pos) {
        return false;
    }
    let v = Vec4([pos[0], pos[1], pos[2], 0.0]);
    type SetCoordsFn = unsafe extern "C" fn(u32, *const Vec4) -> u8;
    // SAFETY: the resolved function; it looks the handle up itself and does nothing for none.
    unsafe {
        let f: SetCoordsFn = std::mem::transmute(base + rva);
        f(handle, &v) != 0
    }
}

/// Writes a script's colour, alpha, scale and range into a blip. A blip dressed before and no
/// longer (a hidden one shown again) gets full alpha and scale back.
///
/// # Safety
/// `ptr` is a live blip of the game's, 0x150 bytes writable.
unsafe fn dress(ptr: usize, look: &BlipLook, restore: bool) {
    // SAFETY: the caller's promise; fields inside the blip.
    unsafe {
        let alpha = look.drawn_alpha().or(restore.then_some(0xff));
        if look.rgb.is_some() || alpha.is_some() {
            let at = (ptr + BLIP_COLOUR_OFF) as *mut [u32; 2];
            at.write_unaligned(dress_colour(at.read_unaligned(), look.rgb, alpha));
        }
        if let Some(s) = look.scale.or(restore.then_some(1.0)) {
            ((ptr + BLIP_SCALE_OFF) as *mut [f32; 2]).write_unaligned([s, s]);
        }
        ((ptr + BLIP_RANGE_OFF) as *mut f32).write_unaligned(range_for(look));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Abilities = Abilities {
        set_style: true,
        set_coords: true,
    };

    fn applied() -> Applied {
        Applied {
            handle: 7,
            style: 0,
            label: "Shop".into(),
            pos: [1.0, 2.0, 3.0],
            radius: None,
            dressed: false,
        }
    }

    fn want(style: u32, label: &str, pos: [f32; 3], radius: Option<f32>) -> Want<'_> {
        Want {
            style,
            label,
            pos,
            radius,
        }
    }

    #[test]
    fn a_new_blip_is_made_with_its_style() {
        let p = plan(None, &want(0x1234, "Shop", [0.0; 3], None), ALL);
        assert!(p.make);
        assert_eq!(p.style, Some(0x1234));
        let p = plan(None, &want(0, "Shop", [0.0; 3], None), ALL);
        assert_eq!(p.style, None, "the default style needs no call");
    }

    #[test]
    fn nothing_changes_for_an_unchanged_blip() {
        let a = applied();
        assert_eq!(
            plan(Some(&a), &want(0, "Shop", [1.0, 2.0, 3.0], None), ALL),
            Plan::default()
        );
    }

    #[test]
    fn style_name_and_place_go_through_the_setters() {
        let a = applied();
        let p = plan(Some(&a), &want(9, "Garage", [10.0, 2.0, 3.0], None), ALL);
        assert!(!p.make);
        assert_eq!(p.style, Some(9));
        assert!(p.name);
        assert_eq!(p.move_to, Some([10.0, 2.0, 3.0]));
    }

    #[test]
    fn missing_setters_make_the_blip_again() {
        let a = applied();
        let none = Abilities::default();
        // Without the style setter a style is not applied, and the blip is not made again.
        assert_eq!(
            plan(Some(&a), &want(9, "Shop", [1.0, 2.0, 3.0], None), none),
            Plan::default()
        );
        // A small move waits; a big one makes the blip again.
        assert!(!plan(Some(&a), &want(0, "Shop", [2.0, 2.0, 3.0], None), none).make);
        assert!(plan(Some(&a), &want(0, "Shop", [20.0, 2.0, 3.0], None), none).make);
        // A new radius always does.
        assert!(plan(Some(&a), &want(0, "Shop", [1.0, 2.0, 3.0], Some(50.0)), ALL).make);
    }

    #[test]
    fn colour_and_alpha_keep_what_the_script_did_not_set() {
        let cur = [u32::from_le_bytes([1, 2, 3, 4]); 2];
        assert_eq!(dress_colour(cur, None, None), cur);
        assert_eq!(
            dress_colour(cur, Some([9, 8, 7]), None),
            [u32::from_le_bytes([9, 8, 7, 0xff]); 2]
        );
        assert_eq!(
            dress_colour(cur, None, Some(0x40)),
            [u32::from_le_bytes([1, 2, 3, 0x40]); 2]
        );
        assert_eq!(
            dress_colour(cur, Some([9, 8, 7]), Some(0)),
            [u32::from_le_bytes([9, 8, 7, 0]); 2]
        );
    }

    #[test]
    fn short_range_blips_get_a_short_range() {
        let mut look = BlipLook::default();
        assert_eq!(range_for(&look), BLIP_RANGE_ALWAYS);
        look.short_range = true;
        assert_eq!(range_for(&look), SHORT_RANGE_M);
        assert!(look.dresses());
    }
}

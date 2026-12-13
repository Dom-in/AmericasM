//! DUI pages on the client: keeps the DUIs client scripts made (`CreateDui` and friends, see
//! `americasm_script_lua::dui_lua`) and places each one in the NUI host every script tick: as a
//! 2D sprite where `DrawSprite` drew it this tick, or on its world quad projected with the live
//! camera, else hidden. A placement is only sent when it changed.

use std::collections::BTreeMap;

use americasm_nui::NuiHostCmd;
use americasm_nui::dui::{Quad, quad_matrix3d, sprite_quad};
use americasm_scripting::DuiOp;

use crate::overlay_ui::CameraProjectionSnapshot;

/// DUIs at once, all resources together (the host page holds 32).
const MAX_DUIS: usize = 32;

#[derive(Debug)]
struct Dui {
    resource: String,
    w: u32,
    h: u32,
    world: Option<[[f32; 3]; 4]>,
    /// Shown as a sprite this tick: `[x, y, w, h]` (centre and size, 0..1) and heading.
    sprite: Option<([f32; 4], f32)>,
    /// The last placement sent (`None` = hidden).
    sent: Option<String>,
}

/// The DUIs of this client and where they were last placed.
#[derive(Debug, Default)]
pub struct DuiPlacer {
    duis: BTreeMap<u32, Dui>,
}

impl DuiPlacer {
    /// Applies one script DUI change; returns the host commands it needs now.
    pub fn apply(&mut self, resource: &str, op: DuiOp) -> Vec<NuiHostCmd> {
        let mine = |duis: &BTreeMap<u32, Dui>, id: u32| {
            duis.get(&id).is_some_and(|d| d.resource == resource)
        };
        match op {
            DuiOp::Create { id, url, w, h } => {
                if self.duis.len() >= MAX_DUIS || self.duis.contains_key(&id) {
                    return Vec::new();
                }
                self.duis.insert(
                    id,
                    Dui {
                        resource: resource.to_owned(),
                        w,
                        h,
                        world: None,
                        sprite: None,
                        sent: None,
                    },
                );
                vec![NuiHostCmd::MountDui { id, url, w, h }]
            }
            DuiOp::Destroy { id } if mine(&self.duis, id) => {
                self.duis.remove(&id);
                vec![NuiHostCmd::UnmountDui { id }]
            }
            DuiOp::SetUrl { id, url } if mine(&self.duis, id) => {
                vec![NuiHostCmd::SetDuiUrl { id, url }]
            }
            DuiOp::Message { id, json } if mine(&self.duis, id) => {
                vec![NuiHostCmd::PostDuiMessage { id, json }]
            }
            DuiOp::Sprite { id, rect, heading } if mine(&self.duis, id) => {
                if let Some(d) = self.duis.get_mut(&id) {
                    d.sprite = Some((rect, heading));
                }
                Vec::new()
            }
            DuiOp::World { id, corners } if mine(&self.duis, id) => {
                if let Some(d) = self.duis.get_mut(&id) {
                    d.world = Some(corners);
                }
                Vec::new()
            }
            DuiOp::ClearWorld { id } if mine(&self.duis, id) => {
                if let Some(d) = self.duis.get_mut(&id) {
                    d.world = None;
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Removes every DUI (all resources unloaded).
    pub fn drop_all(&mut self) -> Vec<NuiHostCmd> {
        std::mem::take(&mut self.duis)
            .into_keys()
            .map(|id| NuiHostCmd::UnmountDui { id })
            .collect()
    }

    /// Removes every DUI of `resource` (it stopped).
    pub fn drop_resource(&mut self, resource: &str) -> Vec<NuiHostCmd> {
        let gone: Vec<u32> = self
            .duis
            .iter()
            .filter(|(_, d)| d.resource == resource)
            .map(|(id, _)| *id)
            .collect();
        gone.into_iter()
            .map(|id| {
                self.duis.remove(&id);
                NuiHostCmd::UnmountDui { id }
            })
            .collect()
    }

    /// Places every DUI for this tick (sprites drawn this tick, then world quads) and forgets
    /// this tick's sprites. `project` maps a world point to 0..1 screen units.
    pub fn place(&mut self, project: impl Fn([f32; 3]) -> Option<[f32; 2]>) -> Vec<NuiHostCmd> {
        let mut out = Vec::new();
        for (id, d) in &mut self.duis {
            let quad: Option<Quad> = match (d.sprite.take(), d.world) {
                (Some(([x, y, w, h], heading)), _) => {
                    Some(sprite_quad(x - w / 2.0, y - h / 2.0, w, h, heading))
                }
                (None, Some(corners)) => {
                    let p: Vec<[f32; 2]> = corners.iter().filter_map(|c| project(*c)).collect();
                    (p.len() == 4).then(|| [p[0], p[1], p[2], p[3]])
                }
                (None, None) => None,
            };
            let matrix = quad
                .and_then(|q| quad_matrix3d(d.w as f32, d.h as f32, &q))
                .and_then(|m| americasm_nui::css_matrix3d(&m));
            if matrix != d.sent {
                d.sent.clone_from(&matrix);
                out.push(NuiHostCmd::PlaceDui { id: *id, matrix });
            }
        }
        out
    }
}

/// `project` for [`DuiPlacer::place`] from a camera snapshot: a world point to 0..1 screen units.
pub fn project_with(cam: &CameraProjectionSnapshot, p: [f32; 3]) -> Option<[f32; 2]> {
    crate::overlay_d3d12::world_to_screen(p, &cam.view_proj, 1.0, 1.0).map(|(x, y, _)| [x, y])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn created(p: &mut DuiPlacer) {
        let cmds = p.apply(
            "tv",
            DuiOp::Create {
                id: 7,
                url: "https://americasm-nui.local/tv/index.html".into(),
                w: 1280,
                h: 720,
            },
        );
        assert!(matches!(cmds[..], [NuiHostCmd::MountDui { id: 7, .. }]));
    }

    #[test]
    fn a_sprite_shows_for_one_tick_then_hides() {
        let mut p = DuiPlacer::default();
        created(&mut p);
        p.apply(
            "tv",
            DuiOp::Sprite {
                id: 7,
                rect: [0.5, 0.5, 0.5, 0.5],
                heading: 0.0,
            },
        );
        let shown = p.place(|_| None);
        assert!(matches!(
            &shown[..],
            [NuiHostCmd::PlaceDui {
                id: 7,
                matrix: Some(_)
            }]
        ));
        // Same placement next tick is not sent again; no sprite call hides it.
        let hidden = p.place(|_| None);
        assert!(matches!(
            &hidden[..],
            [NuiHostCmd::PlaceDui {
                id: 7,
                matrix: None
            }]
        ));
        assert!(p.place(|_| None).is_empty());
    }

    #[test]
    fn a_world_quad_is_placed_only_while_all_corners_are_on_screen() {
        let mut p = DuiPlacer::default();
        created(&mut p);
        let corners = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, -1.0],
            [0.0, 0.0, -1.0],
        ];
        p.apply("tv", DuiOp::World { id: 7, corners });
        let flat = |c: [f32; 3]| Some([0.2 + c[0] * 0.4, 0.2 - c[2] * 0.3]);
        assert!(matches!(
            &p.place(flat)[..],
            [NuiHostCmd::PlaceDui {
                matrix: Some(_),
                ..
            }]
        ));
        let behind = |c: [f32; 3]| (c[0] < 0.5).then_some([0.1, 0.1]);
        assert!(matches!(
            &p.place(behind)[..],
            [NuiHostCmd::PlaceDui { matrix: None, .. }]
        ));
    }

    #[test]
    fn other_resources_cannot_touch_a_dui_and_a_stop_removes_it() {
        let mut p = DuiPlacer::default();
        created(&mut p);
        assert!(p.apply("other", DuiOp::Destroy { id: 7 }).is_empty());
        let cmds = p.drop_resource("tv");
        assert!(matches!(&cmds[..], [NuiHostCmd::UnmountDui { id: 7 }]));
    }
}

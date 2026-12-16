//! Staff modes from `americasm-admin` / `americasm-admin-menu`, driven by the server-owned bags
//! in [`americasm_proto::staff`]:
//!
//! - `admin:frozen`: the local ped is held in place.
//! - `admin:noclip`: free flight. `W`/`S` forward and back along the view, `A`/`D` sideways,
//!   `E`/`Q` up and down, the arrow keys look around, `Shift` faster, `Ctrl` slower. The camera
//!   sits behind the ped and the ped is moved with it, so the server and the area streaming
//!   follow. The server hides the player from everyone else meanwhile.
//! - `admin:spectate`: a camera that orbits the watched player (arrows turn, `W`/`S` zoom). The
//!   frozen staff ped waits beside the target so the server keeps streaming that area; it is
//!   hidden from everyone else.
//!
//! This module holds the maths; the runtime owns freezing the ped, gating game input, polling
//! keys and writing the camera override (the same override photo mode and the Creator use).

use crate::photo_mode::{PhotoCamera, PhotoInput};

/// Noclip base speed (metres per second).
pub const NOCLIP_SPEED_MPS: f32 = 10.0;
/// `Shift` multiplier in noclip.
pub const NOCLIP_FAST_MULTIPLIER: f32 = 5.0;
/// `Ctrl` multiplier in noclip.
pub const NOCLIP_SLOW_MULTIPLIER: f32 = 0.2;
/// Noclip camera distance behind the ped and height above it.
pub const NOCLIP_CAM_BACK_M: f32 = 4.0;
pub const NOCLIP_CAM_UP_M: f32 = 1.0;
/// Noclip never goes outside the map's coordinate range.
pub const NOCLIP_MAX_COORD: f32 = 16_000.0;
pub const NOCLIP_MIN_Z: f32 = -500.0;
pub const NOCLIP_MAX_Z: f32 = 5_000.0;
/// Arrow-key look speed (radians per second).
pub const LOOK_SPEED_RAD_PER_S: f32 = 1.6;
/// Pitch limit (about 80 degrees).
pub const MAX_PITCH_RAD: f32 = 1.4;
/// Longest step applied at once, so a hitch never throws the ped far.
pub const MAX_STEP_S: f32 = 0.1;
/// Spectate camera distance from the target: start, range and zoom speed.
pub const SPECTATE_DIST_DEFAULT_M: f32 = 6.0;
pub const SPECTATE_DIST_MIN_M: f32 = 2.0;
pub const SPECTATE_DIST_MAX_M: f32 = 25.0;
pub const SPECTATE_ZOOM_MPS: f32 = 8.0;
/// The spectating ped stands this far beside the target, on the target's ground (a spot under
/// the ground let it fall through the map).
pub const SPECTATE_PED_SIDE_M: f32 = 1.5;
/// The spectating ped is moved again once the target is this far from it.
pub const SPECTATE_FOLLOW_SLACK_M: f32 = 15.0;

fn finite3(v: [f32; 3]) -> bool {
    v.iter().all(|c| c.is_finite())
}

fn clamp_dt(dt_s: f32) -> f32 {
    if dt_s.is_finite() {
        dt_s.clamp(0.0, MAX_STEP_S)
    } else {
        0.0
    }
}

/// View direction for a yaw / pitch (RAGE9 heading: yaw `h` faces `[-sin h, cos h]`).
pub fn forward(yaw: f32, pitch: f32) -> [f32; 3] {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    [-sy * cp, cy * cp, sp]
}

/// Camera frame at `cam_pos` looking along `yaw` / `pitch`, anchored on `anchor` (within 30 m).
fn frame_at(anchor: [f32; 3], cam_pos: [f32; 3], yaw: f32, pitch: f32) -> [[f32; 4]; 4] {
    PhotoCamera::start(anchor, yaw, Some((cam_pos, forward(yaw, pitch)))).frame()
}

/// Noclip: where the ped flies and where it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Noclip {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

impl Noclip {
    pub fn new(pos: [f32; 3], heading: f32) -> Self {
        Self {
            pos,
            yaw: if heading.is_finite() { heading } else { 0.0 },
            pitch: 0.0,
        }
    }

    /// Applies one frame of input; `true` when the ped moved.
    pub fn step(&mut self, input: PhotoInput, dt_s: f32) -> bool {
        let dt = clamp_dt(dt_s);
        self.yaw = (self.yaw + input.yaw.clamp(-1.0, 1.0) * LOOK_SPEED_RAD_PER_S * dt)
            .rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + input.pitch.clamp(-1.0, 1.0) * LOOK_SPEED_RAD_PER_S * dt)
            .clamp(-MAX_PITCH_RAD, MAX_PITCH_RAD);
        let mut speed = NOCLIP_SPEED_MPS;
        if input.fast {
            speed *= NOCLIP_FAST_MULTIPLIER;
        }
        if input.slow {
            speed *= NOCLIP_SLOW_MULTIPLIER;
        }
        let fwd = forward(self.yaw, self.pitch);
        let (sy, cy) = self.yaw.sin_cos();
        let right = [cy, sy, 0.0f32];
        let f = input.forward.clamp(-1.0, 1.0);
        let r = input.right.clamp(-1.0, 1.0);
        let u = input.up.clamp(-1.0, 1.0);
        let before = self.pos;
        let mut next = self.pos;
        for i in 0..3 {
            next[i] += (fwd[i] * f + right[i] * r) * speed * dt;
        }
        next[2] += u * speed * dt;
        if !finite3(next) {
            return false;
        }
        next[0] = next[0].clamp(-NOCLIP_MAX_COORD, NOCLIP_MAX_COORD);
        next[1] = next[1].clamp(-NOCLIP_MAX_COORD, NOCLIP_MAX_COORD);
        next[2] = next[2].clamp(NOCLIP_MIN_Z, NOCLIP_MAX_Z);
        self.pos = next;
        self.pos != before
    }

    /// Camera behind and above the ped, looking along the view.
    pub fn camera_pos(&self) -> [f32; 3] {
        let fwd = forward(self.yaw, self.pitch);
        [
            self.pos[0] - fwd[0] * NOCLIP_CAM_BACK_M,
            self.pos[1] - fwd[1] * NOCLIP_CAM_BACK_M,
            self.pos[2] - fwd[2] * NOCLIP_CAM_BACK_M + NOCLIP_CAM_UP_M,
        ]
    }

    pub fn camera_frame(&self) -> [[f32; 4]; 4] {
        frame_at(self.pos, self.camera_pos(), self.yaw, self.pitch)
    }
}

/// Spectate: a camera orbiting the watched player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
}

impl Orbit {
    /// Starts behind a target facing `heading`, a little above.
    pub fn new(heading: f32) -> Self {
        Self {
            yaw: if heading.is_finite() { heading } else { 0.0 },
            pitch: -0.25,
            dist: SPECTATE_DIST_DEFAULT_M,
        }
    }

    /// Arrows turn, `W`/`S` zoom in and out.
    pub fn step(&mut self, input: PhotoInput, dt_s: f32) {
        let dt = clamp_dt(dt_s);
        self.yaw = (self.yaw + input.yaw.clamp(-1.0, 1.0) * LOOK_SPEED_RAD_PER_S * dt)
            .rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + input.pitch.clamp(-1.0, 1.0) * LOOK_SPEED_RAD_PER_S * dt)
            .clamp(-MAX_PITCH_RAD, MAX_PITCH_RAD);
        self.dist = (self.dist - input.forward.clamp(-1.0, 1.0) * SPECTATE_ZOOM_MPS * dt)
            .clamp(SPECTATE_DIST_MIN_M, SPECTATE_DIST_MAX_M);
    }

    /// The point the camera looks at: the target's chest.
    fn focus(target: [f32; 3]) -> [f32; 3] {
        [target[0], target[1], target[2] + 0.6]
    }

    pub fn camera_pos(&self, target: [f32; 3]) -> [f32; 3] {
        let f = Self::focus(target);
        let fwd = forward(self.yaw, self.pitch);
        [
            f[0] - fwd[0] * self.dist,
            f[1] - fwd[1] * self.dist,
            f[2] - fwd[2] * self.dist,
        ]
    }

    /// `None` for a non-finite target.
    pub fn camera_frame(&self, target: [f32; 3]) -> Option<[[f32; 4]; 4]> {
        if !finite3(target) {
            return None;
        }
        Some(frame_at(
            target,
            self.camera_pos(target),
            self.yaw,
            self.pitch,
        ))
    }
}

/// Where the spectating ped waits for a target at `target`: beside it, at its height.
pub fn spectate_ped_spot(target: [f32; 3]) -> [f32; 3] {
    [target[0] + SPECTATE_PED_SIDE_M, target[1], target[2]]
}

/// Whether the spectating ped at `ped` should move to `spot` again.
pub fn spectate_needs_follow(ped: Option<[f32; 3]>, spot: [f32; 3]) -> bool {
    let Some(p) = ped else {
        return true;
    };
    let d = [spot[0] - p[0], spot[1] - p[1], spot[2] - p[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > SPECTATE_FOLLOW_SLACK_M
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn noclip_flies_along_the_view_and_stays_in_the_map() {
        let mut n = Noclip::new([0.0, 0.0, 10.0], 0.0);
        assert!(!n.step(PhotoInput::default(), 0.05), "no input, no move");
        let fwd = PhotoInput {
            forward: 1.0,
            ..PhotoInput::default()
        };
        assert!(n.step(fwd, 0.1));
        // Heading 0 faces +Y.
        assert!(close(n.pos[1], NOCLIP_SPEED_MPS * 0.1) && close(n.pos[0], 0.0));
        // A hitch is capped.
        n.step(fwd, 5.0);
        assert!(close(n.pos[1], 2.0 * NOCLIP_SPEED_MPS * 0.1));
        // Up and down, fast.
        let up = PhotoInput {
            up: 1.0,
            fast: true,
            ..PhotoInput::default()
        };
        n.step(up, 0.1);
        assert!(close(
            n.pos[2],
            10.0 + NOCLIP_SPEED_MPS * NOCLIP_FAST_MULTIPLIER * 0.1
        ));
        // Never past the map's edge.
        let mut far = Noclip::new(
            [NOCLIP_MAX_COORD - 0.1, 0.0, NOCLIP_MAX_Z],
            -std::f32::consts::FRAC_PI_2,
        );
        far.step(
            PhotoInput {
                forward: 1.0,
                up: 1.0,
                ..PhotoInput::default()
            },
            0.1,
        );
        assert!(far.pos[0] <= NOCLIP_MAX_COORD && far.pos[2] <= NOCLIP_MAX_Z);
    }

    #[test]
    fn noclip_camera_sits_behind_and_above() {
        let n = Noclip::new([10.0, 20.0, 30.0], 0.0);
        let c = n.camera_pos();
        assert!(close(c[0], 10.0));
        assert!(close(c[1], 20.0 - NOCLIP_CAM_BACK_M));
        assert!(close(c[2], 30.0 + NOCLIP_CAM_UP_M));
        let f = n.camera_frame();
        assert!(close(f[3][1], c[1]) && close(f[1][1], 1.0));
    }

    #[test]
    fn orbit_turns_zooms_and_looks_at_the_target() {
        let mut o = Orbit::new(0.0);
        let target = [100.0, 50.0, 20.0];
        let c = o.camera_pos(target);
        let d = ((c[0] - 100.0).powi(2) + (c[1] - 50.0).powi(2) + (c[2] - 20.6).powi(2)).sqrt();
        assert!(close(d, SPECTATE_DIST_DEFAULT_M));
        assert!(c[1] < 50.0 && c[2] > 20.6, "behind and above");
        o.step(
            PhotoInput {
                forward: 1.0,
                ..PhotoInput::default()
            },
            10.0,
        );
        assert!(o.dist < SPECTATE_DIST_DEFAULT_M && o.dist >= SPECTATE_DIST_MIN_M);
        for _ in 0..200 {
            o.step(
                PhotoInput {
                    forward: 1.0,
                    ..PhotoInput::default()
                },
                0.1,
            );
        }
        assert!(close(o.dist, SPECTATE_DIST_MIN_M));
        assert!(o.camera_frame([f32::NAN, 0.0, 0.0]).is_none());
        assert!(o.camera_frame(target).is_some());
    }

    #[test]
    fn the_spectating_ped_follows_with_slack() {
        let spot = spectate_ped_spot([0.0, 0.0, 10.0]);
        assert!(close(spot[2], 10.0), "never under the ground");
        assert!(close(spot[0], SPECTATE_PED_SIDE_M));
        assert!(spectate_needs_follow(None, spot));
        assert!(!spectate_needs_follow(Some(spot), spot));
        assert!(!spectate_needs_follow(Some([5.0, 5.0, spot[2]]), spot));
        assert!(spectate_needs_follow(Some([20.0, 0.0, spot[2]]), spot));
    }
}

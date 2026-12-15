//! Server-Gated 4 s Killer-Cam (`L6-Lite`, `killer_cam.rs`).
//!
//! Provides a safe, read-only post-death killer-cam state machine with strict anti-ESP &
//! zero-leak invariants:
//! - **Server-gated:** Disabled by default; refuses to activate unless the connected server
//!   explicitly enables killer-cam via [`KillerCamConfig::server_enabled`].
//! - **Hard-capped `<= 4.0 s`:** Any server-supplied duration above [`MAX_KILLER_CAM_DURATION`]
//!   (`4.0 s`) is clamped to `4.0 s`, and expiry automatically deactivates the camera.
//! - **No free-cam ESP & zero `world_sync` mutation:** Tracks ONLY the single validated attacker
//!   net-ID and finite world coordinates within [`MAX_KILLER_CAM_TRACK_DISTANCE_M`] (`300 m`) of
//!   the victim's death spot, anchored near the victim looking toward the attacker.
//! - **Zero-leak teardown:** `on_respawn()`, `cancel()`, and `reset_on_detach()` immediately clear
//!   every field so no stale camera override can ever survive respawn or server switch.

use std::time::{Duration, Instant};

/// Absolute maximum duration of the post-death killer-cam (`4.0 s`).
pub const MAX_KILLER_CAM_DURATION: Duration = Duration::from_secs(4);

/// Maximum distance (`300 m`) within which attacker position updates are accepted (anti-ESP cap).
pub const MAX_KILLER_CAM_TRACK_DISTANCE_M: f32 = 300.0;

/// Horizontal camera backoff (`2.6 m`) behind the victim's death coordinate.
pub const KILLER_CAM_BACKOFF_M: f32 = 2.6;

/// Vertical camera elevation (`1.45 m`) above the victim's death coordinate.
pub const KILLER_CAM_HEIGHT_M: f32 = 1.45;

/// Default killer-cam field of view (`52 deg`, gentle zoom toward the attacker).
pub const KILLER_CAM_FOV_DEG: f32 = 52.0;

/// Server-replicated policy controlling whether killer-cam is allowed on this server.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct KillerCamConfig {
    /// Must be `true` (explicitly enabled by server) for killer-cam to ever activate.
    pub server_enabled: bool,
    /// Requested duration (clamped strictly to `<= 4.0 s`).
    pub duration: Duration,
}

impl Default for KillerCamConfig {
    fn default() -> Self {
        Self {
            server_enabled: false,
            duration: MAX_KILLER_CAM_DURATION,
        }
    }
}

impl KillerCamConfig {
    /// Returns the effective clamped duration (`0.5 s..=4.0 s`).
    pub fn effective_duration(&self) -> Duration {
        let min_d = Duration::from_millis(500);
        self.duration.clamp(min_d, MAX_KILLER_CAM_DURATION)
    }
}

/// Read-only camera pose output consumed by the renderer/camera bridge while killer-cam is active.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct KillerCamPose {
    pub attacker_net_id: u32,
    pub cam_pos: [f32; 3],
    pub look_at: [f32; 3],
    pub fov_deg: f32,
    pub remaining_s: f32,
    pub progress: f32,
}

#[derive(Copy, Clone, Debug)]
struct ActiveKillerCam {
    attacker_net_id: u32,
    victim_death_pos: [f32; 3],
    last_attacker_pos: [f32; 3],
    started_at: Instant,
    duration: Duration,
}

/// Safe, server-gated 4-second post-death killer-cam state machine.
#[derive(Copy, Clone, Debug, Default)]
pub struct KillerCamState {
    config: KillerCamConfig,
    active: Option<ActiveKillerCam>,
}

impl KillerCamState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates server-authoritative killer-cam policy. Disabling on the server immediately aborts
    /// any currently active killer-cam.
    pub fn set_server_config(&mut self, config: KillerCamConfig) {
        self.config = config;
        if !self.config.server_enabled {
            self.active = None;
        }
    }

    pub fn config(&self) -> KillerCamConfig {
        self.config
    }

    /// Returns `true` when killer-cam is currently active.
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Attempts to start the killer-cam on local player death.
    ///
    /// Rejects (returns `false`) if:
    /// - `!config.server_enabled`,
    /// - `attacker_net_id == 0` (environmental / self-inflicted death),
    /// - either coordinate is non-finite, or
    /// - attacker exceeds [`MAX_KILLER_CAM_TRACK_DISTANCE_M`] (`300 m`) from the victim.
    pub fn begin_on_death(
        &mut self,
        attacker_net_id: u32,
        victim_death_pos: [f32; 3],
        attacker_pos: [f32; 3],
        now: Instant,
    ) -> bool {
        if !self.config.server_enabled || attacker_net_id == 0 {
            self.active = None;
            return false;
        }
        if !is_finite_vec3(victim_death_pos) || !is_finite_vec3(attacker_pos) {
            self.active = None;
            return false;
        }
        if dist3(victim_death_pos, attacker_pos) > MAX_KILLER_CAM_TRACK_DISTANCE_M {
            self.active = None;
            return false;
        }
        self.active = Some(ActiveKillerCam {
            attacker_net_id,
            victim_death_pos,
            last_attacker_pos: attacker_pos,
            started_at: now,
            duration: self.config.effective_duration(),
        });
        true
    }

    /// Advances the killer-cam for `now` using an optional fresh read-only position of the
    /// tracked attacker. Returns `Some(KillerCamPose)` while active, or `None` once expired or
    /// inactive.
    pub fn tick(
        &mut self,
        now: Instant,
        attacker_pos_update: Option<(u32, [f32; 3])>,
    ) -> Option<KillerCamPose> {
        if !self.config.server_enabled {
            self.active = None;
            return None;
        }
        let act = self.active.as_mut()?;
        let elapsed = now.saturating_duration_since(act.started_at);
        if elapsed >= act.duration {
            self.active = None;
            return None;
        }

        // Only accept finite updates for the exact tracked attacker within the anti-ESP radius.
        if let Some((net_id, pos)) = attacker_pos_update
            && net_id == act.attacker_net_id
            && is_finite_vec3(pos)
            && dist3(act.victim_death_pos, pos) <= MAX_KILLER_CAM_TRACK_DISTANCE_M
        {
            act.last_attacker_pos = pos;
        }

        let cam_pos = compute_anchored_cam_pos(act.victim_death_pos, act.last_attacker_pos);
        let look_at = [
            act.last_attacker_pos[0],
            act.last_attacker_pos[1],
            act.last_attacker_pos[2] + 0.65,
        ];
        let remaining = act.duration.saturating_sub(elapsed);
        let progress = (elapsed.as_secs_f32() / act.duration.as_secs_f32()).clamp(0.0, 1.0);

        Some(KillerCamPose {
            attacker_net_id: act.attacker_net_id,
            cam_pos,
            look_at,
            fov_deg: KILLER_CAM_FOV_DEG,
            remaining_s: remaining.as_secs_f32(),
            progress,
        })
    }

    /// Immediately clears killer-cam state when the local player respawns.
    pub fn on_respawn(&mut self) {
        self.active = None;
    }

    /// Immediately cancels killer-cam (e.g. player skips death cam).
    pub fn cancel(&mut self) {
        self.active = None;
    }

    /// Guaranteed zero-leak teardown on DLL detach or server switch (resets server config too).
    pub fn reset_on_detach(&mut self) {
        self.active = None;
        self.config = KillerCamConfig::default();
    }
}

fn is_finite_vec3(v: [f32; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

fn dist3(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Anchors the killer camera `KILLER_CAM_BACKOFF_M` behind the victim's death spot along the
/// horizontal axis pointing away from the attacker (never detaching into free-cam ESP).
fn compute_anchored_cam_pos(victim: [f32; 3], attacker: [f32; 3]) -> [f32; 3] {
    let dx = attacker[0] - victim[0];
    let dy = attacker[1] - victim[1];
    let horiz = (dx * dx + dy * dy).sqrt();
    let (ux, uy) = if horiz > 0.05 {
        (dx / horiz, dy / horiz)
    } else {
        (0.0, 1.0)
    };
    [
        victim[0] - ux * KILLER_CAM_BACKOFF_M,
        victim[1] - uy * KILLER_CAM_BACKOFF_M,
        victim[2] + KILLER_CAM_HEIGHT_M,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn killer_cam_is_strictly_server_gated_and_hard_capped_at_4_seconds() {
        let t0 = Instant::now();
        let mut cam = KillerCamState::new();

        // Disabled by default -> refuses to activate.
        assert!(!cam.begin_on_death(42, [0.0, 0.0, 10.0], [15.0, 0.0, 10.0], t0));
        assert!(!cam.is_active());

        // Enable on server with excessive 12 s request -> clamped strictly to 4.0 s!
        cam.set_server_config(KillerCamConfig {
            server_enabled: true,
            duration: Duration::from_secs(12),
        });
        assert_eq!(cam.config().effective_duration(), MAX_KILLER_CAM_DURATION);
        assert!(cam.begin_on_death(42, [0.0, 0.0, 10.0], [20.0, 0.0, 10.0], t0));
        assert!(cam.is_active());

        // Mid-duration tick tracks attacker smoothly from victim-anchored camera.
        let pose = cam
            .tick(t0 + Duration::from_secs(2), Some((42, [25.0, 0.0, 10.0])))
            .expect("active at 2s");
        assert_eq!(pose.attacker_net_id, 42);
        assert!((pose.cam_pos[0] - (-KILLER_CAM_BACKOFF_M)).abs() < 1e-4);
        assert!((pose.look_at[0] - 25.0).abs() < 1e-4);
        assert!((pose.progress - 0.5).abs() < 1e-3);

        // At 4.0 s, expires automatically with zero lingering state.
        assert!(cam.tick(t0 + Duration::from_secs(4), None).is_none());
        assert!(!cam.is_active());
    }

    #[test]
    fn killer_cam_rejects_esp_range_nonfinite_coords_and_clears_on_respawn_or_detach() {
        let t0 = Instant::now();
        let mut cam = KillerCamState::new();
        cam.set_server_config(KillerCamConfig {
            server_enabled: true,
            duration: Duration::from_secs(4),
        });

        // Non-finite coordinates, zero attacker ID, and > 300 m attackers rejected.
        assert!(!cam.begin_on_death(0, [0.0; 3], [5.0, 0.0, 0.0], t0));
        assert!(!cam.begin_on_death(7, [f32::NAN, 0.0, 0.0], [5.0, 0.0, 0.0], t0));
        assert!(!cam.begin_on_death(7, [0.0; 3], [450.0, 0.0, 0.0], t0));

        // Valid start, then attacker teleports to 900 m away -> ignored, holds last valid look-at!
        assert!(cam.begin_on_death(7, [0.0, 0.0, 10.0], [10.0, 0.0, 10.0], t0));
        let p = cam
            .tick(t0 + Duration::from_secs(1), Some((7, [900.0, 0.0, 10.0])))
            .expect("active");
        assert!((p.look_at[0] - 10.0).abs() < 1e-4);

        // Wrong attacker net-ID update ignored too.
        let p2 = cam
            .tick(t0 + Duration::from_secs(2), Some((99, [50.0, 0.0, 10.0])))
            .expect("active");
        assert!((p2.look_at[0] - 10.0).abs() < 1e-4);

        // Respawn & detach guarantee zero-leak teardown.
        cam.on_respawn();
        assert!(!cam.is_active());

        assert!(cam.begin_on_death(7, [0.0; 3], [8.0, 0.0, 0.0], t0));
        cam.reset_on_detach();
        assert!(!cam.is_active());
        assert!(!cam.config().server_enabled);
    }
}

//! Remote peer registry entry and snapshot interpolation buffer for smooth M2 rendering.

use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};

use crate::net_timeline::PeerDelay;
use crate::types::{NetEntityId, PeerInfo, PlayerId, PlayerState, player_flags};

/// Default render delay behind latest received snapshot (milliseconds).
pub const DEFAULT_INTERP_DELAY_MS: u64 = 100;

/// Maximum dead-reckoning extrapolation window when packets arrive late (milliseconds).
pub const MAX_EXTRAPOLATION_MS: u64 = 150;

/// Maximum number of recent snapshots retained per remote player.
const MAX_SNAPSHOT_HISTORY: usize = 16;

// A pair of adjacent reports at 60 Hz can come from the same input frame.
const STOP_CONFIRM_MS: u64 = 40;

// Even a stationary jump wind-up interrupts a ground stride or a confirmed stop.
const GROUND_MOTION_EXCLUSIONS: u32 =
    player_flags::IN_VEHICLE | player_flags::DEAD | player_flags::ACTIONS;

/// Squared displacement threshold (5.0 m) above which on-foot / transition interpolation snaps.
const TELEPORT_SNAP_ON_FOOT_SQ: f32 = 25.0;

/// Squared displacement threshold (30.0 m) above which in-vehicle interpolation snaps.
const TELEPORT_SNAP_VEHICLE_SQ: f32 = 900.0;

/// Default spacing of server snapshots (ms, 25 Hz).
pub const DEFAULT_SNAPSHOT_INTERVAL_MS: u64 = 40;

#[derive(Clone, Debug)]
struct TimedSnapshot {
    recv_ms: u64,
    server_time_ms: u64,
    state: PlayerState,
    stride: Option<Stride>,
}

#[derive(Clone, Copy, Debug)]
struct Stride {
    pos: [f32; 2],
    vel: [f32; 2],
}

impl TimedSnapshot {
    fn for_render(&self) -> std::borrow::Cow<'_, PlayerState> {
        let Some(stride) = self.stride else {
            return std::borrow::Cow::Borrowed(&self.state);
        };
        let mut pose = self.state.clone();
        pose.pos[..2].copy_from_slice(&stride.pos);
        pose.vel[..2].copy_from_slice(&stride.vel);
        std::borrow::Cow::Owned(pose)
    }
}

/// Smoothly interpolated/extrapolated render transform for a remote player.
#[derive(Clone, Debug, PartialEq)]
pub struct InterpolatedState {
    pub player_id: PlayerId,
    pub pos: [f32; 3],
    pub heading: f32,
    pub vel: [f32; 3],
    pub ped_model: u64,
    pub weapon_hash: u32,
    pub flags: u32,
    pub veh_net_id: NetEntityId,
    pub veh_model: u64,
    pub veh_pos: [f32; 3],
    pub veh_heading: f32,
    pub seat_idx: i8,
}

impl From<&PlayerState> for InterpolatedState {
    fn from(s: &PlayerState) -> Self {
        Self {
            player_id: s.player_id,
            pos: s.pos,
            heading: s.heading,
            vel: s.vel,
            ped_model: s.ped_model,
            weapon_hash: s.weapon_hash,
            flags: s.flags,
            veh_net_id: s.veh_net_id,
            veh_model: s.veh_model,
            veh_pos: s.veh_pos,
            veh_heading: s.veh_heading,
            seat_idx: s.seat_idx,
        }
    }
}

/// Tracked remote player with identity metadata and snapshot interpolation history.
#[derive(Clone, Debug)]
pub struct RemotePlayer {
    pub player_id: PlayerId,
    pub nickname: String,
    pub ped_model: u64,
    pub last_seq: u32,
    pub last_recv_ms: u64,
    last_server_time_ms: u64,
    /// Tick of the last accepted player pose, comparable to vehicle snapshots.
    pub(crate) last_snapshot_tick: Option<u32>,
    interp_delay_ms: u64,
    snapshot_interval_ms: u64,
    peer_delay: PeerDelay,
    /// Delay beyond the shared render clock's, so slow-path peers are drawn further back.
    extra_delay_ms: u64,
    snapshots: VecDeque<TimedSnapshot>,
}

impl RemotePlayer {
    pub fn from_peer_info(info: PeerInfo) -> Self {
        Self {
            player_id: info.player_id,
            nickname: info.nickname,
            ped_model: info.ped_model,
            last_seq: 0,
            last_recv_ms: 0,
            last_server_time_ms: 0,
            last_snapshot_tick: None,
            interp_delay_ms: DEFAULT_INTERP_DELAY_MS,
            snapshot_interval_ms: DEFAULT_SNAPSHOT_INTERVAL_MS,
            peer_delay: PeerDelay::default(),
            extra_delay_ms: 0,
            snapshots: VecDeque::with_capacity(MAX_SNAPSHOT_HISTORY),
        }
    }

    pub fn new(player_id: PlayerId, nickname: impl Into<String>, ped_model: u64) -> Self {
        Self::from_peer_info(PeerInfo {
            player_id,
            nickname: nickname.into(),
            ped_model,
        })
    }

    /// Configures the interpolation delay in milliseconds.
    pub fn set_interp_delay_ms(&mut self, delay_ms: u64) {
        self.interp_delay_ms = delay_ms;
    }

    /// Sets the expected spacing of server snapshots (ms), used to anchor movement that starts
    /// after an idle heartbeat gap.
    pub fn set_snapshot_interval_ms(&mut self, interval_ms: u64) {
        self.snapshot_interval_ms = interval_ms.clamp(5, 200);
    }

    /// Feeds this peer's lateness estimator; `clock_delay_ms` is the shared render clock's delay.
    pub fn observe_arrival(
        &mut self,
        recv_ms: u64,
        server_ms: u64,
        poll_gap_ms: u64,
        clock_delay_ms: f32,
    ) {
        self.peer_delay.observe(
            recv_ms,
            server_ms,
            poll_gap_ms,
            self.snapshot_interval_ms as f32,
        );
        self.extra_delay_ms = (self.peer_delay.delay_ms() - clock_delay_ms).max(0.0) as u64;
    }

    /// This peer's own render delay (ms).
    pub fn peer_delay_ms(&self) -> f32 {
        self.peer_delay.delay_ms()
    }

    /// Like [`Self::sample_at_server_time`] but pushed back by this peer's extra delay.
    pub fn sample_rendered(&self, render_server_time_ms: u64) -> Option<InterpolatedState> {
        self.sample_at_server_time(render_server_time_ms.saturating_sub(self.extra_delay_ms))
    }

    /// Server timeline stamp (ms) of the newest buffered snapshot, if any.
    pub fn newest_server_time_ms(&self) -> Option<u64> {
        self.snapshots.back().map(|s| s.server_time_ms)
    }

    /// Returns the most recently received raw [`PlayerState`], if any.
    pub fn latest_state(&self) -> Option<&PlayerState> {
        self.snapshots.back().map(|s| &s.state)
    }

    /// Returns the latest monotonic wire `server_time_ms` received for this peer (0 if none).
    pub fn latest_server_time_ms(&self) -> u64 {
        self.last_server_time_ms
    }

    /// Iterates over all buffered snapshots in chronological order as
    /// `(recv_ms, server_time_ms, &PlayerState)`.
    pub fn snapshots_iter(&self) -> impl Iterator<Item = (u64, u64, &PlayerState)> {
        self.snapshots
            .iter()
            .map(|s| (s.recv_ms, s.server_time_ms, &s.state))
    }

    /// Number of buffered snapshots currently held for interpolation.
    pub fn snapshot_count(&self) -> usize {
        self.snapshots.len()
    }

    /// Pushes a new incoming snapshot (ignoring out-of-order stale sequences).
    pub fn push_snapshot(&mut self, state: PlayerState, recv_ms: u64) {
        self.push_snapshot_with_server_time(state, recv_ms, recv_ms);
    }

    /// Pushes a new incoming snapshot tagged with both local arrival time (`recv_ms`) and the
    /// authoritative wire server timeline (`server_time_ms`), preserving spacing across bursts.
    pub fn push_snapshot_with_server_time(
        &mut self,
        state: PlayerState,
        recv_ms: u64,
        server_time_ms: u64,
    ) {
        self.push_snapshot_at_tick(state, recv_ms, server_time_ms, None);
    }

    pub(crate) fn push_snapshot_at_tick(
        &mut self,
        mut state: PlayerState,
        recv_ms: u64,
        server_time_ms: u64,
        server_tick: Option<u32>,
    ) {
        // A compact snapshot uses the server tick as its sequence. Zero is
        // a real publication after wrap, even though unticked samples use
        // sequence zero to mean that no local sequence was supplied.
        if let (Some(tick), Some(last)) = (server_tick, self.last_snapshot_tick)
            && (tick.wrapping_sub(last) as i32) <= 0
        {
            return;
        }
        if self.last_seq != 0
            && state.seq != 0
            && (state.seq.wrapping_sub(self.last_seq) as i32) <= 0
        {
            return;
        }
        if state.seq != 0 {
            self.last_seq = state.seq;
        }
        if state.ped_model != 0 {
            self.ped_model = state.ped_model;
        } else {
            state.ped_model = self.ped_model;
        }
        self.last_recv_ms = recv_ms;
        self.last_snapshot_tick = server_tick;
        self.last_server_time_ms = self.last_server_time_ms.max(server_time_ms);

        // Keep server timeline monotonic; if two packets arrive in the same local ms burst,
        // preserve their exact server-side spacing on the local timeline too.
        let (ts_recv, ts_server) = match self.snapshots.back() {
            Some(prev) => {
                let ts_server = server_time_ms.max(prev.server_time_ms);
                let dt_srv = ts_server.saturating_sub(prev.server_time_ms);
                let ts_recv = if recv_ms <= prev.recv_ms && dt_srv > 0 {
                    prev.recv_ms
                        .saturating_add(dt_srv)
                        .min(recv_ms.saturating_add(200))
                } else {
                    recv_ms.max(prev.recv_ms)
                };
                (ts_recv, ts_server)
            }
            None => (recv_ms, server_time_ms),
        };

        // A stationary peer is only refreshed by slow idle heartbeats. When it starts moving, the
        // previous sample can be up to ~600 ms old, and interpolating across that whole gap makes
        // the avatar creep forward before the real motion. Anchor a copy of the resting pose one
        // snapshot interval before the first moving sample so motion starts when it really did.
        let interval = self.snapshot_interval_ms;
        let hold = self.snapshots.back().and_then(|prev| {
            let gap = ts_server.saturating_sub(prev.server_time_ms);
            let resting = vel_sq(prev.state.vel) < 0.05 * 0.05;
            let moved = dist_sq(prev.state.pos, state.pos) > 1e-6;
            (gap > interval.saturating_mul(2) && resting && moved).then(|| TimedSnapshot {
                recv_ms: ts_recv.saturating_sub(interval).max(prev.recv_ms),
                server_time_ms: ts_server - interval,
                state: prev.state.clone(),
                stride: None,
            })
        });
        if let Some(hold) = hold {
            if self.snapshots.len() >= MAX_SNAPSHOT_HISTORY {
                self.snapshots.pop_front();
            }
            self.snapshots.push_back(hold);
        }

        if self.snapshots.len() >= MAX_SNAPSHOT_HISTORY {
            self.snapshots.pop_front();
        }
        self.snapshots.push_back(TimedSnapshot {
            recv_ms: ts_recv,
            server_time_ms: ts_server,
            state,
            stride: None,
        });
        self.bridge_stride();
    }

    /// Samples an interpolated (or short-window extrapolated) state at local `now_ms`.
    pub fn sample(&self, now_ms: u64) -> Option<InterpolatedState> {
        let target_ms = now_ms.saturating_sub(self.interp_delay_ms);
        self.sample_on_timeline(target_ms, |s| s.recv_ms)
    }

    /// Samples on the authoritative wire server timeline using `server_now_ms - interp_delay_ms`.
    pub fn sample_server_timeline(&self, server_now_ms: u64) -> Option<InterpolatedState> {
        let target_ms = server_now_ms.saturating_sub(self.interp_delay_ms);
        self.sample_on_timeline(target_ms, |s| s.server_time_ms)
    }

    /// Samples on the authoritative wire server timeline at an explicit `render_server_time_ms`.
    pub fn sample_at_server_time(&self, render_server_time_ms: u64) -> Option<InterpolatedState> {
        self.sample_on_timeline(render_server_time_ms, |s| s.server_time_ms)
    }

    // When the sender goes quiet the relay stops projecting after 120 ms.
    // The following live sample can already be in the playout buffer. Use
    // it only when two measured strides or a confirmed delayed stop explain
    // the whole displacement.
    // Do not edit the received history or extend the extrapolation horizon.
    fn bridge_stride(&mut self) {
        let moving = |s: &PlayerState| s.vel[0] * s.vel[0] + s.vel[1] * s.vel[1] >= 0.25;
        let newest = self.snapshots.len() - 1;
        let braking = !moving(&self.snapshots[newest].state);
        let right = if braking {
            // A held relay position can be followed by a jump to the real
            // stop. Require two equal samples on either side of that jump.
            let stationary_pair = |end: usize| {
                let a = &self.snapshots[end - 1].state;
                let b = &self.snapshots[end].state;
                vel_sq(a.vel) < 0.05 * 0.05
                    && vel_sq(b.vel) < 0.05 * 0.05
                    && dist_sq(a.pos, b.pos) < 1e-6
            };
            if newest < 4
                || self.snapshots[newest]
                    .server_time_ms
                    .saturating_sub(self.snapshots[newest - 1].server_time_ms)
                    < STOP_CONFIRM_MS
                || !stationary_pair(newest)
                || dist_sq(
                    self.snapshots[newest - 1].state.pos,
                    self.snapshots[newest - 2].state.pos,
                ) < 1e-6
                || !stationary_pair(newest - 2)
            {
                return;
            }
            newest - 1
        } else {
            newest
        };
        if right < 2 || moving(&self.snapshots[right - 1].state) {
            return;
        }
        let mut left = right - 2;
        while !moving(&self.snapshots[left].state) {
            if left == 0 {
                return;
            }
            left -= 1;
        }
        let first = &self.snapshots[left];
        let last = &self.snapshots[right];
        let start = first.server_time_ms;
        let interval = last.server_time_ms.saturating_sub(start);
        // At 25 Hz one lost relay tick can leave 240 ms between two
        // confirmed strides. Bound the interpolation to two relay horizons.
        let max_gap = 2 * crate::net_timeline::MAX_RELAY_EXTRAPOLATION_MS;
        if !(1..=max_gap).contains(&interval) {
            return;
        }
        let a = &first.state;
        let b = &last.state;
        let dt = interval as f32 * 0.001;
        let dx = b.pos[0] - a.pos[0];
        let dy = b.pos[1] - a.pos[1];
        let distance = dx.hypot(dy);
        if !(0.04..=2.5).contains(&distance) {
            return;
        }
        let mut initial_travel = distance;
        if braking {
            // Never front-load a normal restart. Only absorb a forward
            // discontinuity that would require accelerating above the
            // original speed, and that fits a monotonic braking curve.
            let held = &self.snapshots[right - 1];
            let jump_dt = last.server_time_ms.saturating_sub(held.server_time_ms) as f32 * 0.001;
            let jump = (b.pos[0] - held.state.pos[0]).hypot(b.pos[1] - held.state.pos[1]);
            let speed = a.vel[0].hypot(a.vel[1]);
            initial_travel = speed * dt;
            if held
                .server_time_ms
                .saturating_sub(self.snapshots[left + 1].server_time_ms)
                < STOP_CONFIRM_MS
                || jump <= speed * jump_dt + 0.02
                || !(0.5 * initial_travel..=initial_travel).contains(&distance)
                || dx * a.vel[0] + dy * a.vel[1] < 0.92 * distance * speed
                || self
                    .snapshots
                    .range(left + 1..right)
                    .any(|s| dist_sq(s.state.pos, held.state.pos) > 1e-6)
            {
                return;
            }
        } else {
            for state in [a, b] {
                // The older velocity can be tangent to the start of the bend.
                // Test speed and alignment separately so a real pause or reversal
                // cannot be hidden by the allowance for turning.
                let speed = state.vel[0].hypot(state.vel[1]);
                if (speed * dt - distance).abs() > 0.12 * distance + 0.01
                    || dx * state.vel[0] + dy * state.vel[1] < 0.92 * distance * speed
                {
                    return;
                }
            }
        }
        // The relay projects a moving anchor up to one horizon ahead.
        // A newer zero-velocity step is sent unprojected and may therefore
        // trail that anchor. Only bridge it with a confirmed end pose and
        // within the distance the relay itself could have added.
        let overlap = a.vel[0].hypot(a.vel[1])
            * (crate::net_timeline::MAX_RELAY_EXTRAPOLATION_MS as f32 * 0.001);
        let mut previous_along = -overlap * distance;
        for sample in self.snapshots.range(left..=newest) {
            let state = &sample.state;
            if state.seat_idx >= 0
                || state.veh_net_id.is_valid()
                || state.flags & GROUND_MOTION_EXCLUSIONS != 0
                || state.ped_model != a.ped_model
                || (state.pos[2] - a.pos[2]).abs() > 1.0
            {
                return;
            }
            // A stop or teleport away from the segment must not turn into a shortcut.
            let x = state.pos[0] - a.pos[0];
            let y = state.pos[1] - a.pos[1];
            let along = x * dx + y * dy;
            if along < previous_along - 0.02 * distance
                || along > (distance + 0.02) * distance
                || (x * dy - y * dx).abs() > 0.12 * distance
                || state.vel[0] * dx + state.vel[1] * dy < -0.05 * distance
            {
                return;
            }
            if sample.server_time_ms != start {
                previous_along = along;
            }
        }
        // Save the visual samples once. The left anchor may leave the ring
        // before these frames are played, which must not undo the repair.
        let (p0, p1, v0, v1) = (a.pos, b.pos, a.vel, b.vel);
        for sample in self.snapshots.range_mut(left + 1..right) {
            let t = sample.server_time_ms.saturating_sub(start) as f32 / interval as f32;
            // Quadratic ease out from the measured speed. Equal distances
            // reduce to linear interpolation for uninterrupted strides.
            let fraction = t + (initial_travel / distance - 1.0) * t * (1.0 - t);
            sample.stride = Some(Stride {
                pos: [
                    p0[0] + fraction * (p1[0] - p0[0]),
                    p0[1] + fraction * (p1[1] - p0[1]),
                ],
                vel: [v0[0] + t * (v1[0] - v0[0]), v0[1] + t * (v1[1] - v0[1])],
            });
        }
    }

    // A server can project a moving pose past the point at which the
    // sender stopped. Only brake early when the buffer already contains
    // two matching resting positions, not just a missing velocity read.
    fn cap_at_stop(&self, left: usize, rendered: &mut InterpolatedState) {
        let start = &self.snapshots[left];
        let [vx, vy, _] = start.state.vel;
        let speed_sq = vx * vx + vy * vy;
        if speed_sq < 0.25 || start.stride.is_some() {
            return;
        }
        let latest = &self.snapshots[self.snapshots.len() - 1];
        let resting = |s: &PlayerState| s.vel[0] * s.vel[0] + s.vel[1] * s.vel[1] < 0.05 * 0.05;
        if !resting(&latest.state) {
            return;
        }
        let horizon = crate::net_timeline::MAX_RELAY_EXTRAPOLATION_MS;
        let dx = rendered.pos[0] - latest.state.pos[0];
        let dy = rendered.pos[1] - latest.state.pos[1];
        if dx * vx + dy * vy <= 0.0
            || dx * dx + dy * dy > speed_sq * (horizon as f32 * 0.001).powi(2)
            || (dx * vy - dy * vx).powi(2) > 0.10 * 0.10 * speed_sq
        {
            return;
        }
        let mut stop_ms = None;
        for next in self.snapshots.range(left..) {
            let pose = &next.state;
            if next.stride.is_some()
                || pose.seat_idx >= 0
                || pose.veh_net_id.is_valid()
                || pose.flags & GROUND_MOTION_EXCLUSIONS != 0
                || pose.ped_model != start.state.ped_model
                || (pose.pos[2] - start.state.pos[2]).abs() > 0.5
            {
                return;
            }
            if resting(pose) {
                if (pose.pos[0] - latest.state.pos[0]).hypot(pose.pos[1] - latest.state.pos[1])
                    >= 0.02
                {
                    return;
                }
                stop_ms.get_or_insert(next.server_time_ms);
            } else if stop_ms.is_some() || vx * pose.vel[0] + vy * pose.vel[1] <= 0.0 {
                return;
            }
        }
        if let Some(at) = stop_ms
            && at.saturating_sub(start.server_time_ms) <= horizon + self.snapshot_interval_ms
            && latest.server_time_ms.saturating_sub(at) >= STOP_CONFIRM_MS
        {
            rendered.pos[..2].copy_from_slice(&latest.state.pos[..2]);
            rendered.vel[..2].fill(0.0);
        }
    }

    fn sample_on_timeline<F: Fn(&TimedSnapshot) -> u64>(
        &self,
        target_ms: u64,
        ts_of: F,
    ) -> Option<InterpolatedState> {
        let newest = self.snapshots.back()?;
        if self.snapshots.len() == 1 {
            return Some(extrapolate(&newest.state, ts_of(newest), target_ms));
        }

        // Before oldest buffered sample: clamp to oldest.
        let oldest = self.snapshots.front()?;
        if target_ms <= ts_of(oldest) {
            return Some(InterpolatedState::from(oldest.for_render().as_ref()));
        }

        // Ahead of newest buffered sample: bounded linear velocity dead-reckoning.
        if target_ms >= ts_of(newest) {
            return Some(extrapolate(&newest.state, ts_of(newest), target_ms));
        }

        // Find bracketing snapshots `ts(a) <= target_ms <= ts(b)`.
        for i in 0..self.snapshots.len() - 1 {
            let a = &self.snapshots[i];
            let b = &self.snapshots[i + 1];
            let a_ts = ts_of(a);
            let b_ts = ts_of(b);
            if target_ms >= a_ts && target_ms <= b_ts {
                let span = b_ts.saturating_sub(a_ts);
                let alpha = if span == 0 {
                    1.0
                } else {
                    ((target_ms - a_ts) as f32 / span as f32).clamp(0.0, 1.0)
                };
                let mut pose = interpolate(&a.for_render(), &b.for_render(), alpha);
                self.cap_at_stop(i, &mut pose);
                return Some(pose);
            }
        }

        Some(InterpolatedState::from(&newest.state))
    }
}

fn interpolate(a: &PlayerState, b: &PlayerState, t: f32) -> InterpolatedState {
    // Entering, switching and leaving a seat change the frame of reference.
    // Never combine tomorrow's seat with a point halfway through the door.
    if a.veh_net_id != b.veh_net_id
        || a.seat_idx != b.seat_idx
        || (a.flags ^ b.flags) & player_flags::IN_VEHICLE != 0
    {
        return InterpolatedState::from(if t < 1.0 { a } else { b });
    }
    let dx = b.pos[0] - a.pos[0];
    let dy = b.pos[1] - a.pos[1];
    let dz = b.pos[2] - a.pos[2];
    let dist_sq = dx * dx + dy * dy + dz * dz;
    let same_vehicle = a.veh_net_id == b.veh_net_id && b.veh_net_id.is_valid();
    let in_vehicle = b.veh_net_id.is_valid() || (b.flags & player_flags::IN_VEHICLE) != 0;
    let snap_sq = if in_vehicle && same_vehicle {
        TELEPORT_SNAP_VEHICLE_SQ
    } else {
        TELEPORT_SNAP_ON_FOOT_SQ
    };
    if dist_sq > snap_sq {
        return InterpolatedState::from(b);
    }

    InterpolatedState {
        player_id: b.player_id,
        pos: lerp_vec3(a.pos, b.pos, t),
        heading: lerp_angle(a.heading, b.heading, t),
        vel: lerp_vec3(a.vel, b.vel, t),
        ped_model: b.ped_model,
        weapon_hash: b.weapon_hash,
        flags: b.flags,
        veh_net_id: b.veh_net_id,
        veh_model: b.veh_model,
        veh_pos: if same_vehicle {
            lerp_vec3(a.veh_pos, b.veh_pos, t)
        } else {
            b.veh_pos
        },
        veh_heading: if same_vehicle {
            lerp_angle(a.veh_heading, b.veh_heading, t)
        } else {
            b.veh_heading
        },
        seat_idx: b.seat_idx,
    }
}

fn extrapolate(s: &PlayerState, snap_ms: u64, target_ms: u64) -> InterpolatedState {
    let dt_ms = target_ms.saturating_sub(snap_ms).min(MAX_EXTRAPOLATION_MS);
    let dt = dt_ms as f32 / 1000.0;
    let mut out = InterpolatedState::from(s);
    if dt > 0.0 {
        out.pos = [
            s.pos[0] + s.vel[0] * dt,
            s.pos[1] + s.vel[1] * dt,
            s.pos[2] + s.vel[2] * dt,
        ];
        if s.veh_net_id.is_valid() {
            out.veh_pos = [
                s.veh_pos[0] + s.vel[0] * dt,
                s.veh_pos[1] + s.vel[1] * dt,
                s.veh_pos[2] + s.vel[2] * dt,
            ];
        }
    }
    // The engine also consumes velocity to drive animation and physics.
    // A held pose must not continue running away between script ticks.
    if dt_ms == MAX_EXTRAPOLATION_MS {
        out.vel = [0.0; 3];
    }
    out
}

#[inline]
fn vel_sq(v: [f32; 3]) -> f32 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

#[inline]
fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
}

#[inline]
fn lerp_vec3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Shortest-arc radian angle interpolation wrapped cleanly to `(-PI, PI]`.
#[inline]
pub fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    let mut diff = (b - a) % TAU;
    if diff > PI {
        diff -= TAU;
    } else if diff < -PI {
        diff += TAU;
    }
    let mut res = (a + diff * t) % TAU;
    if res > PI {
        res -= TAU;
    } else if res < -PI {
        res += TAU;
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_at_40_ms(samples: &[(f32, f32)], action_ms: u32, flags: u32) -> InterpolatedState {
        let mut peer = RemotePlayer::new(PlayerId(3), "Runner", 0);
        for (ms, &(x, vx)) in (0_u32..).step_by(40).zip(samples) {
            let state = PlayerState {
                player_id: peer.player_id,
                seq: ms + 1,
                pos: [x, 0.0, 0.0],
                vel: [vx, 0.0, 0.0],
                flags: if ms == action_ms { flags } else { 0 },
                ..PlayerState::default()
            };
            peer.push_snapshot_with_server_time(state, u64::from(ms) + 30, u64::from(ms));
        }
        peer.sample_at_server_time(40).unwrap()
    }

    #[test]
    fn stride_recovery_respects_a_stationary_action_between_running_samples() {
        let samples = [(0.0, 5.0), (0.1, 0.0), (0.4, 5.0)];
        let ordinary = render_at_40_ms(&samples, 40, 0);
        assert_eq!((ordinary.pos[0], ordinary.vel[0]), (0.2, 5.0));
        for action in [
            player_flags::JUMPING,
            player_flags::FALLING,
            player_flags::VAULTING,
            player_flags::CLIMBING,
        ] {
            let pose = render_at_40_ms(&samples, 40, action);
            assert_eq!(pose.flags, action);
            assert_eq!((pose.pos[0], pose.vel[0]), (0.1, 0.0));
        }
    }

    #[test]
    fn a_future_action_cannot_confirm_an_earlier_ground_stop() {
        let samples = [(0.0, 5.0), (0.2, 5.0), (0.1, 0.0), (0.1, 0.0)];
        let ordinary = render_at_40_ms(&samples, 120, 0);
        assert_eq!((ordinary.pos[0], ordinary.vel[0]), (0.1, 0.0));
        for ms in [80, 120] {
            let pose = render_at_40_ms(&samples, ms, player_flags::JUMPING);
            assert_eq!(pose.flags, 0);
            assert_eq!((pose.pos[0], pose.vel[0]), (0.2, 5.0));
        }
    }
}

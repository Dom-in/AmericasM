//! Voice v2 DSP: 3D spatial/HRTF mixer (`SpatialVoiceMixer`), smooth acoustic occlusion filter
//! (`AcousticOcclusionFilter`), radio bandpass + squelch + static + priority ducking
//! (`RadioDspProcessor`), energy/ZCR VAD (`EnergyZcrVad`), and smooth `NoiseGate`.
//!
//! 100% clean-room pure Rust DSP with zero external dependencies, NaN/Inf sanitization, and
//! bounded output guarantees.

use std::collections::{HashMap, HashSet};
use std::f32::consts::{FRAC_1_SQRT_2, PI};

use americasm_proto::{PlayerId, VoiceRange};

use crate::spatial::{ListenerPose, inverse_distance_gain};

/// Default DSP sample rate (48 kHz, matching Opus & WASAPI).
pub const DSP_DEFAULT_SAMPLE_RATE_HZ: f32 = 48_000.0;

/// Open-air acoustic occlusion cutoff frequency (18 kHz).
pub const OCCLUSION_OPEN_AIR_HZ: f32 = 18_000.0;

/// Fully occluded (closed vehicle windows / separate interior room) cutoff frequency (900 Hz).
pub const OCCLUSION_CLOSED_HZ: f32 = 900.0;

/// Radio bandpass lower cutoff (300 Hz).
pub const RADIO_HPF_HZ: f32 = 300.0;

/// Radio bandpass upper cutoff (3400 Hz).
pub const RADIO_LPF_HZ: f32 = 3_400.0;

/// Maximum ITD delay buffer length in samples (~1.3 ms at 48 kHz, plenty for 0.65 ms human head ITD).
const MAX_ITD_DELAY_SAMPLES: usize = 64;
const ITD_MASK: usize = MAX_ITD_DELAY_SAMPLES - 1;

/// Maximum human interaural time difference (±0.65 ms ≈ ±31 samples at 48 kHz).
pub const MAX_ITD_SECONDS: f32 = 0.00065;

/// Open-ear (ipsilateral) head-shadow low-pass cutoff frequency (18 kHz).
pub const HEAD_SHADOW_OPEN_HZ: f32 = 18_000.0;

/// Contralateral (far-ear) head-shadow low-pass cutoff frequency at full ±90° azimuth (2.4 kHz).
pub const HEAD_SHADOW_SHADOWED_HZ: f32 = 2_400.0;

/// Maximum per-player volume override gain (`2.0` = +6 dB).
pub const MAX_PLAYER_VOLUME_GAIN: f32 = 2.0;

/// Sanitizes non-finite floats and flushes subnormals to zero to keep IIR filters 100% stable.
#[inline(always)]
fn sanitize_f32(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < 1e-24 {
        0.0
    } else {
        x
    }
}

/// Normalizes a 3D vector, returning `fallback` if zero-length or non-finite.
#[inline]
fn normalize3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if !len_sq.is_finite() || len_sq <= 1e-12 {
        return fallback;
    }
    let inv = 1.0 / len_sq.sqrt();
    [v[0] * inv, v[1] * inv, v[2] * inv]
}

/// 3D cross product `a x b`.
#[inline]
pub(crate) fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

// -----------------------------------------------------------------------------
// Full 3D Camera Listener Pose (`pos`, `forward`, `right`, `up`)
// -----------------------------------------------------------------------------

/// Full 3D listener camera pose with orthonormal basis (`pos`, `forward`, `right`, `up`).
///
/// Interoperates seamlessly with [`ListenerPose`] via `From` conversions while preserving
/// backwards compatibility with existing callers constructing `ListenerPose { pos, forward, right }`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CameraListenerPose {
    pub pos: [f32; 3],
    pub forward: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
}

impl CameraListenerPose {
    /// Constructs a normalized [`CameraListenerPose`] from live camera basis vectors.
    pub fn new(pos: [f32; 3], forward: [f32; 3], right: [f32; 3], up: [f32; 3]) -> Self {
        Self {
            pos,
            forward: normalize3(forward, [0.0, 1.0, 0.0]),
            right: normalize3(right, [1.0, 0.0, 0.0]),
            up: normalize3(up, [0.0, 0.0, 1.0]),
        }
    }

    /// Builds a horizontal camera pose from world position and yaw heading (0 = +Y north).
    pub fn from_pos_heading(pos: [f32; 3], heading_rad: f32) -> Self {
        let (s, c) = heading_rad.sin_cos();
        Self {
            pos,
            forward: [-s, c, 0.0],
            right: [c, s, 0.0],
            up: [0.0, 0.0, 1.0],
        }
    }
}

impl From<ListenerPose> for CameraListenerPose {
    fn from(p: ListenerPose) -> Self {
        Self::new(p.pos, p.forward, p.right, p.up())
    }
}

impl From<CameraListenerPose> for ListenerPose {
    fn from(p: CameraListenerPose) -> Self {
        Self {
            pos: p.pos,
            forward: p.forward,
            right: p.right,
        }
    }
}

// -----------------------------------------------------------------------------
// Direct Form II Transposed Biquad Filter (Unconditionally Stable)
// -----------------------------------------------------------------------------

#[derive(Copy, Clone, Debug)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }
}

impl Biquad {
    /// Configures a 2nd-order Butterworth low-pass filter (`Q = 1/sqrt(2)`).
    fn set_lowpass(&mut self, sample_rate_hz: f32, cutoff_hz: f32) {
        let sr = sample_rate_hz.max(8_000.0);
        let fc = cutoff_hz.clamp(40.0, sr * 0.45);
        let w0 = 2.0 * PI * fc / sr;
        let (sin_w0, cos_w0) = w0.sin_cos();
        let alpha = sin_w0 / (2.0 * FRAC_1_SQRT_2);
        let a0_inv = 1.0 / (1.0 + alpha);

        let one_minus_cos = 1.0 - cos_w0;
        self.b0 = (one_minus_cos * 0.5) * a0_inv;
        self.b1 = one_minus_cos * a0_inv;
        self.b2 = (one_minus_cos * 0.5) * a0_inv;
        self.a1 = (-2.0 * cos_w0) * a0_inv;
        self.a2 = (1.0 - alpha) * a0_inv;
    }

    /// Configures a 2nd-order Butterworth high-pass filter (`Q = 1/sqrt(2)`).
    fn set_highpass(&mut self, sample_rate_hz: f32, cutoff_hz: f32) {
        let sr = sample_rate_hz.max(8_000.0);
        let fc = cutoff_hz.clamp(20.0, sr * 0.45);
        let w0 = 2.0 * PI * fc / sr;
        let (sin_w0, cos_w0) = w0.sin_cos();
        let alpha = sin_w0 / (2.0 * FRAC_1_SQRT_2);
        let a0_inv = 1.0 / (1.0 + alpha);

        let one_plus_cos = 1.0 + cos_w0;
        self.b0 = (one_plus_cos * 0.5) * a0_inv;
        self.b1 = -one_plus_cos * a0_inv;
        self.b2 = (one_plus_cos * 0.5) * a0_inv;
        self.a1 = (-2.0 * cos_w0) * a0_inv;
        self.a2 = (1.0 - alpha) * a0_inv;
    }

    #[inline(always)]
    fn process(&mut self, input: f32) -> f32 {
        let x = sanitize_f32(input);
        let y = sanitize_f32(self.b0 * x + self.z1);
        self.z1 = sanitize_f32(self.b1 * x - self.a1 * y + self.z2);
        self.z2 = sanitize_f32(self.b2 * x - self.a2 * y);
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

// -----------------------------------------------------------------------------
// Acoustic Occlusion Filter (18 kHz open air -> 900 Hz occluded, smooth ramp)
// -----------------------------------------------------------------------------

/// Stable 2nd-order Butterworth low-pass acoustic occlusion filter that smoothly ramps its
/// cutoff frequency between open air (`18 kHz`) and fully occluded (`900 Hz`, e.g., closed
/// vehicle windows or separate interior room) with zero NaN/instability.
#[derive(Clone, Debug)]
pub struct AcousticOcclusionFilter {
    sample_rate_hz: f32,
    open_cutoff_hz: f32,
    occluded_cutoff_hz: f32,
    current_cutoff_hz: f32,
    target_cutoff_hz: f32,
    ramp_coeff: f32,
    biquad: Biquad,
}

impl Default for AcousticOcclusionFilter {
    fn default() -> Self {
        Self::new(DSP_DEFAULT_SAMPLE_RATE_HZ)
    }
}

impl AcousticOcclusionFilter {
    /// Creates an open-air occlusion filter at `sample_rate_hz` with a ~25 ms cutoff ramp.
    pub fn new(sample_rate_hz: f32) -> Self {
        let sr = if sample_rate_hz.is_finite() {
            sample_rate_hz.clamp(8_000.0, 192_000.0)
        } else {
            DSP_DEFAULT_SAMPLE_RATE_HZ
        };
        let open_hz = OCCLUSION_OPEN_AIR_HZ.min(sr * 0.45);
        let closed_hz = OCCLUSION_CLOSED_HZ.min(open_hz);
        // ~25 ms exponential smoothing time constant
        let tau_samples = (sr * 0.025).max(1.0);
        let ramp_coeff = 1.0 - (-1.0 / tau_samples).exp();

        let mut biquad = Biquad::default();
        biquad.set_lowpass(sr, open_hz);
        Self {
            sample_rate_hz: sr,
            open_cutoff_hz: open_hz,
            occluded_cutoff_hz: closed_hz,
            current_cutoff_hz: open_hz,
            target_cutoff_hz: open_hz,
            ramp_coeff,
            biquad,
        }
    }

    /// Sets normalized occlusion factor in `[0.0, 1.0]` (`0.0` = open air 18 kHz, `1.0` = closed 900 Hz).
    ///
    /// Cutoff ramps smoothly over subsequent samples to prevent zipper artifacts.
    pub fn set_occlusion(&mut self, occlusion: f32) {
        let occ = if occlusion.is_finite() {
            occlusion.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ratio = self.occluded_cutoff_hz / self.open_cutoff_hz;
        self.target_cutoff_hz = self.open_cutoff_hz * ratio.powf(occ);
    }

    /// Sets occlusion immediately without ramping (useful when initializing a new speaker).
    pub fn set_occlusion_immediate(&mut self, occlusion: f32) {
        self.set_occlusion(occlusion);
        self.current_cutoff_hz = self.target_cutoff_hz;
        self.biquad
            .set_lowpass(self.sample_rate_hz, self.current_cutoff_hz);
    }

    /// Returns the current smoothed cutoff frequency in Hz.
    pub fn current_cutoff_hz(&self) -> f32 {
        self.current_cutoff_hz
    }

    /// Returns the target cutoff frequency in Hz.
    pub fn target_cutoff_hz(&self) -> f32 {
        self.target_cutoff_hz
    }

    /// Processes a single normalized `f32` sample (`-1.0..=1.0`), ramping cutoff smoothly.
    #[inline]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let diff = self.target_cutoff_hz - self.current_cutoff_hz;
        if diff.abs() > 0.5 {
            self.current_cutoff_hz += diff * self.ramp_coeff;
            self.biquad
                .set_lowpass(self.sample_rate_hz, self.current_cutoff_hz);
        } else if diff != 0.0 {
            self.current_cutoff_hz = self.target_cutoff_hz;
            self.biquad
                .set_lowpass(self.sample_rate_hz, self.current_cutoff_hz);
        }
        self.biquad.process(input).clamp(-1.0, 1.0)
    }

    /// Processes a block of `f32` samples in-place.
    pub fn process_block(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample(*s);
        }
    }

    /// Processes a block of PCM16 samples in-place.
    pub fn process_i16(&mut self, samples: &mut [i16]) {
        const SCALE: f32 = 1.0 / 32_768.0;
        for s in samples.iter_mut() {
            let y = self.process_sample(f32::from(*s) * SCALE);
            *s = (y * 32_767.0)
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        }
    }

    /// Resets internal filter delay state.
    pub fn reset(&mut self) {
        self.biquad.reset();
    }
}

// -----------------------------------------------------------------------------
// Spatial Voice Mixer (Inverse-Distance Rolloff, HRTF ITD/ILD, Per-Player Overrides)
// -----------------------------------------------------------------------------

/// Computed 3D spatialization + HRTF parameters for a single voice source.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct SpatialHrtfParams {
    pub distance_m: f32,
    pub distance_gain: f32,
    pub left_gain: f32,
    pub right_gain: f32,
    /// Interaural Time Difference delay for the left ear (samples, `>= 0`).
    pub left_delay_samples: usize,
    /// Interaural Time Difference delay for the right ear (samples, `>= 0`).
    pub right_delay_samples: usize,
    /// Normalized azimuth pan in `[-1.0 (left), +1.0 (right)]`.
    pub azimuth_pan: f32,
    /// Normalized elevation in `[-1.0 (below), +1.0 (above)]`.
    pub elevation: f32,
}

/// Per-speaker short delay ring for subtle ITD (Interaural Time Difference) rendering.
#[derive(Copy, Clone, Debug)]
struct ItdDelayLine {
    buf: [f32; MAX_ITD_DELAY_SAMPLES],
    write_idx: usize,
}

impl Default for ItdDelayLine {
    fn default() -> Self {
        Self {
            buf: [0.0; MAX_ITD_DELAY_SAMPLES],
            write_idx: 0,
        }
    }
}

impl ItdDelayLine {
    #[inline(always)]
    fn push_and_read(&mut self, sample: f32, left_delay: usize, right_delay: usize) -> (f32, f32) {
        let s = sanitize_f32(sample);
        let w = self.write_idx & ITD_MASK;
        self.buf[w] = s;
        let ld = left_delay.min(ITD_MASK);
        let rd = right_delay.min(ITD_MASK);
        let l_idx = w.wrapping_sub(ld) & ITD_MASK;
        let r_idx = w.wrapping_sub(rd) & ITD_MASK;
        self.write_idx = (w + 1) & ITD_MASK;
        (self.buf[l_idx], self.buf[r_idx])
    }

    #[inline]
    fn reset(&mut self) {
        self.buf = [0.0; MAX_ITD_DELAY_SAMPLES];
        self.write_idx = 0;
    }
}

/// Zero-allocation per-ear 1-pole head-shadow low-pass filter.
///
/// Models high-frequency acoustic diffraction around the listener's head:
/// - Ipsilateral (near) ear passes full bandwidth (`18 kHz`).
/// - Contralateral (far) ear smoothly rolls off highs down to `2.4 kHz` at ±90° azimuth.
/// - Rear sources receive subtle pinna high-frequency softening (`~7.5 kHz` directly behind).
///
/// Filter coefficients (`l_alpha`, `r_alpha`) are updated once per frame (zero trig per sample),
/// keeping inner-loop cost to 2 multiplies + 2 adds per sample per ear.
#[derive(Copy, Clone, Debug)]
pub struct HeadShadowFilter {
    l_state: f32,
    r_state: f32,
    l_alpha: f32,
    r_alpha: f32,
    l_cutoff_hz: f32,
    r_cutoff_hz: f32,
}

impl Default for HeadShadowFilter {
    fn default() -> Self {
        Self {
            l_state: 0.0,
            r_state: 0.0,
            l_alpha: 1.0,
            r_alpha: 1.0,
            l_cutoff_hz: HEAD_SHADOW_OPEN_HZ,
            r_cutoff_hz: HEAD_SHADOW_OPEN_HZ,
        }
    }
}

impl HeadShadowFilter {
    /// Computes 1-pole exponential smoothing coefficient `alpha = 1 - exp(-2 * pi * fc / sr)`.
    #[inline]
    fn cutoff_to_alpha(sample_rate_hz: f32, cutoff_hz: f32) -> f32 {
        let sr = sample_rate_hz.max(8_000.0);
        let fc = cutoff_hz.clamp(200.0, sr * 0.45);
        (1.0 - (-2.0 * PI * fc / sr).exp()).clamp(0.01, 1.0)
    }

    /// Updates left/right head-shadow cutoffs from azimuth pan (`-1.0` left .. `+1.0` right)
    /// and forward dot product (`-1.0` behind .. `+1.0` in front).
    #[inline]
    pub fn update_from_direction(&mut self, sample_rate_hz: f32, azimuth_pan: f32, front_dot: f32) {
        let pan = if azimuth_pan.is_finite() {
            azimuth_pan.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let rear = if front_dot.is_finite() && front_dot < 0.0 {
            (-front_dot).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let open_hz = HEAD_SHADOW_OPEN_HZ.min(sample_rate_hz.max(8_000.0) * 0.45);
        let shadow_hz = HEAD_SHADOW_SHADOWED_HZ.min(open_hz);
        // Rear pinna softening lowers the open ceiling smoothly toward 7.5 kHz directly behind.
        let rear_ceiling_hz = open_hz * (7_500.0 / HEAD_SHADOW_OPEN_HZ).powf(rear);

        let ratio = shadow_hz / open_hz;
        // Source on right (pan > 0) shadows left ear; source on left (pan < 0) shadows right ear.
        let l_shadow = pan.max(0.0);
        let r_shadow = (-pan).max(0.0);
        self.l_cutoff_hz = (open_hz * ratio.powf(l_shadow)).min(rear_ceiling_hz);
        self.r_cutoff_hz = (open_hz * ratio.powf(r_shadow)).min(rear_ceiling_hz);
        self.l_alpha = Self::cutoff_to_alpha(sample_rate_hz, self.l_cutoff_hz);
        self.r_alpha = Self::cutoff_to_alpha(sample_rate_hz, self.r_cutoff_hz);
    }

    /// Returns the current left/right ear head-shadow low-pass cutoff frequencies in Hz.
    pub fn cutoffs_hz(&self) -> (f32, f32) {
        (self.l_cutoff_hz, self.r_cutoff_hz)
    }

    /// Filters a stereo ear pair `(left, right)` in-place with zero allocations.
    #[inline(always)]
    pub fn process_stereo(&mut self, left: f32, right: f32) -> (f32, f32) {
        let l = sanitize_f32(self.l_state + self.l_alpha * (sanitize_f32(left) - self.l_state));
        let r = sanitize_f32(self.r_state + self.r_alpha * (sanitize_f32(right) - self.r_state));
        self.l_state = l;
        self.r_state = r;
        (l, r)
    }

    /// Resets filter memory.
    #[inline]
    pub fn reset(&mut self) {
        self.l_state = 0.0;
        self.r_state = 0.0;
    }
}

/// Zero-allocation, stack-allocatable 3D stereo acoustic spatializer for a single speaker.
///
/// Combines:
/// - **ITD** (Interaural Time Difference ring buffer, ±0.65 ms = ±31 samples at 48 kHz)
/// - **ILD** (constant-power stereo panning + contralateral head-shadow level drop)
/// - **Head-shadow 1-pole low-pass filter** per ear (updated once per 20 ms frame)
/// - Smooth inverse-distance attenuation driven by listener position/forward/right vs speaker position.
///
/// Designed for `< 0.05 ms` (50 µs) per 20 ms 48 kHz mono→stereo Opus frame with zero heap allocations.
#[derive(Copy, Clone, Debug)]
pub struct SpeakerSpatializer3D {
    sample_rate_hz: f32,
    itd: ItdDelayLine,
    head_shadow: HeadShadowFilter,
}

impl Default for SpeakerSpatializer3D {
    fn default() -> Self {
        Self::new(DSP_DEFAULT_SAMPLE_RATE_HZ)
    }
}

impl SpeakerSpatializer3D {
    /// Creates a new zero-allocation 3D speaker spatializer at `sample_rate_hz`.
    pub fn new(sample_rate_hz: f32) -> Self {
        let sr = if sample_rate_hz.is_finite() {
            sample_rate_hz.clamp(8_000.0, 192_000.0)
        } else {
            DSP_DEFAULT_SAMPLE_RATE_HZ
        };
        Self {
            sample_rate_hz: sr,
            itd: ItdDelayLine::default(),
            head_shadow: HeadShadowFilter::default(),
        }
    }

    /// Returns the current left/right ear head-shadow low-pass cutoffs in Hz.
    pub fn head_shadow_cutoffs_hz(&self) -> (f32, f32) {
        self.head_shadow.cutoffs_hz()
    }

    /// Computes 3D spatialization parameters (distance gain, ILD left/right gains, ITD ear delays,
    /// azimuth pan, elevation, and forward dot) for `speaker_pos` relative to `listener`.
    pub fn compute_params(
        &self,
        listener: impl Into<CameraListenerPose>,
        speaker_pos: [f32; 3],
        max_distance_m: f32,
    ) -> (SpatialHrtfParams, f32) {
        compute_spatial_hrtf_params(self.sample_rate_hz, listener.into(), speaker_pos, max_distance_m)
    }

    /// Accumulates one mono `f32` frame into an interleaved stereo `f32` buffer `[L0, R0, ...]`
    /// with ITD ring buffer + ILD gains + per-ear head-shadow LPF and zero heap allocations.
    #[inline]
    pub fn process_frame_stereo(
        &mut self,
        listener: impl Into<CameraListenerPose>,
        speaker_pos: [f32; 3],
        range: VoiceRange,
        gain_scale: f32,
        mono_in: &[f32],
        stereo_accum: &mut [f32],
    ) -> SpatialHrtfParams {
        self.process_frame_stereo_scaled(
            listener,
            speaker_pos,
            range.max_distance_m(),
            gain_scale,
            mono_in,
            stereo_accum,
        )
    }

    /// Same as [`Self::process_frame_stereo`] with an explicit maximum distance in meters
    /// (e.g., extended megaphone range).
    pub fn process_frame_stereo_scaled(
        &mut self,
        listener: impl Into<CameraListenerPose>,
        speaker_pos: [f32; 3],
        max_distance_m: f32,
        gain_scale: f32,
        mono_in: &[f32],
        stereo_accum: &mut [f32],
    ) -> SpatialHrtfParams {
        let scale = if gain_scale.is_finite() {
            gain_scale.clamp(0.0, MAX_PLAYER_VOLUME_GAIN * 2.0)
        } else {
            0.0
        };
        let (params, front_dot) = self.compute_params(listener, speaker_pos, max_distance_m);
        if scale <= 0.0 || (params.left_gain <= 0.0 && params.right_gain <= 0.0) {
            return params;
        }
        self.head_shadow
            .update_from_direction(self.sample_rate_hz, params.azimuth_pan, front_dot);

        let lg = params.left_gain * scale;
        let rg = params.right_gain * scale;
        let ld = params.left_delay_samples.min(ITD_MASK);
        let rd = params.right_delay_samples.min(ITD_MASK);
        let l_alpha = self.head_shadow.l_alpha;
        let r_alpha = self.head_shadow.r_alpha;
        let mut l_state = self.head_shadow.l_state;
        let mut r_state = self.head_shadow.r_state;
        let mut w = self.itd.write_idx & ITD_MASK;

        let frames = mono_in.len().min(stereo_accum.len() / 2);
        let src = &mono_in[..frames];
        let dst = &mut stereo_accum[..frames * 2];

        for i in 0..frames {
            let s = sanitize_f32(src[i]);
            self.itd.buf[w] = s;
            let l_raw = self.itd.buf[w.wrapping_sub(ld) & ITD_MASK];
            let r_raw = self.itd.buf[w.wrapping_sub(rd) & ITD_MASK];
            w = (w + 1) & ITD_MASK;

            l_state += l_alpha * (l_raw - l_state);
            r_state += r_alpha * (r_raw - r_state);

            let o = i * 2;
            dst[o] += l_state * lg;
            dst[o + 1] += r_state * rg;
        }

        self.itd.write_idx = w;
        self.head_shadow.l_state = sanitize_f32(l_state);
        self.head_shadow.r_state = sanitize_f32(r_state);
        params
    }

    /// Resets ITD ring buffer and head-shadow filter state.
    pub fn reset(&mut self) {
        self.itd.reset();
        self.head_shadow.reset();
    }
}

/// Scriptable acoustic routing mode for voice playback (`L2a`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum VoiceAcousticMode {
    /// Standard 3D proximity voice (ITD + ILD + head-shadow LPF + inverse-distance rolloff).
    #[default]
    Proximity3D,
    /// Tactical radio channel (300–3400 Hz bandpass + soft-clipping compression + PTT squelch chirp).
    Radio,
    /// Scriptable megaphone / PA modifier (extended 3D spatial range + horn bandpass coloration).
    Megaphone,
    /// Scriptable intercom / interior broadcast zone (bounded PA coloration, centered mix).
    Intercom,
}

/// Scriptable voice zone / megaphone acoustic modifier (`L2a`).
///
/// NOTE: Blocked-speaker suppression (`F06`) is strictly enforced BEFORE any modifier is applied,
/// across ALL [`VoiceAcousticMode`] variants including [`VoiceAcousticMode::Radio`],
/// [`VoiceAcousticMode::Megaphone`], and [`VoiceAcousticMode::Intercom`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VoiceZoneModifier {
    pub mode: VoiceAcousticMode,
    /// Distance multiplier for 3D modes (`Proximity3D` / `Megaphone`), clamped to `0.1..=10.0`.
    pub range_multiplier: f32,
    /// Output gain multiplier applied after mode DSP, clamped to `0.0..=2.0`.
    pub gain_multiplier: f32,
    /// Optional acoustic occlusion override (`0.0..=1.0`); `None` uses caller occlusion.
    pub occlusion_override: Option<f32>,
    /// Scriptable zone identifier (`0` = default / global).
    pub zone_id: u32,
}

impl Default for VoiceZoneModifier {
    fn default() -> Self {
        Self::proximity()
    }
}

impl VoiceZoneModifier {
    /// Standard 3D proximity voice modifier (`1.0x` range, `1.0x` gain).
    pub const fn proximity() -> Self {
        Self {
            mode: VoiceAcousticMode::Proximity3D,
            range_multiplier: 1.0,
            gain_multiplier: 1.0,
            occlusion_override: None,
            zone_id: 0,
        }
    }

    /// Tactical radio channel modifier.
    pub const fn radio() -> Self {
        Self {
            mode: VoiceAcousticMode::Radio,
            range_multiplier: 1.0,
            gain_multiplier: 0.85,
            occlusion_override: Some(0.0),
            zone_id: 0,
        }
    }

    /// Megaphone / PA modifier with extended spatial projection (`range_multiplier` clamped `1.0..=10.0`).
    pub fn megaphone(range_multiplier: f32) -> Self {
        let rm = if range_multiplier.is_finite() {
            range_multiplier.clamp(1.0, 10.0)
        } else {
            3.5
        };
        Self {
            mode: VoiceAcousticMode::Megaphone,
            range_multiplier: rm,
            gain_multiplier: 1.25,
            occlusion_override: None,
            zone_id: 0,
        }
    }

    /// Scriptable interior / building intercom modifier bound to `zone_id`.
    pub const fn intercom(zone_id: u32) -> Self {
        Self {
            mode: VoiceAcousticMode::Intercom,
            range_multiplier: 1.0,
            gain_multiplier: 0.9,
            occlusion_override: Some(0.0),
            zone_id,
        }
    }

    #[inline]
    fn clamped_range_multiplier(&self) -> f32 {
        if self.range_multiplier.is_finite() {
            self.range_multiplier.clamp(0.1, 10.0)
        } else {
            1.0
        }
    }

    #[inline]
    pub(crate) fn clamped_gain_multiplier(&self) -> f32 {
        if self.gain_multiplier.is_finite() {
            self.gain_multiplier.clamp(0.0, MAX_PLAYER_VOLUME_GAIN)
        } else {
            1.0
        }
    }
}

/// Lightweight zero-allocation horn/PA coloration filter used for Megaphone & Intercom modes.
#[derive(Copy, Clone, Debug)]
struct PaColorationFilter {
    hpf: Biquad,
    lpf: Biquad,
    drive: f32,
}

impl PaColorationFilter {
    fn new(sample_rate_hz: f32, hpf_hz: f32, lpf_hz: f32, drive: f32) -> Self {
        let mut hpf = Biquad::default();
        hpf.set_highpass(sample_rate_hz, hpf_hz);
        let mut lpf = Biquad::default();
        lpf.set_lowpass(sample_rate_hz, lpf_hz);
        Self { hpf, lpf, drive }
    }

    #[inline(always)]
    fn process(&mut self, x: f32) -> f32 {
        let bp = self.lpf.process(self.hpf.process(sanitize_f32(x)));
        (bp * self.drive).tanh().clamp(-1.0, 1.0)
    }
}

/// Shared pure-math 3D HRTF parameter computation returning `(params, front_dot)`.
#[inline]
fn compute_spatial_hrtf_params(
    sample_rate_hz: f32,
    pose: CameraListenerPose,
    speaker_pos: [f32; 3],
    max_dist: f32,
) -> (SpatialHrtfParams, f32) {
    let dx = speaker_pos[0] - pose.pos[0];
    let dy = speaker_pos[1] - pose.pos[1];
    let dz = speaker_pos[2] - pose.pos[2];
    let dist_sq = dx * dx + dy * dy + dz * dz;

    if !dist_sq.is_finite()
        || !max_dist.is_finite()
        || max_dist <= 0.0
        || dist_sq >= max_dist * max_dist
    {
        return (
            SpatialHrtfParams {
                distance_m: if dist_sq.is_finite() {
                    dist_sq.sqrt()
                } else {
                    f32::INFINITY
                },
                ..SpatialHrtfParams::default()
            },
            1.0,
        );
    }

    let dist = dist_sq.sqrt();
    let ref_dist = (max_dist * 0.15).max(0.75);
    let dist_gain = inverse_distance_gain(dist, ref_dist, max_dist);
    if dist_gain <= 0.0 {
        return (
            SpatialHrtfParams {
                distance_m: dist,
                ..SpatialHrtfParams::default()
            },
            1.0,
        );
    }

    let (pan, front_dot, elev) = if dist > 1e-3 {
        let inv = 1.0 / dist;
        let dir = [dx * inv, dy * inv, dz * inv];
        (
            dot3(dir, pose.right).clamp(-1.0, 1.0),
            dot3(dir, pose.forward).clamp(-1.0, 1.0),
            dot3(dir, pose.up).clamp(-1.0, 1.0),
        )
    } else {
        (0.0, 1.0, 0.0)
    };

    // Natural binaural constant-power panning (preserves ~-20 dB contralateral signal at ±90° so
    // the far ear still carries the 0.65 ms ITD + head-shadow LPF cue on headphones) + rear/elevation cues.
    let angle = (pan * 0.85 + 1.0) * 0.25 * PI;
    let (sin_a, cos_a) = angle.sin_cos();

    // Subtle rear pinna shadow (up to ~15% attenuation directly behind listener)
    let rear_factor = if front_dot < 0.0 {
        1.0 + 0.15 * front_dot
    } else {
        1.0
    };
    // Subtle vertical elevation cue (slightly softer directly overhead/underfoot)
    let elev_factor = 1.0 - 0.08 * elev.abs();
    let base_gain = dist_gain * rear_factor * elev_factor;

    // Subtle head-shadow ILD enhancement on the contralateral ear (up to ~20% extra drop)
    let ild_l = if pan > 0.0 { 1.0 - 0.20 * pan } else { 1.0 };
    let ild_r = if pan < 0.0 { 1.0 + 0.20 * pan } else { 1.0 };

    // ITD: human interaural radius ~0.0875 m, speed of sound 343 m/s -> ±0.65 ms (±31 samples @ 48 kHz).
    let max_itd_samples = (MAX_ITD_SECONDS * sample_rate_hz).min((MAX_ITD_DELAY_SAMPLES - 1) as f32);
    let itd_samples = (pan.abs() * max_itd_samples).round() as usize;
    let (left_delay_samples, right_delay_samples) = if pan > 0.0 {
        // Source on right -> left ear receives delayed wavefront.
        (itd_samples, 0)
    } else if pan < 0.0 {
        // Source on left -> right ear receives delayed wavefront.
        (0, itd_samples)
    } else {
        (0, 0)
    };

    (
        SpatialHrtfParams {
            distance_m: dist,
            distance_gain: dist_gain,
            left_gain: base_gain * cos_a * ild_l,
            right_gain: base_gain * sin_a * ild_r,
            left_delay_samples,
            right_delay_samples,
            azimuth_pan: pan,
            elevation: elev,
        },
        front_dot,
    )
}

/// Per-player voice override (mute flag + volume multiplier in `0.0..=2.0`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PlayerVoiceOverride {
    pub muted: bool,
    pub volume: f32,
}

impl Default for PlayerVoiceOverride {
    fn default() -> Self {
        Self {
            muted: false,
            volume: 1.0,
        }
    }
}

/// Voice v2/v3 3D spatializer & stereo HRTF mixer with inverse-distance rolloff, ITD/ILD +
/// per-ear head-shadow low-pass filtering from live 3D camera pose (`pos`, `forward`, `right`, `up`),
/// per-player mute/volume overrides (`0.0..=2.0`), scriptable voice zone / megaphone modifiers,
/// and strict `F06` blocklist enforcement across ALL acoustic modes.
#[derive(Clone, Debug)]
pub struct SpatialVoiceMixer {
    sample_rate_hz: f32,
    overrides: HashMap<PlayerId, PlayerVoiceOverride>,
    blocked_speakers: HashSet<PlayerId>,
    itd_lines: HashMap<PlayerId, ItdDelayLine>,
    head_shadows: HashMap<PlayerId, HeadShadowFilter>,
    occlusion_filters: HashMap<PlayerId, AcousticOcclusionFilter>,
    pa_filters: HashMap<PlayerId, (VoiceAcousticMode, PaColorationFilter)>,
}

impl Default for SpatialVoiceMixer {
    fn default() -> Self {
        Self::new(DSP_DEFAULT_SAMPLE_RATE_HZ)
    }
}

impl SpatialVoiceMixer {
    /// Creates a new [`SpatialVoiceMixer`] configured for `sample_rate_hz`.
    pub fn new(sample_rate_hz: f32) -> Self {
        let sr = if sample_rate_hz.is_finite() {
            sample_rate_hz.clamp(8_000.0, 192_000.0)
        } else {
            DSP_DEFAULT_SAMPLE_RATE_HZ
        };
        Self {
            sample_rate_hz: sr,
            overrides: HashMap::new(),
            blocked_speakers: HashSet::new(),
            itd_lines: HashMap::new(),
            head_shadows: HashMap::new(),
            occlusion_filters: HashMap::new(),
            pa_filters: HashMap::new(),
        }
    }

    /// Sets per-player volume gain override, clamped to `0.0..=2.0`.
    pub fn set_player_volume(&mut self, player_id: PlayerId, gain: f32) {
        let clamped = if gain.is_finite() {
            gain.clamp(0.0, MAX_PLAYER_VOLUME_GAIN)
        } else {
            1.0
        };
        self.overrides.entry(player_id).or_default().volume = clamped;
    }

    /// Sets per-player mute override.
    pub fn set_player_muted(&mut self, player_id: PlayerId, muted: bool) {
        self.overrides.entry(player_id).or_default().muted = muted;
    }

    /// Adds or removes `player_id` from the hard `F06` blocked-speaker list.
    ///
    /// Blocked speakers are 100% suppressed across ALL acoustic modes (`Proximity3D`, `Radio`,
    /// `Megaphone`, `Intercom`) regardless of volume/mute settings.
    pub fn set_player_blocked(&mut self, player_id: PlayerId, blocked: bool) {
        if blocked {
            self.blocked_speakers.insert(player_id);
        } else {
            self.blocked_speakers.remove(&player_id);
        }
    }

    /// Returns `true` if `player_id` is on the `F06` blocked-speaker list.
    pub fn is_player_blocked(&self, player_id: PlayerId) -> bool {
        self.blocked_speakers.contains(&player_id)
    }

    /// Clears all entries from the `F06` blocked-speaker list.
    pub fn clear_blocked_speakers(&mut self) {
        self.blocked_speakers.clear();
    }

    /// Returns the effective multiplier for `player_id` (`0.0` if blocked or muted, else `0.0..=2.0`).
    pub fn player_effective_gain(&self, player_id: PlayerId) -> f32 {
        if self.blocked_speakers.contains(&player_id) {
            return 0.0;
        }
        match self.overrides.get(&player_id) {
            Some(ov) if ov.muted => 0.0,
            Some(ov) => ov.volume.clamp(0.0, MAX_PLAYER_VOLUME_GAIN),
            None => 1.0,
        }
    }

    /// Number of speakers with live ITD/occlusion filter state.
    #[cfg(test)]
    pub(crate) fn tracked_speakers(&self) -> usize {
        self.itd_lines
            .len()
            .max(self.occlusion_filters.len())
            .max(self.head_shadows.len())
    }

    /// Clears all per-player overrides, `F06` blocklist entries, and transient DSP filter state
    /// (called on disconnect / server switch so stale state never leaks across `PlayerId` reuse).
    pub fn reset_all_players(&mut self) {
        self.overrides.clear();
        self.blocked_speakers.clear();
        self.itd_lines.clear();
        self.head_shadows.clear();
        self.occlusion_filters.clear();
        self.pa_filters.clear();
    }

    /// Release preferences on a real disconnect, never on idle decoder eviction.
    pub(crate) fn clear_player_override(&mut self, player_id: PlayerId) {
        self.overrides.remove(&player_id);
    }

    /// Release transient spatial processing state.
    pub fn remove_player(&mut self, player_id: PlayerId) {
        self.itd_lines.remove(&player_id);
        self.head_shadows.remove(&player_id);
        self.occlusion_filters.remove(&player_id);
        self.pa_filters.remove(&player_id);
    }

    /// Computes 3D inverse-distance rolloff and directional stereo/HRTF panning (left/right ILD
    /// gains + subtle ITD ear delays) from a live camera pose (`pos`, `forward`, `right`, `up`).
    pub fn compute_hrtf_params(
        &self,
        listener: impl Into<CameraListenerPose>,
        speaker_pos: [f32; 3],
        range: VoiceRange,
    ) -> SpatialHrtfParams {
        compute_spatial_hrtf_params(
            self.sample_rate_hz,
            listener.into(),
            speaker_pos,
            range.max_distance_m(),
        )
        .0
    }

    /// Mixes a mono normalized `f32` speaker buffer into an interleaved stereo `f32` bus
    /// (`[L0, R0, L1, R1, ...]`), applying acoustic occlusion (`0.0..=1.0`), per-player
    /// block/mute/volume override (`0.0..=2.0`), 3D inverse-distance rolloff, ITD/ILD panning,
    /// and per-ear 1-pole head-shadow low-pass filtering.
    #[allow(clippy::too_many_arguments)]
    pub fn mix_speaker_f32(
        &mut self,
        player_id: PlayerId,
        listener: impl Into<CameraListenerPose>,
        speaker_pos: [f32; 3],
        range: VoiceRange,
        occlusion: f32,
        mono_in: &[f32],
        stereo_accum: &mut [f32],
    ) -> SpatialHrtfParams {
        let player_gain = self.player_effective_gain(player_id);
        if player_gain <= 0.0 {
            return SpatialHrtfParams::default();
        }
        let pose: CameraListenerPose = listener.into();
        let (params, front_dot) = compute_spatial_hrtf_params(
            self.sample_rate_hz,
            pose,
            speaker_pos,
            range.max_distance_m(),
        );
        if params.left_gain <= 0.0 && params.right_gain <= 0.0 {
            return params;
        }

        let sr = self.sample_rate_hz;
        let occ_filter = self
            .occlusion_filters
            .entry(player_id)
            .or_insert_with(|| AcousticOcclusionFilter::new(sr));
        occ_filter.set_occlusion(occlusion);

        let head_shadow = self.head_shadows.entry(player_id).or_default();
        head_shadow.update_from_direction(sr, params.azimuth_pan, front_dot);

        let delay = self.itd_lines.entry(player_id).or_default();
        let lg = params.left_gain * player_gain;
        let rg = params.right_gain * player_gain;
        let ld = params.left_delay_samples;
        let rd = params.right_delay_samples;

        for (&sample, dst) in mono_in.iter().zip(stereo_accum.chunks_exact_mut(2)) {
            let filtered = occ_filter.process_sample(sample);
            let (l_sig, r_sig) = delay.push_and_read(filtered, ld, rd);
            let (l_shad, r_shad) = head_shadow.process_stereo(l_sig, r_sig);
            dst[0] = sanitize_f32(dst[0] + l_shad * lg);
            dst[1] = sanitize_f32(dst[1] + r_shad * rg);
        }

        params
    }

    /// Mixes a mono normalized `f32` speaker frame according to a scriptable [`VoiceZoneModifier`]
    /// (`Proximity3D`, `Radio`, `Megaphone`, or `Intercom`), strictly enforcing the `F06`
    /// blocked-speaker list across **all** modes.
    #[allow(clippy::too_many_arguments)]
    pub fn mix_speaker_with_mode_f32(
        &mut self,
        player_id: PlayerId,
        listener: impl Into<CameraListenerPose>,
        speaker_pos: [f32; 3],
        range: VoiceRange,
        occlusion: f32,
        modifier: VoiceZoneModifier,
        radio_dsp: &mut RadioDspProcessor,
        mono_in: &[f32],
        stereo_accum: &mut [f32],
    ) -> SpatialHrtfParams {
        // Hard F06 safety gate: blocked or muted speakers emit ZERO samples in EVERY mode
        // (including Radio, Megaphone, and Intercom) and never advance radio squelch state.
        let player_gain = self.player_effective_gain(player_id);
        let mod_gain = modifier.clamped_gain_multiplier();
        let total_gain = player_gain * mod_gain;
        if total_gain <= 0.0 {
            return SpatialHrtfParams::default();
        }

        let effective_occ = modifier.occlusion_override.unwrap_or(occlusion);
        let sr = self.sample_rate_hz;

        match modifier.mode {
            VoiceAcousticMode::Proximity3D => {
                let pose: CameraListenerPose = listener.into();
                let max_dist = range.max_distance_m() * modifier.clamped_range_multiplier();
                let (params, front_dot) =
                    compute_spatial_hrtf_params(sr, pose, speaker_pos, max_dist);
                if params.left_gain <= 0.0 && params.right_gain <= 0.0 {
                    return params;
                }
                let occ_filter = self
                    .occlusion_filters
                    .entry(player_id)
                    .or_insert_with(|| AcousticOcclusionFilter::new(sr));
                occ_filter.set_occlusion(effective_occ);

                let head_shadow = self.head_shadows.entry(player_id).or_default();
                head_shadow.update_from_direction(sr, params.azimuth_pan, front_dot);

                let delay = self.itd_lines.entry(player_id).or_default();
                let lg = params.left_gain * total_gain;
                let rg = params.right_gain * total_gain;
                let ld = params.left_delay_samples;
                let rd = params.right_delay_samples;

                for (&sample, dst) in mono_in.iter().zip(stereo_accum.chunks_exact_mut(2)) {
                    let filtered = occ_filter.process_sample(sample);
                    let (l_sig, r_sig) = delay.push_and_read(filtered, ld, rd);
                    let (l_shad, r_shad) = head_shadow.process_stereo(l_sig, r_sig);
                    dst[0] = sanitize_f32(dst[0] + l_shad * lg);
                    dst[1] = sanitize_f32(dst[1] + r_shad * rg);
                }
                params
            }
            VoiceAcousticMode::Radio => {
                let g = total_gain;
                for (&sample, dst) in mono_in.iter().zip(stereo_accum.chunks_exact_mut(2)) {
                    let s = radio_dsp.process_sample(sample) * g;
                    dst[0] = sanitize_f32(dst[0] + s);
                    dst[1] = sanitize_f32(dst[1] + s);
                }
                SpatialHrtfParams {
                    distance_m: 0.0,
                    distance_gain: 1.0,
                    left_gain: g,
                    right_gain: g,
                    ..SpatialHrtfParams::default()
                }
            }
            VoiceAcousticMode::Megaphone => {
                let pose: CameraListenerPose = listener.into();
                let max_dist = range.max_distance_m() * modifier.clamped_range_multiplier().max(1.0);
                let (params, front_dot) =
                    compute_spatial_hrtf_params(sr, pose, speaker_pos, max_dist);
                if params.left_gain <= 0.0 && params.right_gain <= 0.0 {
                    return params;
                }
                let pa = match self.pa_filters.get_mut(&player_id) {
                    Some((mode, filter)) if *mode == VoiceAcousticMode::Megaphone => filter,
                    _ => {
                        self.pa_filters.insert(
                            player_id,
                            (
                                VoiceAcousticMode::Megaphone,
                                PaColorationFilter::new(sr, 450.0, 4_200.0, 1.55),
                            ),
                        );
                        &mut self.pa_filters.get_mut(&player_id).unwrap().1
                    }
                };
                let occ_filter = self
                    .occlusion_filters
                    .entry(player_id)
                    .or_insert_with(|| AcousticOcclusionFilter::new(sr));
                occ_filter.set_occlusion(effective_occ);

                let head_shadow = self.head_shadows.entry(player_id).or_default();
                head_shadow.update_from_direction(sr, params.azimuth_pan, front_dot);

                let delay = self.itd_lines.entry(player_id).or_default();
                let lg = params.left_gain * total_gain;
                let rg = params.right_gain * total_gain;
                let ld = params.left_delay_samples;
                let rd = params.right_delay_samples;

                for (&sample, dst) in mono_in.iter().zip(stereo_accum.chunks_exact_mut(2)) {
                    let horn = pa.process(sample);
                    let filtered = occ_filter.process_sample(horn);
                    let (l_sig, r_sig) = delay.push_and_read(filtered, ld, rd);
                    let (l_shad, r_shad) = head_shadow.process_stereo(l_sig, r_sig);
                    dst[0] = sanitize_f32(dst[0] + l_shad * lg);
                    dst[1] = sanitize_f32(dst[1] + r_shad * rg);
                }
                params
            }
            VoiceAcousticMode::Intercom => {
                let pa = match self.pa_filters.get_mut(&player_id) {
                    Some((mode, filter)) if *mode == VoiceAcousticMode::Intercom => filter,
                    _ => {
                        self.pa_filters.insert(
                            player_id,
                            (
                                VoiceAcousticMode::Intercom,
                                PaColorationFilter::new(sr, 250.0, 4_500.0, 1.25),
                            ),
                        );
                        &mut self.pa_filters.get_mut(&player_id).unwrap().1
                    }
                };
                let g = total_gain * FRAC_1_SQRT_2;
                for (&sample, dst) in mono_in.iter().zip(stereo_accum.chunks_exact_mut(2)) {
                    let s = pa.process(sample) * g;
                    dst[0] = sanitize_f32(dst[0] + s);
                    dst[1] = sanitize_f32(dst[1] + s);
                }
                SpatialHrtfParams {
                    distance_m: 0.0,
                    distance_gain: 1.0,
                    left_gain: g,
                    right_gain: g,
                    ..SpatialHrtfParams::default()
                }
            }
        }
    }

    /// Clamps a summed stereo `f32` bus cleanly into `[-1.0, 1.0]` with zero NaN/clipping overflow.
    pub fn finalize_stereo_bus_f32(stereo_bus: &mut [f32]) {
        for s in stereo_bus.iter_mut() {
            *s = sanitize_f32(*s).clamp(-1.0, 1.0);
        }
    }

    /// Mixes a mono normalized `f32` speaker frame with `L2b` vehicle cabin & interior acoustic
    /// occlusion ([`CabinAcousticState`]), combining cabin/interior muffling and attenuation dB
    /// with any explicit `occlusion` and scriptable [`VoiceZoneModifier`] while strictly enforcing
    /// the `F06` blocklist across **all** modes and cabin/interior states.
    #[allow(clippy::too_many_arguments)]
    pub fn mix_speaker_with_cabin_f32(
        &mut self,
        player_id: PlayerId,
        listener: impl Into<CameraListenerPose>,
        speaker_pos: [f32; 3],
        range: VoiceRange,
        occlusion: f32,
        cabin: CabinAcousticState,
        modifier: VoiceZoneModifier,
        radio_dsp: &mut RadioDspProcessor,
        mono_in: &[f32],
        stereo_accum: &mut [f32],
    ) -> (SpatialHrtfParams, CabinAcousticResponse) {
        // Hard F06 blocklist gate runs BEFORE any cabin/interior/radio evaluation.
        if self.player_effective_gain(player_id) <= 0.0 {
            return (SpatialHrtfParams::default(), CabinAcousticResponse::clear());
        }

        let resp = match modifier.mode {
            // RF radio & intercom bypass physical glass/wall muffling (still strictly F06-gated).
            VoiceAcousticMode::Radio | VoiceAcousticMode::Intercom => CabinAcousticResponse::clear(),
            VoiceAcousticMode::Proximity3D | VoiceAcousticMode::Megaphone => cabin.evaluate(),
        };

        let combined_occ = if occlusion.is_finite() {
            occlusion.clamp(0.0, 1.0).max(resp.occlusion)
        } else {
            resp.occlusion
        };
        let mut adjusted_mod = modifier;
        adjusted_mod.gain_multiplier = modifier.clamped_gain_multiplier() * resp.linear_gain;
        if adjusted_mod.occlusion_override.is_none() {
            adjusted_mod.occlusion_override = Some(combined_occ);
        }

        let params = self.mix_speaker_with_mode_f32(
            player_id,
            listener,
            speaker_pos,
            range,
            combined_occ,
            adjusted_mod,
            radio_dsp,
            mono_in,
            stereo_accum,
        );
        (params, resp)
    }
}

/// Alias for [`SpatialVoiceMixer`] exposing the full V3.0/V3.1 3D spatial, radio, zone, and `L2b`
/// cabin/interior acoustic pipeline.
pub type SpatialVoiceProcessor = SpatialVoiceMixer;

// -----------------------------------------------------------------------------
// L2b Vehicle Cabin & Interior Acoustic Occlusion (Pure Zero-Alloc DSP)
// -----------------------------------------------------------------------------

/// Pure-DSP vehicle cabin & building interior state for `L2b` acoustic occlusion.
///
/// Captures whether listener and speaker share a vehicle, whether each vehicle has open doors
/// or smashed/rolled-down windows, and whether listener and speaker occupy different interior IDs.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct CabinAcousticState {
    /// Active vehicle entity/network ID occupied by the listener (`None` = on foot).
    pub listener_vehicle_id: Option<u32>,
    /// Active vehicle entity/network ID occupied by the speaker (`None` = on foot).
    pub speaker_vehicle_id: Option<u32>,
    /// Bitmask of open/broken doors (`bits 0..6`) on the listener's vehicle.
    pub listener_door_open_mask: u8,
    /// Bitmask of smashed/rolled-down windows (`bits 0..8`) on the listener's vehicle.
    pub listener_window_broken_mask: u8,
    /// Bitmask of open/broken doors (`bits 0..6`) on the speaker's vehicle.
    pub speaker_door_open_mask: u8,
    /// Bitmask of smashed/rolled-down windows (`bits 0..8`) on the speaker's vehicle.
    pub speaker_window_broken_mask: u8,
    /// Listener's interior room/building ID (`0` = exterior / outdoors).
    pub listener_interior_id: u32,
    /// Speaker's interior room/building ID (`0` = exterior / outdoors).
    pub speaker_interior_id: u32,
    /// `true` when the listener's vehicle has an open cabin (convertible top down / bike / boat).
    pub listener_vehicle_open_top: bool,
    /// `true` when the speaker's vehicle has an open cabin (convertible top down / bike / boat).
    pub speaker_vehicle_open_top: bool,
}

/// Evaluated pure-DSP acoustic response returned by [`CabinAcousticState::evaluate`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CabinAcousticResponse {
    /// Normalized occlusion factor (`0.0` = open air 18 kHz, `1.0` = fully occluded 900 Hz).
    pub occlusion: f32,
    /// Target Butterworth low-pass cutoff frequency in Hz.
    pub cutoff_hz: f32,
    /// Broadband barrier attenuation in dB (`<= 0.0`).
    pub attenuation_db: f32,
    /// Linear broadband gain multiplier (`10^(attenuation_db / 20)` clamped to `0.0..=1.0`).
    pub linear_gain: f32,
}

impl CabinAcousticResponse {
    /// Clear open-air / shared-cabin response (`0.0` occlusion, `0.0 dB`, `18 kHz`).
    #[inline]
    pub const fn clear() -> Self {
        Self {
            occlusion: 0.0,
            cutoff_hz: OCCLUSION_OPEN_AIR_HZ,
            attenuation_db: 0.0,
            linear_gain: 1.0,
        }
    }
}

impl Default for CabinAcousticResponse {
    fn default() -> Self {
        Self::clear()
    }
}

impl CabinAcousticState {
    /// Evaluates one enclosed vehicle cabin barrier given its open-door and smashed-window masks.
    #[inline]
    fn cabin_barrier(door_open_mask: u8, window_broken_mask: u8, open_top: bool) -> (f32, f32) {
        if open_top {
            return (0.0, 0.0);
        }
        let apertures = (door_open_mask & 0x3F).count_ones() + window_broken_mask.count_ones();
        match apertures {
            // Fully sealed cabin: heavy low-pass muffling + ~10 dB broadband glass/steel drop.
            0 => (0.85, -10.0),
            // Single rolled-down/smashed window or open door: bright/clear with light cabin color.
            1 => (0.20, -2.0),
            // Multiple open doors/windows: nearly open air.
            _ => (0.08, -0.8),
        }
    }

    /// Evaluates pure-DSP low-pass cutoff and broadband attenuation for this cabin/interior state.
    ///
    /// - Same vehicle (`Some(v) == Some(v)`): crystal-clear cabin voice (`0.0` occlusion, `0 dB`).
    /// - Interior-ID mismatch: wall occlusion (`0.92` occlusion, `-12.0 dB`).
    /// - Crossing one or two enclosed vehicle cabins: muffled when closed (`0.85`, `-10 dB`),
    ///   bright when a window is smashed/rolled down or a door is open (`0.20`, `-2 dB`).
    pub fn evaluate(&self) -> CabinAcousticResponse {
        // 1. Passengers inside the exact same vehicle hear each other clearly.
        if let (Some(lv), Some(sv)) = (self.listener_vehicle_id, self.speaker_vehicle_id)
            && lv == sv
        {
            return CabinAcousticResponse::clear();
        }

        let mut occ = 0.0f32;
        let mut atten_db = 0.0f32;

        // 2. Building / interior wall occlusion whenever interior IDs differ.
        if self.listener_interior_id != self.speaker_interior_id {
            occ += 0.92;
            atten_db -= 12.0;
        }

        // 3. Separate vehicle cabin barriers (listener in car, speaker in car, or two different cars).
        if self.listener_vehicle_id.is_some() {
            let (c_occ, c_db) = Self::cabin_barrier(
                self.listener_door_open_mask,
                self.listener_window_broken_mask,
                self.listener_vehicle_open_top,
            );
            occ += c_occ;
            atten_db += c_db;
        }
        if self.speaker_vehicle_id.is_some() {
            let (c_occ, c_db) = Self::cabin_barrier(
                self.speaker_door_open_mask,
                self.speaker_window_broken_mask,
                self.speaker_vehicle_open_top,
            );
            occ += c_occ;
            atten_db += c_db;
        }

        let occ = occ.clamp(0.0, 1.0);
        let atten_db = atten_db.clamp(-24.0, 0.0);
        let ratio = OCCLUSION_CLOSED_HZ / OCCLUSION_OPEN_AIR_HZ;
        let cutoff_hz = OCCLUSION_OPEN_AIR_HZ * ratio.powf(occ);
        let linear_gain = if atten_db >= 0.0 {
            1.0
        } else {
            10.0f32.powf(atten_db / 20.0).clamp(0.0, 1.0)
        };

        CabinAcousticResponse {
            occlusion: occ,
            cutoff_hz,
            attenuation_db: atten_db,
            linear_gain,
        }
    }
}

// -----------------------------------------------------------------------------
// Radio DSP Processor (300–3400 Hz Bandpass, Squelch Clicks, Static, Priority Ducking)
// -----------------------------------------------------------------------------

/// Input channel descriptor for multi-channel radio priority ducking.
pub struct RadioChannelInput<'a> {
    pub channel_id: u32,
    /// Priority level (higher value ducks lower-priority channels when active).
    pub priority: u8,
    pub samples: &'a [f32],
}

/// Configuration for [`RadioDspProcessor`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RadioDspConfig {
    pub sample_rate_hz: f32,
    /// Static white-noise floor amplitude (`0.0..=0.05`, default `0.004`).
    pub static_noise_floor: f32,
    /// Gain applied to lower-priority channels when a higher-priority channel is active (`0.0..=1.0`).
    pub duck_gain: f32,
    /// RMS threshold above which a radio channel is considered actively transmitting.
    pub active_rms_threshold: f32,
}

impl Default for RadioDspConfig {
    fn default() -> Self {
        Self {
            sample_rate_hz: DSP_DEFAULT_SAMPLE_RATE_HZ,
            static_noise_floor: 0.004,
            duck_gain: 0.22,
            active_rms_threshold: 0.015,
        }
    }
}

/// Walkie-talkie / tactical radio DSP processor:
/// - 300–3400 Hz cascaded 2nd-order Butterworth band-pass filter
/// - Subtle squelch start/end click burst generator
/// - Configurable static noise floor (deterministic PRNG)
/// - Multi-channel priority ducking with smooth envelope
/// - Soft saturation + strict `[-1.0, 1.0]` clamping (0 NaN / 0 clipping)
#[derive(Clone, Debug)]
pub struct RadioDspProcessor {
    sample_rate_hz: f32,
    hpf: Biquad,
    lpf: Biquad,
    static_noise_floor: f32,
    duck_gain: f32,
    active_rms_threshold: f32,
    prng_state: u32,
    squelch_remaining: usize,
    squelch_total: usize,
    squelch_is_open: bool,
    squelch_phase: f32,
    duck_envelope: f32,
    comp_envelope: f32,
    comp_drive: f32,
    comp_attack_coeff: f32,
    comp_release_coeff: f32,
}

impl Default for RadioDspProcessor {
    fn default() -> Self {
        Self::new(RadioDspConfig::default())
    }
}

impl RadioDspProcessor {
    /// Creates a new [`RadioDspProcessor`] with 300–3400 Hz band-pass filtering, subtle
    /// soft-clipping dynamic compression, and PTT squelch chirp generation.
    pub fn new(config: RadioDspConfig) -> Self {
        let sr = if config.sample_rate_hz.is_finite() {
            config.sample_rate_hz.clamp(8_000.0, 192_000.0)
        } else {
            DSP_DEFAULT_SAMPLE_RATE_HZ
        };
        let mut hpf = Biquad::default();
        hpf.set_highpass(sr, RADIO_HPF_HZ);
        let mut lpf = Biquad::default();
        lpf.set_lowpass(sr, RADIO_LPF_HZ);

        Self {
            sample_rate_hz: sr,
            hpf,
            lpf,
            static_noise_floor: if config.static_noise_floor.is_finite() {
                config.static_noise_floor.clamp(0.0, 0.1)
            } else {
                0.004
            },
            duck_gain: if config.duck_gain.is_finite() {
                config.duck_gain.clamp(0.0, 1.0)
            } else {
                0.22
            },
            active_rms_threshold: if config.active_rms_threshold.is_finite() {
                config.active_rms_threshold.clamp(0.001, 0.5)
            } else {
                0.015
            },
            prng_state: 0xA5A5_1337,
            squelch_remaining: 0,
            squelch_total: 0,
            squelch_is_open: true,
            squelch_phase: 0.0,
            duck_envelope: 1.0,
            comp_envelope: 0.0,
            comp_drive: 1.35,
            comp_attack_coeff: 1.0 - (-1.0 / (sr * 0.004).max(1.0)).exp(),
            comp_release_coeff: 1.0 - (-1.0 / (sr * 0.060).max(1.0)).exp(),
        }
    }

    /// Configures the subtle soft-clipping compression drive (`1.0` = neutral, `1.35` = tactical
    /// default, clamped to `1.0..=4.0`).
    pub fn set_compression_drive(&mut self, drive: f32) {
        self.comp_drive = if drive.is_finite() {
            drive.clamp(1.0, 4.0)
        } else {
            1.35
        };
    }

    /// Sets the configurable static noise floor amplitude (`0.0..=0.1`).
    pub fn set_static_noise_floor(&mut self, level: f32) {
        self.static_noise_floor = if level.is_finite() {
            level.clamp(0.0, 0.1)
        } else {
            0.0
        };
    }

    /// Triggers a subtle squelch key-up chirp (~14 ms ascending tactical PTT tone + burst).
    pub fn trigger_squelch_open(&mut self) {
        let n = ((self.sample_rate_hz * 0.014).round() as usize).max(16);
        self.squelch_remaining = n;
        self.squelch_total = n;
        self.squelch_is_open = true;
        self.squelch_phase = 0.0;
    }

    /// Triggers a subtle squelch key-down tail chirp (~22 ms descending roger beep + static tail).
    pub fn trigger_squelch_close(&mut self) {
        let n = ((self.sample_rate_hz * 0.022).round() as usize).max(16);
        self.squelch_remaining = n;
        self.squelch_total = n;
        self.squelch_is_open = false;
        self.squelch_phase = 0.0;
    }

    /// Alias for [`Self::trigger_squelch_open`] (start-of-PTT tactical chirp).
    pub fn trigger_ptt_start_chirp(&mut self) {
        self.trigger_squelch_open();
    }

    /// Alias for [`Self::trigger_squelch_close`] (end-of-PTT tactical roger chirp).
    pub fn trigger_ptt_end_chirp(&mut self) {
        self.trigger_squelch_close();
    }

    /// Returns `true` while a start/end PTT squelch chirp is currently being synthesized.
    pub fn is_squelch_active(&self) -> bool {
        self.squelch_remaining > 0
    }

    #[inline]
    fn next_noise(&mut self) -> f32 {
        // Deterministic xorshift32 -> [-1.0, 1.0]
        let mut x = self.prng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.prng_state = x;
        ((x as i32) as f32) * (1.0 / 2_147_483_648.0)
    }

    #[inline]
    fn next_squelch_sample(&mut self) -> f32 {
        if self.squelch_remaining == 0 || self.squelch_total == 0 {
            return 0.0;
        }
        let elapsed = self.squelch_total - self.squelch_remaining;
        let progress = elapsed as f32 / self.squelch_total as f32;
        self.squelch_remaining -= 1;

        // Smooth Hann-like burst envelope with ascending (start) or descending (end) chirp sweep.
        let env = (PI * progress).sin();
        let freq_hz = if self.squelch_is_open {
            1_650.0 + 450.0 * progress
        } else {
            1_500.0 - 400.0 * progress
        };
        self.squelch_phase += 2.0 * PI * freq_hz / self.sample_rate_hz;
        if self.squelch_phase > 2.0 * PI {
            self.squelch_phase -= 2.0 * PI;
        }
        let tone = self.squelch_phase.sin() * 0.08;
        let burst = self.next_noise() * 0.05;
        (tone + burst) * env
    }

    /// Processes a single mono radio sample through 300–3400 Hz bandpass + subtle dynamic
    /// soft-clipping compression + static floor + PTT squelch chirp (strictly bounded `[-1.0, 1.0]`).
    #[inline]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let x = sanitize_f32(input);
        let noise = if self.static_noise_floor > 0.0 {
            self.next_noise() * self.static_noise_floor
        } else {
            0.0
        };
        let bp = self.lpf.process(self.hpf.process(x + noise));
        // Subtle feed-forward peak compression leveling loud shouts before soft saturation.
        let abs_bp = bp.abs();
        let env_coeff = if abs_bp > self.comp_envelope {
            self.comp_attack_coeff
        } else {
            self.comp_release_coeff
        };
        self.comp_envelope = sanitize_f32(self.comp_envelope + (abs_bp - self.comp_envelope) * env_coeff);
        let comp_gain = if self.comp_envelope > 0.25 {
            let over = self.comp_envelope - 0.25;
            (0.25 + over * 0.35) / self.comp_envelope
        } else {
            1.0
        };
        let compressed = bp * comp_gain * self.comp_drive;
        let squelch = self.next_squelch_sample();
        // Gentle radio soft-saturation guaranteeing output strictly inside (-1.0, 1.0)
        let combined = sanitize_f32(compressed + squelch);
        combined.tanh().clamp(-1.0, 1.0)
    }

    /// Processes a mono radio block in-place.
    pub fn process_block(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample(*s);
        }
    }

    /// Mixes multiple simultaneous radio channels with priority ducking:
    /// whenever any higher-priority channel has RMS above `active_rms_threshold`, all
    /// lower-priority channels are smoothly ducked toward `duck_gain`, then the combined
    /// radio bus is processed through the 300–3400 Hz radio DSP chain.
    pub fn mix_priority_channels(&mut self, channels: &[RadioChannelInput<'_>], out: &mut [f32]) {
        out.fill(0.0);
        if channels.is_empty() || out.is_empty() {
            return;
        }

        // Determine highest active channel priority.
        let mut highest_active_prio: Option<u8> = None;
        for ch in channels {
            let rms = compute_rms_f32(ch.samples);
            if rms >= self.active_rms_threshold {
                highest_active_prio = Some(match highest_active_prio {
                    Some(prev) => prev.max(ch.priority),
                    None => ch.priority,
                });
            }
        }

        // Smooth ducking envelope (fast attack ~5 ms, smooth release ~40 ms).
        let target_duck = if highest_active_prio.is_some() {
            self.duck_gain
        } else {
            1.0
        };
        let attack = 1.0 - (-1.0 / (self.sample_rate_hz * 0.005).max(1.0)).exp();
        let release = 1.0 - (-1.0 / (self.sample_rate_hz * 0.040).max(1.0)).exp();

        for (i, dst) in out.iter_mut().enumerate() {
            let coeff = if target_duck < self.duck_envelope {
                attack
            } else {
                release
            };
            self.duck_envelope += (target_duck - self.duck_envelope) * coeff;

            let mut sum = 0.0f32;
            for ch in channels {
                if let Some(&s) = ch.samples.get(i) {
                    let gain = match highest_active_prio {
                        Some(top) if ch.priority < top => self.duck_envelope,
                        _ => 1.0,
                    };
                    sum += sanitize_f32(s) * gain;
                }
            }
            *dst = self.process_sample(sum);
        }
    }

    /// Resets filter, compressor, and squelch state.
    pub fn reset(&mut self) {
        self.hpf.reset();
        self.lpf.reset();
        self.squelch_remaining = 0;
        self.squelch_total = 0;
        self.duck_envelope = 1.0;
        self.comp_envelope = 0.0;
    }
}

/// Synthesizes a standalone start-of-PTT (`is_start = true`) or end-of-PTT (`is_start = false`)
/// tactical squelch chirp into `out` (zero allocations, strictly bounded inside `[-1.0, 1.0]`).
pub fn generate_ptt_squelch_chirp(sample_rate_hz: f32, is_start: bool, out: &mut [f32]) {
    let mut radio = RadioDspProcessor::new(RadioDspConfig {
        sample_rate_hz,
        static_noise_floor: 0.0,
        ..RadioDspConfig::default()
    });
    if is_start {
        radio.trigger_ptt_start_chirp();
    } else {
        radio.trigger_ptt_end_chirp();
    }
    for s in out.iter_mut() {
        *s = radio.process_sample(0.0);
    }
}

// -----------------------------------------------------------------------------
// Energy + Zero-Crossing Rate (ZCR) VAD & Smooth Noise Gate
// -----------------------------------------------------------------------------

/// Computes normalized RMS energy of an `f32` audio frame.
#[inline]
pub fn compute_rms_f32(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0f64;
    for &s in samples {
        let v = f64::from(sanitize_f32(s));
        sum_sq += v * v;
    }
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Computes Zero-Crossing Rate (ZCR) in `[0.0, 1.0]` for an `f32` audio frame.
#[inline]
pub fn compute_zcr_f32(samples: &[f32]) -> f32 {
    if samples.len() < 2 {
        return 0.0;
    }
    let mut crossings = 0usize;
    let mut prev = sanitize_f32(samples[0]) >= 0.0;
    for &s in &samples[1..] {
        let cur = sanitize_f32(s) >= 0.0;
        if cur != prev {
            crossings += 1;
            prev = cur;
        }
    }
    crossings as f32 / (samples.len() - 1) as f32
}

/// Lightweight Energy + Zero-Crossing Rate (ZCR) Voice Activity Detector.
///
/// Classifies speech as frames whose RMS exceeds `energy_threshold` AND whose ZCR falls within
/// the voiced/unvoiced speech band `[min_zcr, max_zcr]` (rejecting DC hum and high-frequency hiss),
/// with configurable hangover frames to prevent clipping word endings.
#[derive(Clone, Debug)]
pub struct EnergyZcrVad {
    energy_threshold: f32,
    min_zcr: f32,
    max_zcr: f32,
    hangover_frames: u32,
    hangover_left: u32,
}

impl Default for EnergyZcrVad {
    fn default() -> Self {
        Self::new(0.012, 0.004, 0.35, 8)
    }
}

impl EnergyZcrVad {
    pub fn new(energy_threshold: f32, min_zcr: f32, max_zcr: f32, hangover_frames: u32) -> Self {
        Self {
            energy_threshold: energy_threshold.clamp(0.0001, 0.9),
            min_zcr: min_zcr.clamp(0.0, 1.0),
            max_zcr: max_zcr.clamp(0.0, 1.0),
            hangover_frames,
            hangover_left: 0,
        }
    }

    /// Returns `true` when speech activity is detected (or during hangover).
    pub fn is_voice_active(&mut self, frame: &[f32]) -> bool {
        let rms = compute_rms_f32(frame);
        let zcr = compute_zcr_f32(frame);
        if rms >= self.energy_threshold && zcr >= self.min_zcr && zcr <= self.max_zcr {
            self.hangover_left = self.hangover_frames;
            true
        } else if self.hangover_left > 0 {
            self.hangover_left -= 1;
            true
        } else {
            false
        }
    }

    pub fn reset(&mut self) {
        self.hangover_left = 0;
    }

    /// How loud (RMS, 0 to 1) a frame must be to count as speech.
    pub fn set_energy_threshold(&mut self, rms: f32) {
        if rms.is_finite() {
            self.energy_threshold = rms.clamp(0.0005, 1.0);
        }
    }
}

/// Smooth attack/release noise gate that attenuates signals below `threshold` cleanly without clicks.
#[derive(Clone, Debug)]
pub struct NoiseGate {
    threshold: f32,
    floor_gain: f32,
    envelope: f32,
    gain: f32,
    env_coeff: f32,
    attack_coeff: f32,
    release_coeff: f32,
}

impl Default for NoiseGate {
    fn default() -> Self {
        Self::new(DSP_DEFAULT_SAMPLE_RATE_HZ, 0.01, 0.0)
    }
}

impl NoiseGate {
    pub fn new(sample_rate_hz: f32, threshold: f32, floor_gain: f32) -> Self {
        let sr = if sample_rate_hz.is_finite() {
            sample_rate_hz.clamp(8_000.0, 192_000.0)
        } else {
            DSP_DEFAULT_SAMPLE_RATE_HZ
        };
        Self {
            threshold: threshold.clamp(0.0, 1.0),
            floor_gain: floor_gain.clamp(0.0, 1.0),
            envelope: 0.0,
            gain: floor_gain.clamp(0.0, 1.0),
            env_coeff: 1.0 - (-1.0 / (sr * 0.008).max(1.0)).exp(),
            attack_coeff: 1.0 - (-1.0 / (sr * 0.003).max(1.0)).exp(),
            release_coeff: 1.0 - (-1.0 / (sr * 0.060).max(1.0)).exp(),
        }
    }

    #[inline]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let x = sanitize_f32(input);
        let level = x.abs();
        self.envelope += (level - self.envelope) * self.env_coeff;
        let target_gain = if self.envelope >= self.threshold {
            1.0
        } else {
            self.floor_gain
        };
        let coeff = if target_gain > self.gain {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.gain += (target_gain - self.gain) * coeff;
        (x * self.gain).clamp(-1.0, 1.0)
    }

    pub fn process_block(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample(*s);
        }
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain = self.floor_gain;
    }
}

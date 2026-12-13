//! The player's voice tunables, shared with the audio threads: how loud other players are, how
//! much the microphone is amplified, what it hears now (for a level meter), and which microphone
//! and speakers are used (by their Windows names; empty means the default device).
//!
//! The audio threads read these on every buffer, so a change is heard at once; a new device is
//! opened within a buffer or two.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The most the voices' volume goes (twice as loud).
pub const MAX_OUTPUT_VOLUME: f32 = 2.0;
/// The most the microphone is amplified.
pub const MAX_MIC_GAIN: f32 = 4.0;

static OUTPUT_VOLUME: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0
static MIC_GAIN: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0
static MIC_LEVEL: AtomicU32 = AtomicU32::new(0);
static OPEN_MIC_LEVEL: AtomicU32 = AtomicU32::new(0x3c44_9ba6); // 0.012
static INPUT: Mutex<String> = Mutex::new(String::new());
static OUTPUT: Mutex<String> = Mutex::new(String::new());
/// Bumped when a device is chosen: the audio thread opens it again.
static INPUT_GEN: AtomicU64 = AtomicU64::new(0);
static OUTPUT_GEN: AtomicU64 = AtomicU64::new(0);

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

fn store(a: &AtomicU32, v: f32, max: f32) {
    let v = if v.is_finite() {
        v.clamp(0.0, max)
    } else {
        1.0
    };
    a.store(v.to_bits(), Ordering::Relaxed);
}

/// Other players' voices: 0 (silent) to [`MAX_OUTPUT_VOLUME`], 1 as they come.
pub fn output_volume() -> f32 {
    load(&OUTPUT_VOLUME)
}

pub fn set_output_volume(v: f32) {
    store(&OUTPUT_VOLUME, v, MAX_OUTPUT_VOLUME);
}

/// The microphone's amplification: 0 to [`MAX_MIC_GAIN`], 1 as it records.
pub fn mic_gain() -> f32 {
    load(&MIC_GAIN)
}

pub fn set_mic_gain(v: f32) {
    store(&MIC_GAIN, v, MAX_MIC_GAIN);
}

/// What the microphone hears now (after the gain): the RMS of its last buffer, 0 to 1. 0 while
/// no microphone is open.
pub fn mic_level() -> f32 {
    load(&MIC_LEVEL)
}

pub(crate) fn note_mic_level(rms: f32) {
    store(&MIC_LEVEL, rms, 1.0);
}

/// How loud (RMS, 0 to 1, after the gain) open mic needs the player to be before it sends.
pub fn open_mic_level() -> f32 {
    load(&OPEN_MIC_LEVEL)
}

pub fn set_open_mic_level(rms: f32) {
    store(&OPEN_MIC_LEVEL, rms, 1.0);
}

/// The chosen microphone's name (empty: the default one).
pub fn input_device() -> String {
    INPUT.lock().map(|s| s.clone()).unwrap_or_default()
}

/// The chosen speakers' name (empty: the default ones).
pub fn output_device() -> String {
    OUTPUT.lock().map(|s| s.clone()).unwrap_or_default()
}

fn choose(slot: &Mutex<String>, generation: &AtomicU64, name: &str) {
    if let Ok(mut s) = slot.lock()
        && *s != name.trim()
    {
        *s = name.trim().to_owned();
        generation.fetch_add(1, Ordering::AcqRel);
    }
}

/// Uses the microphone named `name` (as [`crate::wasapi::device_names`] lists it); empty for the
/// default one.
pub fn set_input_device(name: &str) {
    choose(&INPUT, &INPUT_GEN, name);
}

/// Uses the speakers named `name`; empty for the default ones.
pub fn set_output_device(name: &str) {
    choose(&OUTPUT, &OUTPUT_GEN, name);
}

pub(crate) fn input_generation() -> u64 {
    INPUT_GEN.load(Ordering::Acquire)
}

pub(crate) fn output_generation() -> u64 {
    OUTPUT_GEN.load(Ordering::Acquire)
}

/// Scales `pcm` by `gain` (clipped to PCM16).
pub fn scale_i16(pcm: &mut [i16], gain: f32) {
    if (gain - 1.0).abs() < 1e-4 {
        return;
    }
    for s in pcm {
        *s = (f32::from(*s) * gain).clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
    }
}

/// The RMS of `pcm`, 0 to 1.
pub fn rms_i16(pcm: &[i16]) -> f32 {
    if pcm.is_empty() {
        return 0.0;
    }
    let sum: f64 = pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    ((sum / pcm.len() as f64).sqrt() / f64::from(i16::MAX)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_stay_in_range() {
        set_output_volume(5.0);
        assert_eq!(output_volume(), MAX_OUTPUT_VOLUME);
        set_output_volume(f32::NAN);
        assert_eq!(output_volume(), 1.0);
        set_mic_gain(-1.0);
        assert_eq!(mic_gain(), 0.0);
        set_mic_gain(1.0);
        assert!((open_mic_level() - 0.012).abs() < 1e-6);
    }

    #[test]
    fn scaling_clips_and_rms_measures() {
        let mut pcm = [1000i16, -1000, 30000];
        scale_i16(&mut pcm, 2.0);
        assert_eq!(pcm, [2000, -2000, i16::MAX]);
        assert_eq!(rms_i16(&[]), 0.0);
        assert!((rms_i16(&[i16::MAX; 8]) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn choosing_a_device_bumps_its_generation_once() {
        let g = input_generation();
        set_input_device("Mic (USB)");
        set_input_device(" Mic (USB) ");
        assert_eq!(input_generation(), g + 1);
        assert_eq!(input_device(), "Mic (USB)");
        set_input_device("");
        assert_eq!(input_generation(), g + 2);
    }
}

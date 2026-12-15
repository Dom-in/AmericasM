//! Windows WASAPI shared-mode microphone capture & stereo speaker playback backend.
//!
//! All `unsafe` COM FFI calls are isolated strictly inside this module with explicit
//! `// SAFETY:` invariants. Audio threads communicate with the multiplayer network loop
//! exclusively via lock-free [`SpscPcmRing`] buffers and gracefully fall back to headless
//! operation if no audio device is present or COM initialization fails.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::opus::OPUS_SAMPLE_RATE_HZ;
use crate::ring::SpscPcmRing;

/// Independent lifecycle/readiness state for a WASAPI capture or playback stream.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum AudioStreamState {
    /// Stream is intentionally inactive (headless mode or capture not desired).
    #[default]
    Idle = 0,
    /// Waiting for an OS audio endpoint to become available.
    WaitingForDevice = 1,
    /// Attached to an active OS audio endpoint and streaming PCM.
    Live = 2,
    /// Endpoint was lost or changed; backing off / reattaching without engine restart.
    Recovering = 3,
}

impl AudioStreamState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::WaitingForDevice,
            2 => Self::Live,
            3 => Self::Recovering,
            _ => Self::Idle,
        }
    }
}

/// Result of polling an active audio stream session once.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum StreamPoll {
    /// Session is healthy; keep streaming.
    Continue,
    /// Default OS endpoint changed; close old session cleanly and reattach immediately.
    EndpointChanged,
    /// Active endpoint was invalidated/unplugged or errored; close and recover with backoff.
    Lost,
}

/// Abstract audio stream driver shared by live Windows WASAPI workers and deterministic unit tests.
pub(crate) trait StreamEndpointDriver {
    type Session;
    fn open_default(&mut self) -> Result<(Self::Session, String), ()>;
    fn poll(&mut self, session: &mut Self::Session) -> StreamPoll;
    fn current_default_id(&mut self) -> Option<String>;
    fn close(&mut self, session: Self::Session);
}

/// Shared atomic telemetry updated independently by capture and playback supervision loops.
pub(crate) struct StreamTelemetry {
    pub(crate) active: Arc<AtomicBool>,
    pub(crate) state: Arc<AtomicU8>,
    pub(crate) reattach_count: Arc<AtomicU64>,
}

impl StreamTelemetry {
    pub(crate) fn new() -> Self {
        Self {
            active: Arc::new(AtomicBool::new(false)),
            state: Arc::new(AtomicU8::new(AudioStreamState::Idle as u8)),
            reattach_count: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(crate) fn clone_handles(&self) -> Self {
        Self {
            active: Arc::clone(&self.active),
            state: Arc::clone(&self.state),
            reattach_count: Arc::clone(&self.reattach_count),
        }
    }

    #[inline]
    pub(crate) fn set_state(&self, state: AudioStreamState) {
        self.active
            .store(state == AudioStreamState::Live, Ordering::Release);
        self.state.store(state as u8, Ordering::Release);
    }

    #[inline]
    pub(crate) fn state(&self) -> AudioStreamState {
        AudioStreamState::from_u8(self.state.load(Ordering::Acquire))
    }

    #[inline]
    pub(crate) fn reattach_count(&self) -> u64 {
        self.reattach_count.load(Ordering::Acquire)
    }
}

/// Initial recovery backoff after an endpoint open failure or unexpected device loss.
const RECOVERY_BACKOFF_INITIAL: Duration = Duration::from_millis(250);
/// Maximum exponential recovery backoff cap.
const RECOVERY_BACKOFF_MAX: Duration = Duration::from_millis(2_000);
/// Normal active-stream poll cadence.
const STREAM_POLL_INTERVAL: Duration = Duration::from_millis(5);
/// Idle poll interval when capture is not desired.
const STREAM_IDLE_INTERVAL: Duration = Duration::from_millis(10);
/// Poll ticks between default-endpoint identity checks (~250 ms at 5 ms/tick).
const DEFAULT_DEVICE_CHECK_TICKS: usize = 50;

/// Supervised audio stream loop with demand gating, default-endpoint switch detection,
/// single-handle exclusivity (close-before-reopen), capture-ring purge on reattachment,
/// and exponential backoff on device loss.
pub(crate) fn run_supervised_stream<D: StreamEndpointDriver>(
    driver: &mut D,
    ring: &SpscPcmRing,
    stop: &AtomicBool,
    desired: Option<&AtomicBool>,
    clear_ring_on_reattach: bool,
    telemetry: &StreamTelemetry,
    mut sleep_step: impl FnMut(Duration) -> bool,
) {
    let mut backoff = RECOVERY_BACKOFF_INITIAL;

    while !stop.load(Ordering::Acquire) {
        if let Some(d) = desired
            && !d.load(Ordering::Acquire)
        {
            telemetry.set_state(AudioStreamState::Idle);
            if clear_ring_on_reattach {
                ring.request_clear();
            }
            backoff = RECOVERY_BACKOFF_INITIAL;
            if !sleep_step(STREAM_IDLE_INTERVAL) {
                break;
            }
            continue;
        }

        let opening_state = if telemetry.reattach_count() == 0 {
            AudioStreamState::WaitingForDevice
        } else {
            AudioStreamState::Recovering
        };
        telemetry.set_state(opening_state);
        if clear_ring_on_reattach {
            ring.request_clear();
        }

        match driver.open_default() {
            Ok((mut session, active_id)) => {
                if clear_ring_on_reattach {
                    ring.request_clear();
                }
                telemetry.set_state(AudioStreamState::Live);
                telemetry.reattach_count.fetch_add(1, Ordering::AcqRel);
                backoff = RECOVERY_BACKOFF_INITIAL;

                let mut ticks_since_default_check = 0usize;
                let mut outcome = StreamPoll::Continue;

                while !stop.load(Ordering::Acquire)
                    && desired.is_none_or(|d| d.load(Ordering::Acquire))
                {
                    match driver.poll(&mut session) {
                        StreamPoll::Continue => {}
                        other => {
                            outcome = other;
                            break;
                        }
                    }
                    ticks_since_default_check += 1;
                    if ticks_since_default_check >= DEFAULT_DEVICE_CHECK_TICKS {
                        ticks_since_default_check = 0;
                        if let Some(current_id) = driver.current_default_id()
                            && current_id != active_id
                        {
                            outcome = StreamPoll::EndpointChanged;
                            break;
                        }
                    }
                    if !sleep_step(STREAM_POLL_INTERVAL) {
                        break;
                    }
                }

                // Always close the previous OS handle before attempting to open a new endpoint.
                driver.close(session);
                if clear_ring_on_reattach {
                    ring.request_clear();
                }

                if stop.load(Ordering::Acquire) {
                    break;
                }
                if desired.is_some_and(|d| !d.load(Ordering::Acquire)) {
                    telemetry.set_state(AudioStreamState::Idle);
                    continue;
                }

                telemetry.set_state(AudioStreamState::Recovering);
                if outcome != StreamPoll::EndpointChanged {
                    if !sleep_step(backoff) {
                        break;
                    }
                    backoff = (backoff * 2).min(RECOVERY_BACKOFF_MAX);
                }
            }
            Err(()) => {
                telemetry.set_state(opening_state);
                if !sleep_step(backoff) {
                    break;
                }
                backoff = (backoff * 2).min(RECOVERY_BACKOFF_MAX);
            }
        }
    }

    if clear_ring_on_reattach {
        ring.request_clear();
    }
    telemetry.set_state(AudioStreamState::Idle);
}

/// Selects whether [`WasapiBackend`] opens live Windows WASAPI endpoints or runs headless.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum AudioBackendMode {
    /// Attempt live WASAPI microphone & speaker streams; fall back gracefully if unavailable.
    #[default]
    AutoWasapi,
    /// Never open OS audio hardware (deterministic mode for headless servers & unit tests).
    Headless,
}

/// Manages optional background WASAPI capture and render threads bridged via lock-free rings.
pub struct WasapiBackend {
    mode: AudioBackendMode,
    stop: Arc<AtomicBool>,
    capture_desired: Arc<AtomicBool>,
    capture_telemetry: StreamTelemetry,
    playback_telemetry: StreamTelemetry,
    capture_thread: Option<JoinHandle<()>>,
    playback_thread: Option<JoinHandle<()>>,
}

impl WasapiBackend {
    /// Starts the audio backend according to `mode` with capture initially closed (listen-only
    /// until [`Self::set_capture_desired`] enables capture).
    pub fn start(
        mode: AudioBackendMode,
        capture_ring: Arc<SpscPcmRing>,
        playback_ring: Arc<SpscPcmRing>,
    ) -> Self {
        Self::start_with_capture_desired(mode, capture_ring, playback_ring, false)
    }

    /// Starts the audio backend according to `mode` with an explicit initial `capture_desired`
    /// demand flag so listen-only / PTT key-up never opens the microphone endpoint.
    pub fn start_with_capture_desired(
        mode: AudioBackendMode,
        capture_ring: Arc<SpscPcmRing>,
        playback_ring: Arc<SpscPcmRing>,
        initial_capture_desired: bool,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let capture_desired = Arc::new(AtomicBool::new(initial_capture_desired));
        let capture_telemetry = StreamTelemetry::new();
        let playback_telemetry = StreamTelemetry::new();

        if mode == AudioBackendMode::Headless {
            return Self {
                mode,
                stop,
                capture_desired,
                capture_telemetry,
                playback_telemetry,
                capture_thread: None,
                playback_thread: None,
            };
        }

        #[cfg(windows)]
        {
            let stop_cap = Arc::clone(&stop);
            let des_cap = Arc::clone(&capture_desired);
            let tel_cap = capture_telemetry.clone_handles();
            let capture_thread = thread::Builder::new()
                .name("americasm-voice-capture".to_owned())
                .spawn(move || {
                    win_wasapi::run_capture_loop(capture_ring, stop_cap, des_cap, tel_cap);
                })
                .ok();

            let stop_play = Arc::clone(&stop);
            let tel_play = playback_telemetry.clone_handles();
            let playback_thread = thread::Builder::new()
                .name("americasm-voice-playback".to_owned())
                .spawn(move || {
                    win_wasapi::run_playback_loop(playback_ring, stop_play, tel_play);
                })
                .ok();

            Self {
                mode,
                stop,
                capture_desired,
                capture_telemetry,
                playback_telemetry,
                capture_thread,
                playback_thread,
            }
        }

        #[cfg(not(windows))]
        {
            let _ = (capture_ring, playback_ring);
            Self {
                mode: AudioBackendMode::Headless,
                stop,
                capture_desired,
                capture_telemetry,
                playback_telemetry,
                capture_thread: None,
                playback_thread: None,
            }
        }
    }

    /// Starts only an output stream fed from `playback_ring` (script sounds); no microphone.
    pub fn start_playback_only(mode: AudioBackendMode, playback_ring: Arc<SpscPcmRing>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let capture_desired = Arc::new(AtomicBool::new(false));
        let capture_telemetry = StreamTelemetry::new();
        let playback_telemetry = StreamTelemetry::new();
        #[cfg(windows)]
        let playback_thread = if mode == AudioBackendMode::Headless {
            None
        } else {
            let stop_play = Arc::clone(&stop);
            let tel_play = playback_telemetry.clone_handles();
            thread::Builder::new()
                .name("americasm-script-sound-out".to_owned())
                .spawn(move || {
                    win_wasapi::run_playback_loop(playback_ring, stop_play, tel_play);
                })
                .ok()
        };
        #[cfg(not(windows))]
        let playback_thread = {
            let _ = playback_ring;
            None
        };
        Self {
            mode: if playback_thread.is_some() {
                mode
            } else {
                AudioBackendMode::Headless
            },
            stop,
            capture_desired,
            capture_telemetry,
            playback_telemetry,
            capture_thread: None,
            playback_thread,
        }
    }

    pub fn mode(&self) -> AudioBackendMode {
        self.mode
    }

    /// Updates whether microphone capture is desired (`false` closes/withholds capture hardware).
    pub fn set_capture_desired(&self, desired: bool) {
        self.capture_desired.store(desired, Ordering::Release);
    }

    /// Returns whether microphone capture is currently requested by the transmit mode.
    pub fn is_capture_desired(&self) -> bool {
        self.capture_desired.load(Ordering::Acquire)
    }

    /// Returns independent capture stream readiness state.
    pub fn capture_state(&self) -> AudioStreamState {
        self.capture_telemetry.state()
    }

    /// Returns independent playback stream readiness state.
    pub fn playback_state(&self) -> AudioStreamState {
        self.playback_telemetry.state()
    }

    /// Number of times capture successfully attached to an OS audio endpoint.
    pub fn capture_reattach_count(&self) -> u64 {
        self.capture_telemetry.reattach_count()
    }

    /// Number of times playback successfully attached to an OS audio endpoint.
    pub fn playback_reattach_count(&self) -> u64 {
        self.playback_telemetry.reattach_count()
    }

    /// Returns `true` when the live WASAPI microphone capture stream is actively running.
    pub fn is_capture_live(&self) -> bool {
        self.capture_telemetry.active.load(Ordering::Acquire)
    }

    /// Returns `true` when the live WASAPI speaker playback stream is actively running.
    pub fn is_playback_live(&self) -> bool {
        self.playback_telemetry.active.load(Ordering::Acquire)
    }

    /// Returns `true` if no live OS audio streams are active (explicit headless or no device).
    pub fn is_headless(&self) -> bool {
        !self.is_capture_live() && !self.is_playback_live()
    }

    /// Signals background WASAPI threads to exit and joins them cleanly.
    pub fn shutdown(&mut self) {
        self.capture_desired.store(false, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.capture_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.playback_thread.take() {
            let _ = h.join();
        }
        self.capture_telemetry.set_state(AudioStreamState::Idle);
        self.playback_telemetry.set_state(AudioStreamState::Idle);
    }
}

impl Drop for WasapiBackend {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The names of the active microphones and speakers, as Windows shows them (for
/// [`crate::tuning::set_input_device`] and [`crate::tuning::set_output_device`]). Empty off
/// Windows.
pub fn device_names() -> (Vec<String>, Vec<String>) {
    #[cfg(windows)]
    {
        win_wasapi::device_names()
    }
    #[cfg(not(windows))]
    {
        (Vec::new(), Vec::new())
    }
}

/// Linearly resamples mono PCM16 from `src_rate` to `dst_rate` into `out` (reusing allocation).
pub(crate) fn resample_mono_i16(src: &[i16], src_rate: u32, dst_rate: u32, out: &mut Vec<i16>) {
    out.clear();
    if src.is_empty() || src_rate == 0 || dst_rate == 0 {
        return;
    }
    if src_rate == dst_rate {
        out.extend_from_slice(src);
        return;
    }
    let dst_len = ((src.len() as u64) * u64::from(dst_rate))
        .div_ceil(u64::from(src_rate))
        .max(1) as usize;
    out.reserve(dst_len);
    let step = (src_rate as f64) / (dst_rate as f64);
    let last_idx = src.len() - 1;
    for i in 0..dst_len {
        let pos = (i as f64) * step;
        let idx = (pos as usize).min(last_idx);
        let next = (idx + 1).min(last_idx);
        let frac = pos - (idx as f64);
        let s0 = f64::from(src[idx]);
        let s1 = f64::from(src[next]);
        let val = (s0 + (s1 - s0) * frac)
            .round()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        out.push(val);
    }
}

/// Linearly resamples interleaved stereo PCM16 from `src_rate` to `dst_rate` (`dst_frames` frames).
pub(crate) fn resample_stereo_i16(
    src_interleaved: &[i16],
    src_rate: u32,
    dst_rate: u32,
    dst_frames: usize,
    out: &mut Vec<i16>,
) {
    out.clear();
    if dst_frames == 0 {
        return;
    }
    let src_frames = src_interleaved.len() / 2;
    if src_frames == 0 || src_rate == 0 || dst_rate == 0 {
        out.resize(dst_frames * 2, 0);
        return;
    }
    if src_rate == dst_rate && src_frames >= dst_frames {
        out.extend_from_slice(&src_interleaved[..dst_frames * 2]);
        return;
    }
    out.reserve(dst_frames * 2);
    let step = (src_rate as f64) / (dst_rate as f64);
    let last_frame = src_frames - 1;
    for i in 0..dst_frames {
        let pos = (i as f64) * step;
        let f0 = (pos as usize).min(last_frame);
        let f1 = (f0 + 1).min(last_frame);
        let frac = pos - (f0 as f64);
        let l0 = f64::from(src_interleaved[f0 * 2]);
        let r0 = f64::from(src_interleaved[f0 * 2 + 1]);
        let l1 = f64::from(src_interleaved[f1 * 2]);
        let r1 = f64::from(src_interleaved[f1 * 2 + 1]);
        let l = (l0 + (l1 - l0) * frac)
            .round()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        let r = (r0 + (r1 - r0) * frac)
            .round()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        out.push(l);
        out.push(r);
    }
}

#[cfg(windows)]
mod win_wasapi {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::Duration;

    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE,
        IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
        MMDeviceEnumerator, WAVEFORMATEX, eCapture, eCommunications, eConsole, eRender,
    };
    use windows::Win32::System::Com::STGM_READ;
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::core::GUID;

    use super::{
        OPUS_SAMPLE_RATE_HZ, StreamEndpointDriver, StreamPoll, StreamTelemetry, resample_mono_i16,
        resample_stereo_i16, run_supervised_stream,
    };
    use crate::ring::SpscPcmRing;
    use crate::tuning;

    /// `PKEY_Device_FriendlyName`: an endpoint's name as Windows shows it.
    const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };

    /// Requested WASAPI shared-mode buffer duration: 60 ms (600,000 × 100 ns).
    const WASAPI_BUFFER_HNS: i64 = 600_000;
    const FLOAT_TAG: u16 = 3;
    const PCM_TAG: u16 = 1;
    const EXTENSIBLE_TAG: u16 = 0xfffe;
    const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    /// Our output streams (voice chat, script sounds) share this audio session, apart from the
    /// game's own, so a script can turn the game down without silencing them.
    static AUX_SESSION_GUID: GUID = GUID::from_u128(crate::AUX_AUDIO_SESSION_GUID);

    #[derive(Copy, Clone, Debug)]
    enum SampleFormat {
        Float32,
        Pcm16,
    }

    #[derive(Copy, Clone, Debug)]
    struct MixFormatInfo {
        format: SampleFormat,
        channels: usize,
        sample_rate: u32,
    }

    struct ComGuard;
    impl ComGuard {
        fn init() -> Option<Self> {
            // SAFETY: Initializes MTA COM on this dedicated audio worker thread.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() { Some(Self) } else { None }
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            // SAFETY: Balances the successful `CoInitializeEx` call on the same thread.
            unsafe { CoUninitialize() };
        }
    }

    unsafe fn parse_mix_format(ptr: *const WAVEFORMATEX) -> Option<MixFormatInfo> {
        if ptr.is_null() {
            return None;
        }
        // SAFETY: `ptr` is a valid non-null `WAVEFORMATEX` returned by `IAudioClient::GetMixFormat`.
        let wf = unsafe { *ptr };
        let channels = usize::from(wf.nChannels);
        let sample_rate = wf.nSamplesPerSec;
        if channels == 0 || sample_rate == 0 {
            return None;
        }
        let format = if wf.wFormatTag == FLOAT_TAG && wf.wBitsPerSample == 32 {
            SampleFormat::Float32
        } else if wf.wFormatTag == PCM_TAG && wf.wBitsPerSample == 16 {
            SampleFormat::Pcm16
        } else if wf.wFormatTag == EXTENSIBLE_TAG && wf.cbSize >= 22 {
            // SAFETY: `WAVEFORMATEXTENSIBLE` stores its 16-byte `SubFormat` GUID at byte offset 24.
            let sub = unsafe { (ptr as *const u8).add(24).cast::<GUID>().read_unaligned() };
            if sub == SUBTYPE_IEEE_FLOAT && wf.wBitsPerSample == 32 {
                SampleFormat::Float32
            } else if sub == SUBTYPE_PCM && wf.wBitsPerSample == 16 {
                SampleFormat::Pcm16
            } else {
                return None;
            }
        } else {
            return None;
        };
        Some(MixFormatInfo {
            format,
            channels,
            sample_rate,
        })
    }

    unsafe fn default_endpoint(capture: bool) -> windows::core::Result<IMMDevice> {
        // SAFETY: COM is initialized on this thread by `ComGuard`.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let flow = if capture { eCapture } else { eRender };
            enumerator
                .GetDefaultAudioEndpoint(flow, eCommunications)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eConsole))
        }
    }

    /// The active endpoints of one direction, with their friendly names.
    unsafe fn endpoints(capture: bool) -> windows::core::Result<Vec<(String, IMMDevice)>> {
        // SAFETY: COM is initialized on this thread; the name is freed after it is copied.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let flow = if capture { eCapture } else { eRender };
            let list = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            let mut out = Vec::new();
            for i in 0..list.GetCount()? {
                let Ok(device) = list.Item(i) else { continue };
                let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
                    continue;
                };
                let Ok(value) = store.GetValue(&FRIENDLY_NAME) else {
                    continue;
                };
                let Ok(text) = PropVariantToStringAlloc(&value) else {
                    continue;
                };
                let name = text.to_string().unwrap_or_default();
                CoTaskMemFree(Some(text.0.cast()));
                if !name.is_empty() {
                    out.push((name, device));
                }
            }
            Ok(out)
        }
    }

    /// The endpoint named `name`, else the default one.
    unsafe fn endpoint(capture: bool, name: &str) -> windows::core::Result<IMMDevice> {
        // SAFETY: COM is initialized on this thread.
        unsafe {
            if !name.is_empty()
                && let Ok(list) = endpoints(capture)
                && let Some((_, d)) = list.into_iter().find(|(n, _)| n == name)
            {
                return Ok(d);
            }
            default_endpoint(capture)
        }
    }

    /// The names of the active microphones and speakers.
    pub fn device_names() -> (Vec<String>, Vec<String>) {
        let Some(_com) = ComGuard::init() else {
            return (Vec::new(), Vec::new());
        };
        // SAFETY: COM initialized above on this thread.
        let names = |capture| unsafe {
            endpoints(capture)
                .map(|l| l.into_iter().map(|(n, _)| n).collect())
                .unwrap_or_default()
        };
        (names(true), names(false))
    }

    unsafe fn device_id_string(device: &IMMDevice) -> Option<String> {
        // SAFETY: `GetId` allocates a null-terminated UTF-16 string via COM task allocator;
        // we copy it into a Rust `String` and immediately release it with `CoTaskMemFree`.
        unsafe {
            let pwstr = device.GetId().ok()?;
            let id = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0.cast()));
            id
        }
    }

    unsafe fn default_endpoint_id(capture: bool) -> Option<String> {
        // SAFETY: COM is initialized on this thread by `ComGuard`.
        unsafe {
            let device = default_endpoint(capture).ok()?;
            device_id_string(&device)
        }
    }

    fn wakeable_sleep(
        total: Duration,
        stop: &AtomicBool,
        desired: Option<&AtomicBool>,
        expect_desired: Option<bool>,
        generation: Option<(fn() -> u64, u64)>,
    ) -> bool {
        let mut remaining = total;
        let slice = Duration::from_millis(25);
        while !remaining.is_zero() {
            if stop.load(Ordering::Acquire) {
                return false;
            }
            if let (Some(d), Some(exp)) = (desired, expect_desired)
                && d.load(Ordering::Acquire) != exp
            {
                return true;
            }
            if let Some((gen_fn, seen)) = generation
                && gen_fn() != seen
            {
                return true;
            }
            let step = remaining.min(slice);
            thread::sleep(step);
            remaining = remaining.saturating_sub(step);
        }
        !stop.load(Ordering::Acquire)
    }

    struct TimePeriodGuard(u32);

    impl TimePeriodGuard {
        fn new(period_ms: u32) -> Self {
            #[link(name = "winmm")]
            unsafe extern "system" {
                fn timeBeginPeriod(u_period: u32) -> u32;
            }
            // SAFETY: standard Win32 multimedia timer resolution request paired in `Drop`.
            unsafe {
                let _ = timeBeginPeriod(period_ms);
            }
            Self(period_ms)
        }
    }

    impl Drop for TimePeriodGuard {
        fn drop(&mut self) {
            #[link(name = "winmm")]
            unsafe extern "system" {
                fn timeEndPeriod(u_period: u32) -> u32;
            }
            // SAFETY: releases the exact `timeBeginPeriod` acquired in `TimePeriodGuard::new`.
            unsafe {
                let _ = timeEndPeriod(self.0);
            }
        }
    }

    struct WinCaptureSession {
        client: IAudioClient,
        capture: IAudioCaptureClient,
        info: MixFormatInfo,
        mono_native: Vec<i16>,
        mono_48k: Vec<i16>,
        chosen_gen: u64,
        follows_default: bool,
    }

    struct WinCaptureDriver<'a> {
        ring: &'a SpscPcmRing,
        stop: &'a AtomicBool,
        desired: &'a AtomicBool,
    }

    impl StreamEndpointDriver for WinCaptureDriver<'_> {
        type Session = WinCaptureSession;

        fn open_default(&mut self) -> Result<(Self::Session, String), ()> {
            // SAFETY: COM is initialized on this worker thread by `ComGuard`.
            unsafe { open_capture_session() }.map_err(|err| {
                tuning::note_mic_level(0.0);
                if !self.stop.load(Ordering::Acquire) && self.desired.load(Ordering::Acquire) {
                    tracing::info!(error = %err, "americasm-voice: WASAPI mic unavailable; backing off");
                }
            })
        }

        fn poll(&mut self, session: &mut Self::Session) -> StreamPoll {
            if tuning::input_generation() != session.chosen_gen {
                return StreamPoll::EndpointChanged;
            }
            // SAFETY: COM is active on this thread and buffers are released before returning.
            match unsafe { poll_capture_session(session, self.ring, self.stop, self.desired) } {
                Ok(()) => StreamPoll::Continue,
                Err(err) => {
                    if !self.stop.load(Ordering::Acquire) && self.desired.load(Ordering::Acquire) {
                        tracing::info!(error = %err, "americasm-voice: WASAPI mic stream lost; recovering");
                    }
                    StreamPoll::Lost
                }
            }
        }

        fn current_default_id(&mut self) -> Option<String> {
            // Only follow Windows default-endpoint switches when "Default" is chosen; an
            // explicitly chosen device stays pinned unless the user changes it or it disconnects.
            if !tuning::input_device().is_empty() {
                return None;
            }
            // SAFETY: COM is initialized on this thread by `ComGuard`.
            unsafe { default_endpoint_id(true) }
        }

        fn close(&mut self, session: Self::Session) {
            tuning::note_mic_level(0.0);
            let _ = session.follows_default;
            // SAFETY: COM is active on this thread; stops client cleanly before drop.
            unsafe {
                let _ = session.client.Stop();
            }
            drop(session);
        }
    }

    pub fn run_capture_loop(
        ring: Arc<SpscPcmRing>,
        stop: Arc<AtomicBool>,
        desired: Arc<AtomicBool>,
        telemetry: StreamTelemetry,
    ) {
        let Some(_com) = ComGuard::init() else {
            tracing::warn!(
                "americasm-voice: COM init failed on capture thread; falling back headless"
            );
            return;
        };
        let _timer = TimePeriodGuard::new(1);

        let mut driver = WinCaptureDriver {
            ring: &ring,
            stop: &stop,
            desired: &desired,
        };
        run_supervised_stream(
            &mut driver,
            &ring,
            &stop,
            Some(&desired),
            true,
            &telemetry,
            |dur| {
                let cur_desired = desired.load(Ordering::Acquire);
                let seen_gen = tuning::input_generation();
                if !cur_desired {
                    tuning::note_mic_level(0.0);
                }
                wakeable_sleep(
                    dur,
                    &stop,
                    Some(&desired),
                    Some(cur_desired),
                    Some((tuning::input_generation, seen_gen)),
                )
            },
        );
        tuning::note_mic_level(0.0);
    }

    unsafe fn open_capture_session() -> windows::core::Result<(WinCaptureSession, String)> {
        // SAFETY: COM is active on this thread; `mix_ptr` is freed via `CoTaskMemFree`.
        unsafe {
            let chosen_gen = tuning::input_generation();
            let chosen_name = tuning::input_device();
            let follows_default = chosen_name.is_empty();
            let device = endpoint(true, &chosen_name)?;
            let dev_id = device_id_string(&device).unwrap_or_default();
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix_ptr = client.GetMixFormat()?;
            let info = parse_mix_format(mix_ptr);
            let init_res = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                0,
                WASAPI_BUFFER_HNS,
                0,
                mix_ptr,
                None,
            );
            CoTaskMemFree(Some(mix_ptr.cast()));
            init_res?;

            let Some(info) = info else {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_FAIL,
                ));
            };
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok((
                WinCaptureSession {
                    client,
                    capture,
                    info,
                    mono_native: Vec::with_capacity(2048),
                    mono_48k: Vec::with_capacity(2048),
                    chosen_gen,
                    follows_default,
                },
                dev_id,
            ))
        }
    }

    unsafe fn poll_capture_session(
        session: &mut WinCaptureSession,
        ring: &SpscPcmRing,
        stop: &AtomicBool,
        desired: &AtomicBool,
    ) -> windows::core::Result<()> {
        // SAFETY: COM is active on this thread; buffers are only read between `GetBuffer` and `ReleaseBuffer`.
        unsafe {
            let mut pkt_frames = session.capture.GetNextPacketSize()?;
            while pkt_frames > 0
                && !stop.load(Ordering::Acquire)
                && desired.load(Ordering::Acquire)
            {
                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                session.capture.GetBuffer(
                    &mut data_ptr,
                    &mut num_frames,
                    &mut flags,
                    None,
                    None,
                )?;

                let frames = num_frames as usize;
                session.mono_native.clear();
                if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null() {
                    session.mono_native.resize(frames, 0);
                } else {
                    match session.info.format {
                        SampleFormat::Float32 => {
                            let total = frames * session.info.channels;
                            let slice = std::slice::from_raw_parts(data_ptr.cast::<f32>(), total);
                            let inv_ch = 1.0f32 / (session.info.channels as f32);
                            for frame in slice.chunks_exact(session.info.channels) {
                                let sum: f32 = frame.iter().copied().sum();
                                let clamped = (sum * inv_ch).clamp(-1.0, 1.0);
                                session
                                    .mono_native
                                    .push((clamped * f32::from(i16::MAX)) as i16);
                            }
                        }
                        SampleFormat::Pcm16 => {
                            let total = frames * session.info.channels;
                            let slice = std::slice::from_raw_parts(data_ptr.cast::<i16>(), total);
                            for frame in slice.chunks_exact(session.info.channels) {
                                let sum: i32 = frame.iter().map(|&s| i32::from(s)).sum();
                                session
                                    .mono_native
                                    .push((sum / (session.info.channels as i32)) as i16);
                            }
                        }
                    }
                }

                session.capture.ReleaseBuffer(num_frames)?;

                resample_mono_i16(
                    &session.mono_native,
                    session.info.sample_rate,
                    u32::from(OPUS_SAMPLE_RATE_HZ),
                    &mut session.mono_48k,
                );
                tuning::scale_i16(&mut session.mono_48k, tuning::mic_gain());
                tuning::note_mic_level(tuning::rms_i16(&session.mono_48k));
                ring.push_slice(&session.mono_48k);
                pkt_frames = session.capture.GetNextPacketSize()?;
            }
            Ok(())
        }
    }

    struct WinPlaybackSession {
        client: IAudioClient,
        render: IAudioRenderClient,
        info: MixFormatInfo,
        buf_frames: usize,
        stereo_48k: Vec<i16>,
        stereo_dev: Vec<i16>,
        chosen_gen: u64,
    }

    struct WinPlaybackDriver<'a> {
        ring: &'a SpscPcmRing,
        stop: &'a AtomicBool,
    }

    impl StreamEndpointDriver for WinPlaybackDriver<'_> {
        type Session = WinPlaybackSession;

        fn open_default(&mut self) -> Result<(Self::Session, String), ()> {
            // SAFETY: COM is initialized on this worker thread by `ComGuard`.
            unsafe { open_playback_session() }.map_err(|err| {
                if !self.stop.load(Ordering::Acquire) {
                    tracing::info!(error = %err, "americasm-voice: WASAPI speaker unavailable; backing off");
                }
            })
        }

        fn poll(&mut self, session: &mut Self::Session) -> StreamPoll {
            if tuning::output_generation() != session.chosen_gen {
                return StreamPoll::EndpointChanged;
            }
            // SAFETY: COM is active on this thread and render buffer is released before returning.
            match unsafe { poll_playback_session(session, self.ring) } {
                Ok(()) => StreamPoll::Continue,
                Err(err) => {
                    if !self.stop.load(Ordering::Acquire) {
                        tracing::info!(error = %err, "americasm-voice: WASAPI speaker stream lost; recovering");
                    }
                    StreamPoll::Lost
                }
            }
        }

        fn current_default_id(&mut self) -> Option<String> {
            if !tuning::output_device().is_empty() {
                return None;
            }
            // SAFETY: COM is initialized on this thread by `ComGuard`.
            unsafe { default_endpoint_id(false) }
        }

        fn close(&mut self, session: Self::Session) {
            // SAFETY: COM is active on this thread; stops client cleanly before drop.
            unsafe {
                let _ = session.client.Stop();
            }
            drop(session);
        }
    }

    pub fn run_playback_loop(
        ring: Arc<SpscPcmRing>,
        stop: Arc<AtomicBool>,
        telemetry: StreamTelemetry,
    ) {
        let Some(_com) = ComGuard::init() else {
            tracing::warn!(
                "americasm-voice: COM init failed on playback thread; falling back headless"
            );
            return;
        };
        let _timer = TimePeriodGuard::new(1);

        let mut driver = WinPlaybackDriver {
            ring: &ring,
            stop: &stop,
        };
        run_supervised_stream(&mut driver, &ring, &stop, None, false, &telemetry, |dur| {
            let seen_gen = tuning::output_generation();
            wakeable_sleep(
                dur,
                &stop,
                None,
                None,
                Some((tuning::output_generation, seen_gen)),
            )
        });
    }

    unsafe fn open_playback_session() -> windows::core::Result<(WinPlaybackSession, String)> {
        // SAFETY: COM is active on this thread; `mix_ptr` is freed via `CoTaskMemFree`.
        unsafe {
            let chosen_gen = tuning::output_generation();
            let device = endpoint(false, &tuning::output_device())?;
            let dev_id = device_id_string(&device).unwrap_or_default();
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix_ptr = client.GetMixFormat()?;
            let info = parse_mix_format(mix_ptr);
            let init_res = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                0,
                WASAPI_BUFFER_HNS,
                0,
                mix_ptr,
                Some(&raw const AUX_SESSION_GUID),
            );
            CoTaskMemFree(Some(mix_ptr.cast()));
            init_res?;

            let Some(info) = info else {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_FAIL,
                ));
            };
            let buf_frames = client.GetBufferSize()? as usize;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            Ok((
                WinPlaybackSession {
                    client,
                    render,
                    info,
                    buf_frames,
                    stereo_48k: Vec::with_capacity(4096),
                    stereo_dev: Vec::with_capacity(4096),
                    chosen_gen,
                },
                dev_id,
            ))
        }
    }

    unsafe fn poll_playback_session(
        session: &mut WinPlaybackSession,
        ring: &SpscPcmRing,
    ) -> windows::core::Result<()> {
        // SAFETY: COM is active on this thread; render buffer is only written between `GetBuffer` and `ReleaseBuffer`.
        unsafe {
            let padding = session.client.GetCurrentPadding()? as usize;
            let avail_dev_frames = session.buf_frames.saturating_sub(padding);
            if avail_dev_frames > 0 {
                let needed_48k_frames = ((avail_dev_frames as u64)
                    * u64::from(OPUS_SAMPLE_RATE_HZ))
                .div_ceil(u64::from(session.info.sample_rate))
                .max(1) as usize;
                session.stereo_48k.resize(needed_48k_frames * 2, 0);
                ring.pop_or_silence(&mut session.stereo_48k);
                tuning::scale_i16(&mut session.stereo_48k, tuning::output_volume());

                resample_stereo_i16(
                    &session.stereo_48k,
                    u32::from(OPUS_SAMPLE_RATE_HZ),
                    session.info.sample_rate,
                    avail_dev_frames,
                    &mut session.stereo_dev,
                );

                let out_ptr = session.render.GetBuffer(avail_dev_frames as u32)?;
                if !out_ptr.is_null() {
                    match session.info.format {
                        SampleFormat::Float32 => {
                            let dst = std::slice::from_raw_parts_mut(
                                out_ptr.cast::<f32>(),
                                avail_dev_frames * session.info.channels,
                            );
                            let scale = 1.0f32 / f32::from(i16::MAX);
                            for (f, dst_frame) in
                                dst.chunks_exact_mut(session.info.channels).enumerate()
                            {
                                let l = f32::from(session.stereo_dev[f * 2]) * scale;
                                let r = f32::from(session.stereo_dev[f * 2 + 1]) * scale;
                                if session.info.channels == 1 {
                                    dst_frame[0] = (l + r) * 0.5;
                                } else {
                                    dst_frame[0] = l;
                                    dst_frame[1] = r;
                                    for extra in &mut dst_frame[2..] {
                                        *extra = 0.0;
                                    }
                                }
                            }
                        }
                        SampleFormat::Pcm16 => {
                            let dst = std::slice::from_raw_parts_mut(
                                out_ptr.cast::<i16>(),
                                avail_dev_frames * session.info.channels,
                            );
                            for (f, dst_frame) in
                                dst.chunks_exact_mut(session.info.channels).enumerate()
                            {
                                let l = session.stereo_dev[f * 2];
                                let r = session.stereo_dev[f * 2 + 1];
                                if session.info.channels == 1 {
                                    dst_frame[0] = ((i32::from(l) + i32::from(r)) / 2) as i16;
                                } else {
                                    dst_frame[0] = l;
                                    dst_frame[1] = r;
                                    for extra in &mut dst_frame[2..] {
                                        *extra = 0;
                                    }
                                }
                            }
                        }
                    }
                }
                session.render.ReleaseBuffer(avail_dev_frames as u32, 0)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct MockEndpointEvent {
        poll_result: StreamPoll,
        push_samples: Vec<i16>,
        next_default_id: Option<Option<String>>,
    }

    struct MockDriver {
        open_plan: VecDeque<Result<String, ()>>,
        events: VecDeque<MockEndpointEvent>,
        default_id: Option<String>,
        open_count: usize,
        active_handles: usize,
        max_concurrent_handles: usize,
        opened_ids: Vec<String>,
        ring: Arc<SpscPcmRing>,
    }

    impl MockDriver {
        fn new(
            ring: Arc<SpscPcmRing>,
            default_id: Option<&str>,
            open_plan: Vec<Result<&str, ()>>,
            events: Vec<MockEndpointEvent>,
        ) -> Self {
            Self {
                open_plan: open_plan
                    .into_iter()
                    .map(|r| r.map(str::to_owned))
                    .collect(),
                events: events.into(),
                default_id: default_id.map(str::to_owned),
                open_count: 0,
                active_handles: 0,
                max_concurrent_handles: 0,
                opened_ids: Vec::new(),
                ring,
            }
        }
    }

    impl StreamEndpointDriver for MockDriver {
        type Session = String;

        fn open_default(&mut self) -> Result<(Self::Session, String), ()> {
            self.open_count += 1;
            let res = self
                .open_plan
                .pop_front()
                .unwrap_or_else(|| self.default_id.clone().ok_or(()));
            let id = res?;
            self.active_handles += 1;
            self.max_concurrent_handles = self.max_concurrent_handles.max(self.active_handles);
            self.opened_ids.push(id.clone());
            self.default_id = Some(id.clone());
            Ok((id.clone(), id))
        }

        fn poll(&mut self, _session: &mut Self::Session) -> StreamPoll {
            if let Some(ev) = self.events.pop_front() {
                if !ev.push_samples.is_empty() {
                    self.ring.push_slice(&ev.push_samples);
                }
                if let Some(new_def) = ev.next_default_id {
                    self.default_id = new_def;
                }
                ev.poll_result
            } else {
                StreamPoll::Continue
            }
        }

        fn current_default_id(&mut self) -> Option<String> {
            self.default_id.clone()
        }

        fn close(&mut self, _session: Self::Session) {
            self.active_handles = self.active_handles.saturating_sub(1);
        }
    }

    #[test]
    fn v03_playback_recovers_after_unplug_and_no_device_with_exponential_backoff() {
        let ring = Arc::new(SpscPcmRing::new(256));
        let stop = Arc::new(AtomicBool::new(false));
        let telemetry = StreamTelemetry::new();

        // Start with no headphones (2 failures -> backoff), then plug in dev-1, unplug mid-chat
        // (Lost), fail once while unplugged, then restore dev-2.
        let mut driver = MockDriver::new(
            Arc::clone(&ring),
            None,
            vec![Err(()), Err(()), Ok("dev-1"), Err(()), Ok("dev-2")],
            vec![
                MockEndpointEvent {
                    poll_result: StreamPoll::Continue,
                    push_samples: vec![],
                    next_default_id: None,
                },
                MockEndpointEvent {
                    poll_result: StreamPoll::Lost,
                    push_samples: vec![],
                    next_default_id: None,
                },
                MockEndpointEvent {
                    poll_result: StreamPoll::Continue,
                    push_samples: vec![],
                    next_default_id: None,
                },
            ],
        );

        let mut backoff_sleeps: Vec<Duration> = Vec::new();
        let mut ticks = 0usize;
        run_supervised_stream(
            &mut driver,
            &ring,
            &stop,
            None,
            false,
            &telemetry,
            |d| {
                if d >= Duration::from_millis(100) {
                    backoff_sleeps.push(d);
                }
                ticks += 1;
                if telemetry.reattach_count() >= 2 && ticks > 8 {
                    stop.store(true, Ordering::Release);
                    return false;
                }
                ticks < 200
            },
        );

        assert_eq!(
            driver.opened_ids,
            vec!["dev-1".to_owned(), "dev-2".to_owned()],
            "V03 regression: playback worker exited instead of recovering across device loss"
        );
        assert_eq!(telemetry.reattach_count(), 2);
        assert_eq!(
            driver.max_concurrent_handles, 1,
            "must never hold duplicate audio devices open simultaneously"
        );
        assert_eq!(driver.active_handles, 0);
        assert!(
            backoff_sleeps.len() >= 2 && backoff_sleeps[1] > backoff_sleeps[0],
            "expected exponential backoff on consecutive failures, got {backoff_sleeps:?}"
        );
    }

    #[test]
    fn v03_default_endpoint_change_reattaches_cleanly_and_discards_old_capture() {
        let ring = Arc::new(SpscPcmRing::new(512));
        let stop = Arc::new(AtomicBool::new(false));
        let desired = Arc::new(AtomicBool::new(true));
        let telemetry = StreamTelemetry::new();

        // Capture starts on mic-a, pushes stale audio (1111), then Windows default changes to mic-b.
        // Old capture MUST be discarded on reattach and mic-a closed before mic-b opens.
        let mut driver = MockDriver::new(
            Arc::clone(&ring),
            Some("mic-a"),
            vec![Ok("mic-a"), Ok("mic-b")],
            vec![
                MockEndpointEvent {
                    poll_result: StreamPoll::Continue,
                    push_samples: vec![1111; 64],
                    next_default_id: Some(Some("mic-b".to_owned())),
                },
                // After reattach onto mic-b, push fresh audio (2222) once consumer has drained/synced.
                MockEndpointEvent {
                    poll_result: StreamPoll::Continue,
                    push_samples: vec![],
                    next_default_id: None,
                },
            ],
        );

        let mut observed_reattach_clear = false;
        let mut ticks = 0usize;
        run_supervised_stream(
            &mut driver,
            &ring,
            &stop,
            Some(&desired),
            true,
            &telemetry,
            |_| {
                ticks += 1;
                if telemetry.reattach_count() == 2 && !observed_reattach_clear {
                    let mut buf = [0i16; 64];
                    // Consumer pop MUST NOT receive stale 1111 samples from mic-a!
                    assert!(
                        !ring.pop_exact(&mut buf),
                        "V03 regression: stale capture samples from old endpoint survived reattach"
                    );
                    observed_reattach_clear = true;
                    stop.store(true, Ordering::Release);
                    return false;
                }
                ticks < 300
            },
        );

        assert!(
            observed_reattach_clear,
            "V03 regression: capture failed to reattach on default endpoint change"
        );
        assert_eq!(
            driver.opened_ids,
            vec!["mic-a".to_owned(), "mic-b".to_owned()]
        );
        assert_eq!(driver.max_concurrent_handles, 1);
        assert_eq!(driver.active_handles, 0);
    }

    #[test]
    fn v03_undesired_capture_never_opens_even_on_plug_in_or_default_change() {
        let ring = Arc::new(SpscPcmRing::new(256));
        let stop = Arc::new(AtomicBool::new(false));
        let desired = Arc::new(AtomicBool::new(false));
        let telemetry = StreamTelemetry::new();

        let mut driver = MockDriver::new(
            Arc::clone(&ring),
            Some("mic-a"),
            vec![Ok("mic-a")],
            vec![],
        );

        let mut ticks = 0usize;
        run_supervised_stream(
            &mut driver,
            &ring,
            &stop,
            Some(&desired),
            true,
            &telemetry,
            |_| {
                ticks += 1;
                if ticks >= 10 {
                    stop.store(true, Ordering::Release);
                    return false;
                }
                true
            },
        );

        assert_eq!(
            driver.open_count, 0,
            "V03/V01 regression: undesired capture opened microphone endpoint"
        );
        assert_eq!(telemetry.state(), AudioStreamState::Idle);
        assert_eq!(telemetry.reattach_count(), 0);
    }
}

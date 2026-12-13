//! Visual NUI Workbench core engine (`F14`).
//!
//! Enables resource authors to preview, inspect, and test resource NUI interfaces without
//! launching the game while preserving **exact parity** with the live WebView2 NUI sandbox:
//!
//! - Serves `https://americasm-nui.local/*` strictly through [`VirtualHostMapper::resolve_bundle_map`]
//!   with live BLAKE3 integrity verification, [`STRICT_NUI_FRAME_CSP`] / [`STRICT_SVG_NUI_CSP`],
//!   XSS screening, and Design #2 Flat Industrial CSS enforcement on first-party resources.
//! - Reuses [`NuiManager::try_attach_live_webview2`] and [`AssetResolver`] directly when attaching
//!   to a live Windows WebView2 HWND, and degrades cleanly to headless mode on CI / non-GUI hosts.
//! - Provides viewport/resolution presets (`720p`, `1080p`, `1440p`, `4K`, ultrawide `21:9` /
//!   `32:9`, custom `WxH`) + DPI scaling (`0.5..=4.0`).
//! - Provides input & focus testing (keyboard, mouse, controller simulation + `Shift+Esc`
//!   emergency focus release with [`EMERGENCY_FOCUS_LOCKOUT`] parity).
//! - Provides simulated game messages (`SendNUIMessage`), mock callback responses, configurable
//!   latency & timeout simulation with deterministic virtual clock or wall-clock flushing,
//!   bounded callback inspector history, bounded console & error capture, and live file-change
//!   reload.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use americasm_resources::{FileKind, NuiLayer, ResourceBundle};

use crate::host::{VirtualAssetResponse, VirtualHostMapper};
use crate::security::{
    VIRTUAL_HOST_ORIGIN, VIRTUAL_HOST_PREFIX, contains_xss_or_unsafe_script,
    validate_callback_name, validate_nui_json_payload, validate_nui_origin,
};
use crate::webview2::{AssetResolver, json_quote};
use crate::{EMERGENCY_FOCUS_LOCKOUT, NuiError, NuiFocusState, NuiManager};

/// Bounded ring-buffer cap for captured console/error entries.
pub const MAX_CONSOLE_ENTRIES: usize = 1024;

/// Bounded ring-buffer cap for callback inspector records.
pub const MAX_CALLBACK_INSPECTOR_RECORDS: usize = 512;

/// Bounded ring-buffer cap for simulated `SendNUIMessage` history.
pub const MAX_MESSAGE_HISTORY: usize = 256;

/// Bounded ring-buffer cap for simulated input history.
pub const MAX_INPUT_HISTORY: usize = 512;

/// Bounded queue cap for in-flight delayed callback replies.
pub const MAX_PENDING_CALLBACK_REPLIES: usize = 256;

/// Maximum number of mock callback rules registered in one workbench session.
pub const MAX_MOCK_RULES: usize = 256;

/// Maximum configurable simulated latency (30 seconds).
pub const MAX_LATENCY_MS: u64 = 30_000;

/// Default callback timeout threshold (5 seconds).
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;

/// Minimum allowed custom viewport width in physical pixels.
pub const MIN_VIEWPORT_WIDTH: u32 = 320;
/// Maximum allowed custom viewport width in physical pixels.
pub const MAX_VIEWPORT_WIDTH: u32 = 7_680;
/// Minimum allowed custom viewport height in physical pixels.
pub const MIN_VIEWPORT_HEIGHT: u32 = 240;
/// Maximum allowed custom viewport height in physical pixels.
pub const MAX_VIEWPORT_HEIGHT: u32 = 4_320;

/// Minimum allowed DPI scale factor.
pub const MIN_DPI_SCALE: f32 = 0.5;
/// Maximum allowed DPI scale factor.
pub const MAX_DPI_SCALE: f32 = 4.0;

/// Standard and custom viewport resolution presets.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum ViewportPreset {
    /// 1280x720 (16:9 HD).
    Hd720p,
    /// 1920x1080 (16:9 Full HD).
    #[default]
    Fhd1080p,
    /// 2560x1440 (16:9 QHD).
    Qhd1440p,
    /// 3840x2160 (16:9 4K UHD).
    Uhd4k,
    /// 2560x1080 (21:9 Ultrawide FHD).
    Ultrawide21x9Fhd,
    /// 3440x1440 (21:9 Ultrawide QHD).
    Ultrawide21x9,
    /// 5120x1440 (32:9 Super Ultrawide).
    Ultrawide32x9,
    /// Arbitrary bounded custom resolution.
    Custom { width: u32, height: u32 },
}

impl ViewportPreset {
    /// Returns the list of all built-in resolution presets.
    pub const fn standard_presets() -> &'static [Self] {
        &[
            Self::Hd720p,
            Self::Fhd1080p,
            Self::Qhd1440p,
            Self::Uhd4k,
            Self::Ultrawide21x9Fhd,
            Self::Ultrawide21x9,
            Self::Ultrawide32x9,
        ]
    }

    /// Parses a preset name (`720p`, `1080p`, `1440p`, `4k`, `21:9`, `21:9-fhd`, `32:9`)
    /// or custom `WxH` string (e.g. `1600x900`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        let norm = raw.trim().to_ascii_lowercase();
        match norm.as_str() {
            "720p" | "hd" | "1280x720" => Ok(Self::Hd720p),
            "1080p" | "fhd" | "1920x1080" => Ok(Self::Fhd1080p),
            "1440p" | "qhd" | "2560x1440" => Ok(Self::Qhd1440p),
            "4k" | "uhd" | "2160p" | "3840x2160" => Ok(Self::Uhd4k),
            "21:9-fhd" | "uw1080" | "2560x1080" => Ok(Self::Ultrawide21x9Fhd),
            "21:9" | "ultrawide" | "uw1440" | "3440x1440" => Ok(Self::Ultrawide21x9),
            "32:9" | "superwide" | "5120x1440" => Ok(Self::Ultrawide32x9),
            _ => {
                let Some((w_str, h_str)) = norm.split_once('x') else {
                    return Err(format!(
                        "unknown viewport preset '{raw}' (expected 720p, 1080p, 1440p, 4k, 21:9, 21:9-fhd, 32:9, or WxH)"
                    ));
                };
                let width = w_str
                    .parse::<u32>()
                    .map_err(|_| format!("invalid viewport width in '{raw}'"))?;
                let height = h_str
                    .parse::<u32>()
                    .map_err(|_| format!("invalid viewport height in '{raw}'"))?;
                Self::custom(width, height)
            }
        }
    }

    /// Constructs a validated custom viewport resolution.
    pub fn custom(width: u32, height: u32) -> Result<Self, String> {
        if !(MIN_VIEWPORT_WIDTH..=MAX_VIEWPORT_WIDTH).contains(&width) {
            return Err(format!(
                "viewport width {width} out of range ({MIN_VIEWPORT_WIDTH}..={MAX_VIEWPORT_WIDTH})"
            ));
        }
        if !(MIN_VIEWPORT_HEIGHT..=MAX_VIEWPORT_HEIGHT).contains(&height) {
            return Err(format!(
                "viewport height {height} out of range ({MIN_VIEWPORT_HEIGHT}..={MAX_VIEWPORT_HEIGHT})"
            ));
        }
        Ok(Self::Custom { width, height })
    }

    /// Physical pixel dimensions `(width, height)`.
    pub const fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Hd720p => (1280, 720),
            Self::Fhd1080p => (1920, 1080),
            Self::Qhd1440p => (2560, 1440),
            Self::Uhd4k => (3840, 2160),
            Self::Ultrawide21x9Fhd => (2560, 1080),
            Self::Ultrawide21x9 => (3440, 1440),
            Self::Ultrawide32x9 => (5120, 1440),
            Self::Custom { width, height } => (width, height),
        }
    }

    /// Canonical short identifier for CLI / JSON output.
    pub fn id(self) -> String {
        match self {
            Self::Hd720p => "720p".to_owned(),
            Self::Fhd1080p => "1080p".to_owned(),
            Self::Qhd1440p => "1440p".to_owned(),
            Self::Uhd4k => "4k".to_owned(),
            Self::Ultrawide21x9Fhd => "21:9-fhd".to_owned(),
            Self::Ultrawide21x9 => "21:9".to_owned(),
            Self::Ultrawide32x9 => "32:9".to_owned(),
            Self::Custom { width, height } => format!("{width}x{height}"),
        }
    }

    /// Human-readable aspect ratio classification.
    pub const fn aspect_label(self) -> &'static str {
        match self {
            Self::Hd720p | Self::Fhd1080p | Self::Qhd1440p | Self::Uhd4k => "16:9",
            Self::Ultrawide21x9Fhd | Self::Ultrawide21x9 => "21:9",
            Self::Ultrawide32x9 => "32:9",
            Self::Custom { .. } => "custom",
        }
    }
}

/// Viewport dimensions paired with a DPI scale factor.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ViewportConfig {
    pub preset: ViewportPreset,
    pub dpi_scale: f32,
}

impl Default for ViewportConfig {
    fn default() -> Self {
        Self {
            preset: ViewportPreset::Fhd1080p,
            dpi_scale: 1.0,
        }
    }
}

impl ViewportConfig {
    /// Creates a validated viewport configuration.
    pub fn new(preset: ViewportPreset, dpi_scale: f32) -> Result<Self, String> {
        if !dpi_scale.is_finite() || !(MIN_DPI_SCALE..=MAX_DPI_SCALE).contains(&dpi_scale) {
            return Err(format!(
                "DPI scale {dpi_scale} out of range ({MIN_DPI_SCALE}..={MAX_DPI_SCALE})"
            ));
        }
        Ok(Self { preset, dpi_scale })
    }

    /// Physical viewport size in pixels `(width, height)`.
    pub const fn physical_size(self) -> (u32, u32) {
        self.preset.dimensions()
    }

    /// CSS logical viewport size in pixels after dividing by `dpi_scale`.
    pub fn logical_size(self) -> (u32, u32) {
        let (pw, ph) = self.physical_size();
        let lw = ((pw as f64) / f64::from(self.dpi_scale)).round().max(1.0) as u32;
        let lh = ((ph as f64) / f64::from(self.dpi_scale)).round().max(1.0) as u32;
        (lw, lh)
    }

    /// Serializes the viewport state to JSON.
    pub fn to_json(self) -> String {
        let (pw, ph) = self.physical_size();
        let (lw, lh) = self.logical_size();
        format!(
            r#"{{"preset":{},"aspect":{},"physicalWidth":{},"physicalHeight":{},"logicalWidth":{},"logicalHeight":{},"dpiScale":{:.2}}}"#,
            json_quote(&self.preset.id()),
            json_quote(self.preset.aspect_label()),
            pw,
            ph,
            lw,
            lh,
            self.dpi_scale
        )
    }
}

/// Mouse button identifier for simulated input events.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

impl MouseButton {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "left" | "0" => Ok(Self::Left),
            "middle" | "1" => Ok(Self::Middle),
            "right" | "2" => Ok(Self::Right),
            "x1" | "back" | "3" => Ok(Self::X1),
            "x2" | "forward" | "4" => Ok(Self::X2),
            other => Err(format!("unknown mouse button '{other}'")),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
            Self::X1 => "x1",
            Self::X2 => "x2",
        }
    }
}

/// Gamepad / controller button identifier for input simulation.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ControllerButton {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Back,
    Start,
    LeftStick,
    RightStick,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

impl ControllerButton {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "a" | "cross" => Ok(Self::A),
            "b" | "circle" => Ok(Self::B),
            "x" | "square" => Ok(Self::X),
            "y" | "triangle" => Ok(Self::Y),
            "lb" | "l1" => Ok(Self::Lb),
            "rb" | "r1" => Ok(Self::Rb),
            "back" | "select" | "view" => Ok(Self::Back),
            "start" | "menu" | "options" => Ok(Self::Start),
            "ls" | "l3" | "left_stick" | "leftstick" => Ok(Self::LeftStick),
            "rs" | "r3" | "right_stick" | "rightstick" => Ok(Self::RightStick),
            "dpad_up" | "up" => Ok(Self::DPadUp),
            "dpad_down" | "down" => Ok(Self::DPadDown),
            "dpad_left" | "left" => Ok(Self::DPadLeft),
            "dpad_right" | "right" => Ok(Self::DPadRight),
            other => Err(format!("unknown controller button '{other}'")),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::B => "b",
            Self::X => "x",
            Self::Y => "y",
            Self::Lb => "lb",
            Self::Rb => "rb",
            Self::Back => "back",
            Self::Start => "start",
            Self::LeftStick => "left_stick",
            Self::RightStick => "right_stick",
            Self::DPadUp => "dpad_up",
            Self::DPadDown => "dpad_down",
            Self::DPadLeft => "dpad_left",
            Self::DPadRight => "dpad_right",
        }
    }
}

/// Gamepad / controller analog axis identifier.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ControllerAxis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
}

impl ControllerAxis {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "left_x" | "lx" => Ok(Self::LeftX),
            "left_y" | "ly" => Ok(Self::LeftY),
            "right_x" | "rx" => Ok(Self::RightX),
            "right_y" | "ry" => Ok(Self::RightY),
            "left_trigger" | "lt" | "l2" => Ok(Self::LeftTrigger),
            "right_trigger" | "rt" | "r2" => Ok(Self::RightTrigger),
            other => Err(format!("unknown controller axis '{other}'")),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LeftX => "left_x",
            Self::LeftY => "left_y",
            Self::RightX => "right_x",
            Self::RightY => "right_y",
            Self::LeftTrigger => "left_trigger",
            Self::RightTrigger => "right_trigger",
        }
    }
}

/// Simulated input event (keyboard, mouse, or controller) tested against NUI focus routing.
#[derive(Clone, Debug, PartialEq)]
pub enum SimulatedInputEvent {
    Key {
        key: String,
        code: String,
        pressed: bool,
        repeat: bool,
        shift: bool,
        ctrl: bool,
        alt: bool,
    },
    MouseMove {
        x: i32,
        y: i32,
    },
    MouseButton {
        button: MouseButton,
        pressed: bool,
        x: i32,
        y: i32,
    },
    MouseWheel {
        delta_x: f32,
        delta_y: f32,
    },
    ControllerButton {
        button: ControllerButton,
        pressed: bool,
    },
    ControllerAxis {
        axis: ControllerAxis,
        value: f32,
    },
}

impl SimulatedInputEvent {
    /// Returns a concise human-readable summary for logs and UI history.
    pub fn summary(&self) -> String {
        match self {
            Self::Key {
                key,
                pressed,
                shift,
                ctrl,
                alt,
                ..
            } => {
                let mut mods = String::new();
                if *ctrl {
                    mods.push_str("Ctrl+");
                }
                if *alt {
                    mods.push_str("Alt+");
                }
                if *shift {
                    mods.push_str("Shift+");
                }
                let verb = if *pressed { "down" } else { "up" };
                format!("key {verb}: {mods}{key}")
            }
            Self::MouseMove { x, y } => format!("mouse move: ({x}, {y})"),
            Self::MouseButton {
                button,
                pressed,
                x,
                y,
            } => {
                let verb = if *pressed { "down" } else { "up" };
                format!("mouse {} {verb} at ({x}, {y})", button.as_str())
            }
            Self::MouseWheel { delta_x, delta_y } => {
                format!("mouse wheel: ({delta_x:.1}, {delta_y:.1})")
            }
            Self::ControllerButton { button, pressed } => {
                let verb = if *pressed { "down" } else { "up" };
                format!("controller {} {verb}", button.as_str())
            }
            Self::ControllerAxis { axis, value } => {
                format!("controller {}={value:.2}", axis.as_str())
            }
        }
    }

    /// Serializes the input event as a JSON payload suitable for forwarding into NUI tests.
    pub fn to_json(&self) -> String {
        match self {
            Self::Key {
                key,
                code,
                pressed,
                repeat,
                shift,
                ctrl,
                alt,
            } => format!(
                r#"{{"kind":"key","key":{},"code":{},"pressed":{},"repeat":{},"shift":{},"ctrl":{},"alt":{}}}"#,
                json_quote(key),
                json_quote(code),
                pressed,
                repeat,
                shift,
                ctrl,
                alt
            ),
            Self::MouseMove { x, y } => {
                format!(r#"{{"kind":"mouse_move","x":{x},"y":{y}}}"#)
            }
            Self::MouseButton {
                button,
                pressed,
                x,
                y,
            } => format!(
                r#"{{"kind":"mouse_button","button":{},"pressed":{},"x":{x},"y":{y}}}"#,
                json_quote(button.as_str()),
                pressed
            ),
            Self::MouseWheel { delta_x, delta_y } => format!(
                r#"{{"kind":"mouse_wheel","deltaX":{delta_x:.2},"deltaY":{delta_y:.2}}}"#
            ),
            Self::ControllerButton { button, pressed } => format!(
                r#"{{"kind":"controller_button","button":{},"pressed":{}}}"#,
                json_quote(button.as_str()),
                pressed
            ),
            Self::ControllerAxis { axis, value } => {
                let clamped = value.clamp(-1.0, 1.0);
                format!(
                    r#"{{"kind":"controller_axis","axis":{},"value":{clamped:.3}}}"#,
                    json_quote(axis.as_str())
                )
            }
        }
    }
}

/// Destination computed by live [`NuiFocusState`] routing rules for a simulated input event.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum InputRouteTarget {
    /// Event is consumed exclusively by the focused NUI frame.
    NuiOnly,
    /// Event passes directly to the game engine (NUI unfocused or cursor disabled for mouse).
    GameOnly,
    /// Event is delivered to NUI AND passes through to the game (`SetNuiFocusKeepInput(true)`).
    NuiAndGame,
    /// `Shift+Escape` intercepted by the host to forcefully release NUI focus and arm lockout.
    EmergencyFocusRelease,
}

impl InputRouteTarget {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NuiOnly => "nui_only",
            Self::GameOnly => "game_only",
            Self::NuiAndGame => "nui_and_game",
            Self::EmergencyFocusRelease => "emergency_focus_release",
        }
    }
}

/// Recorded simulated input event along with its routing outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct InputEventRecord {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub event: SimulatedInputEvent,
    pub route: InputRouteTarget,
    pub focus_before: NuiFocusState,
    pub focus_after: NuiFocusState,
}

impl InputEventRecord {
    pub fn to_json(&self) -> String {
        format!(
            r#"{{"seq":{},"timestampMs":{},"summary":{},"route":{},"event":{},"hasFocusAfter":{},"hasCursorAfter":{},"keepInputAfter":{}}}"#,
            self.seq,
            self.timestamp_ms,
            json_quote(&self.event.summary()),
            json_quote(self.route.as_str()),
            self.event.to_json(),
            self.focus_after.has_focus,
            self.focus_after.has_cursor,
            self.focus_after.keep_input
        )
    }
}

/// Severity classification for captured workbench console and runtime error entries.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ConsoleLevel {
    Log,
    Info,
    Warn,
    Error,
    CspViolation,
    NetworkBlocked,
}

impl ConsoleLevel {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "info" => Self::Info,
            "warn" | "warning" => Self::Warn,
            "error" | "exception" => Self::Error,
            "csp" | "csp_violation" => Self::CspViolation,
            "network_blocked" | "network" => Self::NetworkBlocked,
            _ => Self::Log,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::CspViolation => "csp_violation",
            Self::NetworkBlocked => "network_blocked",
        }
    }
}

/// Single captured console or error entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsoleEntry {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub level: ConsoleLevel,
    pub source: String,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<u32>,
}

impl ConsoleEntry {
    pub fn to_json(&self) -> String {
        let file_json = match &self.file {
            Some(f) => json_quote(f),
            None => "null".to_owned(),
        };
        let line_json = match self.line {
            Some(n) => n.to_string(),
            None => "null".to_owned(),
        };
        format!(
            r#"{{"seq":{},"timestampMs":{},"level":{},"source":{},"message":{},"file":{},"line":{}}}"#,
            self.seq,
            self.timestamp_ms,
            json_quote(self.level.as_str()),
            json_quote(&self.source),
            json_quote(&self.message),
            file_json,
            line_json
        )
    }
}

/// Configurable simulated latency and timeout parameters for callback testing.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct LatencyConfig {
    /// Base simulated round-trip latency in milliseconds (`0..=MAX_LATENCY_MS`).
    pub default_latency_ms: u64,
    /// Timeout threshold in milliseconds; callbacks whose effective latency exceeds this time out.
    pub default_timeout_ms: u64,
    /// Optional deterministic jitter spread in milliseconds (`0..=MAX_LATENCY_MS`).
    pub jitter_ms: u64,
}

impl Default for LatencyConfig {
    fn default() -> Self {
        Self {
            default_latency_ms: 0,
            default_timeout_ms: DEFAULT_TIMEOUT_MS,
            jitter_ms: 0,
        }
    }
}

impl LatencyConfig {
    pub fn validate(&self) -> Result<(), NuiError> {
        if self.default_latency_ms > MAX_LATENCY_MS {
            return Err(NuiError::InvalidPayload(format!(
                "default_latency_ms {} exceeds maximum {} ms",
                self.default_latency_ms, MAX_LATENCY_MS
            )));
        }
        if self.default_timeout_ms == 0 || self.default_timeout_ms > MAX_LATENCY_MS * 2 {
            return Err(NuiError::InvalidPayload(format!(
                "default_timeout_ms {} out of range (1..={})",
                self.default_timeout_ms,
                MAX_LATENCY_MS * 2
            )));
        }
        if self.jitter_ms > MAX_LATENCY_MS {
            return Err(NuiError::InvalidPayload(format!(
                "jitter_ms {} exceeds maximum {} ms",
                self.jitter_ms, MAX_LATENCY_MS
            )));
        }
        Ok(())
    }

    /// Computes effective latency using deterministic sequence-derived jitter so runs are reproducible.
    pub fn effective_latency_ms(&self, override_ms: Option<u64>, seq: u64) -> u64 {
        let base = override_ms.unwrap_or(self.default_latency_ms);
        if self.jitter_ms == 0 {
            return base;
        }
        // Deterministic Fibonacci hashing step in [0, jitter_ms].
        let mixed = seq.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
        let offset = mixed % (self.jitter_ms.saturating_add(1));
        base.saturating_add(offset)
    }

    pub fn to_json(&self) -> String {
        format!(
            r#"{{"defaultLatencyMs":{},"defaultTimeoutMs":{},"jitterMs":{}}}"#,
            self.default_latency_ms, self.default_timeout_ms, self.jitter_ms
        )
    }
}

/// Declarative mock response rule for a named NUI callback.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MockCallbackRule {
    pub callback: String,
    pub response_json: String,
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub force_timeout: bool,
    pub description: String,
}

impl MockCallbackRule {
    /// Creates a successful mock rule returning `response_json` immediately (or at default latency).
    pub fn ok(callback: impl Into<String>, response_json: impl Into<String>) -> Self {
        Self {
            callback: callback.into(),
            response_json: response_json.into(),
            ok: true,
            latency_ms: None,
            force_timeout: false,
            description: String::new(),
        }
    }

    /// Validates callback name, JSON framing, XSS safety, and latency bounds.
    pub fn validate(&self) -> Result<(), NuiError> {
        validate_callback_name(&self.callback)?;
        validate_nui_json_payload(&self.response_json)?;
        if contains_xss_or_unsafe_script(&self.response_json) {
            return Err(NuiError::InvalidPayload(
                "rejected potential XSS/script injection in mock callback response".to_owned(),
            ));
        }
        if let Some(ms) = self.latency_ms
            && ms > MAX_LATENCY_MS
        {
            return Err(NuiError::InvalidPayload(format!(
                "mock latency_ms {ms} exceeds maximum {MAX_LATENCY_MS} ms"
            )));
        }
        Ok(())
    }

    pub fn to_json(&self) -> String {
        let lat_json = match self.latency_ms {
            Some(ms) => ms.to_string(),
            None => "null".to_owned(),
        };
        format!(
            r#"{{"callback":{},"responseJson":{},"ok":{},"latencyMs":{},"forceTimeout":{},"description":{}}}"#,
            json_quote(&self.callback),
            json_quote(&self.response_json),
            self.ok,
            lat_json,
            self.force_timeout,
            json_quote(&self.description)
        )
    }
}

/// Lifecycle outcome for an inspected NUI callback invocation.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CallbackStatus {
    /// Delayed by simulated latency and awaiting clock advancement.
    Pending,
    /// Completed with `ok = true`.
    Completed,
    /// Completed with `ok = false` (mocked error response).
    MockError,
    /// Exceeded configured timeout or forced timeout rule.
    TimedOut,
    /// Rejected at security boundary (origin, callback name, JSON, XSS, or RP policy).
    Rejected,
    /// No mock rule or host callback handler registered for this callback name.
    Unmocked,
}

impl CallbackStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Completed => "completed",
            Self::MockError => "mock_error",
            Self::TimedOut => "timed_out",
            Self::Rejected => "rejected",
            Self::Unmocked => "unmocked",
        }
    }
}

/// Detailed inspector record for a single JS->Host NUI callback call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallbackInspectionRecord {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub completed_at_ms: Option<u64>,
    pub resource: String,
    pub callback: String,
    pub req_id: u64,
    pub request_json: String,
    pub response_json: Option<String>,
    pub status: CallbackStatus,
    pub simulated_latency_ms: u64,
    pub timeout_ms: u64,
    pub mock_matched: bool,
}

impl CallbackInspectionRecord {
    pub fn to_json(&self) -> String {
        let completed_json = match self.completed_at_ms {
            Some(v) => v.to_string(),
            None => "null".to_owned(),
        };
        let resp_json = match &self.response_json {
            Some(r) => json_quote(r),
            None => "null".to_owned(),
        };
        format!(
            r#"{{"seq":{},"timestampMs":{},"completedAtMs":{},"resource":{},"callback":{},"reqId":{},"requestJson":{},"responseJson":{},"status":{},"simulatedLatencyMs":{},"timeoutMs":{},"mockMatched":{}}}"#,
            self.seq,
            self.timestamp_ms,
            completed_json,
            json_quote(&self.resource),
            json_quote(&self.callback),
            self.req_id,
            json_quote(&self.request_json),
            resp_json,
            json_quote(self.status.as_str()),
            self.simulated_latency_ms,
            self.timeout_ms,
            self.mock_matched
        )
    }
}

/// Delayed reply waiting for simulated latency or timeout expiration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingCallbackReply {
    pub record_seq: u64,
    pub deliver_at_ms: u64,
    pub resource: String,
    pub callback: String,
    pub req_id: u64,
    pub ok: bool,
    pub response_json: String,
    pub final_status: CallbackStatus,
}

/// Recorded outbound `SendNUIMessage` event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MessageHistoryRecord {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub resource: String,
    pub payload_json: String,
}

impl MessageHistoryRecord {
    pub fn to_json(&self) -> String {
        format!(
            r#"{{"seq":{},"timestampMs":{},"resource":{},"payloadJson":{}}}"#,
            self.seq,
            self.timestamp_ms,
            json_quote(&self.resource),
            json_quote(&self.payload_json)
        )
    }
}

/// Per-asset audit result verifying exact parity with live `VirtualHostMapper` & strict CSP.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetAuditEntry {
    pub rel_path: String,
    pub content_type: &'static str,
    pub csp_header: &'static str,
    pub blake3_hex: String,
    pub size_bytes: usize,
    pub audit_error: Option<String>,
}

impl AssetAuditEntry {
    pub fn to_json(&self) -> String {
        let err_json = match &self.audit_error {
            Some(e) => json_quote(e),
            None => "null".to_owned(),
        };
        format!(
            r#"{{"relPath":{},"contentType":{},"cspHeader":{},"blake3Hex":{},"sizeBytes":{},"auditError":{}}}"#,
            json_quote(&self.rel_path),
            json_quote(self.content_type),
            json_quote(self.csp_header),
            json_quote(&self.blake3_hex),
            self.size_bytes,
            err_json
        )
    }
}

/// Summary returned after reloading a resource bundle from disk.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReloadReport {
    pub reload_count: u64,
    pub resource_name: String,
    pub files_audited: usize,
    pub csp_errors: Vec<String>,
    pub changed_files: Vec<String>,
    pub frame_rev: u64,
}

impl ReloadReport {
    pub fn is_clean(&self) -> bool {
        self.csp_errors.is_empty()
    }

    pub fn to_json(&self) -> String {
        let errs = json_string_array(&self.csp_errors);
        let changed = json_string_array(&self.changed_files);
        format!(
            r#"{{"reloadCount":{},"resourceName":{},"filesAudited":{},"cspErrors":{},"changedFiles":{},"frameRev":{}}}"#,
            self.reload_count,
            json_quote(&self.resource_name),
            self.files_audited,
            errs,
            changed,
            self.frame_rev
        )
    }
}

/// Stateful Visual NUI Workbench session owning a target resource bundle, a live-parity
/// [`NuiManager`], viewport/DPI state, focus & input simulation, mock callback rules,
/// latency/timeout scheduler, callback inspector, and console capture.
pub struct WorkbenchSession {
    resource_dir: PathBuf,
    resource_name: String,
    nui_page: String,
    nui_layer: NuiLayer,
    bundles: Arc<RwLock<BTreeMap<String, ResourceBundle>>>,
    nui: NuiManager,
    viewport: ViewportConfig,
    latency: LatencyConfig,
    mocks: BTreeMap<String, MockCallbackRule>,
    console: VecDeque<ConsoleEntry>,
    callback_log: VecDeque<CallbackInspectionRecord>,
    pending_replies: VecDeque<PendingCallbackReply>,
    message_history: VecDeque<MessageHistoryRecord>,
    input_history: VecDeque<InputEventRecord>,
    file_hashes: BTreeMap<String, String>,
    last_audit: Vec<AssetAuditEntry>,
    reload_count: u64,
    clock_ms: u64,
    focus_lockout_until_ms: Option<u64>,
    next_console_seq: u64,
    next_callback_seq: u64,
    next_message_seq: u64,
    next_input_seq: u64,
}

impl WorkbenchSession {
    /// Opens a resource directory in the NUI Workbench, validating its `resource.toml`,
    /// mounting its declared `[nui].page` with exact live virtual-host URL & CSP parity,
    /// and auditing every declared `FileKind::NuiFile` asset.
    pub fn open(resource_dir: &Path) -> Result<Self, NuiError> {
        let bundle = ResourceBundle::load_from_dir(resource_dir).map_err(|err| {
            NuiError::InvalidPayload(format!(
                "failed to load resource at '{}': {err}",
                resource_dir.display()
            ))
        })?;
        let resource_name = bundle.manifest.resource.name.clone();
        let nui_page = bundle
            .manifest
            .nui
            .page
            .clone()
            .or_else(|| bundle.manifest.nui.loadscreen.clone())
            .ok_or_else(|| {
                NuiError::AssetNotFound(format!(
                    "resource '{resource_name}' does not declare [nui].page or [nui].loadscreen in resource.toml"
                ))
            })?;
        let nui_layer = if bundle.manifest.nui.page.is_none()
            && bundle.manifest.nui.loadscreen.is_some()
            && bundle.manifest.nui.layer == NuiLayer::Modal
        {
            NuiLayer::Loading
        } else {
            bundle.manifest.nui.layer
        };
        let file_hashes = snapshot_bundle_hashes(&bundle);

        let mut map = BTreeMap::new();
        map.insert(resource_name.clone(), bundle);
        let bundles = Arc::new(RwLock::new(map));

        let mut nui = NuiManager::new_headless();
        let viewport = ViewportConfig::default();
        let (pw, ph) = viewport.physical_size();
        nui.resize(pw, ph);

        let page_url = format!("{VIRTUAL_HOST_PREFIX}{resource_name}/{nui_page}");
        nui.mount_frame(&resource_name, &page_url, nui_layer)?;

        let mut session = Self {
            resource_dir: resource_dir.to_path_buf(),
            resource_name,
            nui_page,
            nui_layer,
            bundles,
            nui,
            viewport,
            latency: LatencyConfig::default(),
            mocks: BTreeMap::new(),
            console: VecDeque::with_capacity(64),
            callback_log: VecDeque::with_capacity(64),
            pending_replies: VecDeque::with_capacity(16),
            message_history: VecDeque::with_capacity(64),
            input_history: VecDeque::with_capacity(64),
            file_hashes,
            last_audit: Vec::new(),
            reload_count: 0,
            clock_ms: 0,
            focus_lockout_until_ms: None,
            next_console_seq: 1,
            next_callback_seq: 1,
            next_message_seq: 1,
            next_input_seq: 1,
        };

        let (audit_entries, csp_errors) = session.audit_current_bundle();
        session.last_audit = audit_entries;
        for err in csp_errors {
            session.record_console(
                ConsoleLevel::CspViolation,
                "csp-audit",
                err,
                None,
                None,
            );
        }
        session.record_console(
            ConsoleLevel::Info,
            "workbench",
            format!(
                "Loaded '{}' ({}) at {}x{} ({:.0}% DPI)",
                session.resource_name,
                session.nui_page,
                pw,
                ph,
                session.viewport.dpi_scale * 100.0
            ),
            None,
            None,
        );

        Ok(session)
    }

    /// Returns a live [`AssetResolver`] backed by [`VirtualHostMapper::resolve_bundle_map`],
    /// guaranteeing 100% identical virtual-host resolution, BLAKE3 checking, and strict CSP
    /// enforcement between the Workbench and the in-game WebView2 NUI overlay.
    pub fn asset_resolver(&self) -> AssetResolver {
        let bundles = Arc::clone(&self.bundles);
        Arc::new(move |url: &str| {
            let guard = bundles.read().map_err(|_| {
                NuiError::InvalidPayload("workbench bundle lock poisoned".to_owned())
            })?;
            VirtualHostMapper::resolve_bundle_map(&guard, url)
        })
    }

    /// Resolves a `https://americasm-nui.local/*` URL through the live [`VirtualHostMapper`].
    pub fn resolve_asset(&self, url: &str) -> Result<VirtualAssetResponse, NuiError> {
        let guard = self.bundles.read().map_err(|_| {
            NuiError::InvalidPayload("workbench bundle lock poisoned".to_owned())
        })?;
        VirtualHostMapper::resolve_bundle_map(&guard, url)
    }

    /// Attaches the existing Windows WebView2 live compositor backend ([`NuiManager::try_attach_live_webview2`])
    /// to `parent_hwnd` using this workbench's live-reloading [`AssetResolver`].
    /// Falls back cleanly to headless mode if WebView2 is absent or `parent_hwnd == 0`.
    pub fn attach_live_webview2(&mut self, parent_hwnd: usize, user_data_folder: PathBuf) -> bool {
        let resolver = self.asset_resolver();
        let attached = self
            .nui
            .try_attach_live_webview2(parent_hwnd, user_data_folder, resolver);
        let detail = self.nui.last_attach_detail().to_owned();
        self.record_console(
            if attached {
                ConsoleLevel::Info
            } else {
                ConsoleLevel::Warn
            },
            "webview2",
            format!("WebView2 attach={attached}: {detail}"),
            None,
            None,
        );
        attached
    }

    /// Detaches any active live WebView2 bridge without blocking.
    pub fn detach_live_webview2(&mut self) {
        self.nui.detach_live_webview2();
    }

    pub fn resource_dir(&self) -> &Path {
        &self.resource_dir
    }

    pub fn resource_name(&self) -> &str {
        &self.resource_name
    }

    pub fn nui_page(&self) -> &str {
        &self.nui_page
    }

    pub fn nui_page_url(&self) -> String {
        format!(
            "{VIRTUAL_HOST_PREFIX}{}/{}",
            self.resource_name, self.nui_page
        )
    }

    pub fn nui_layer(&self) -> NuiLayer {
        self.nui_layer
    }

    pub fn nui_manager(&self) -> &NuiManager {
        &self.nui
    }

    pub fn nui_manager_mut(&mut self) -> &mut NuiManager {
        &mut self.nui
    }

    pub fn viewport(&self) -> ViewportConfig {
        self.viewport
    }

    pub fn latency_config(&self) -> LatencyConfig {
        self.latency
    }

    pub fn clock_ms(&self) -> u64 {
        self.clock_ms
    }

    pub fn reload_count(&self) -> u64 {
        self.reload_count
    }

    pub fn last_audit(&self) -> &[AssetAuditEntry] {
        &self.last_audit
    }

    pub fn audit_error_count(&self) -> usize {
        self.last_audit
            .iter()
            .filter(|entry| entry.audit_error.is_some())
            .count()
    }

    pub fn console_entries(&self) -> &VecDeque<ConsoleEntry> {
        &self.console
    }

    pub fn callback_records(&self) -> &VecDeque<CallbackInspectionRecord> {
        &self.callback_log
    }

    pub fn pending_reply_count(&self) -> usize {
        self.pending_replies.len()
    }

    pub fn message_history(&self) -> &VecDeque<MessageHistoryRecord> {
        &self.message_history
    }

    pub fn input_history(&self) -> &VecDeque<InputEventRecord> {
        &self.input_history
    }

    pub fn mock_rules(&self) -> &BTreeMap<String, MockCallbackRule> {
        &self.mocks
    }

    /// Updates viewport resolution preset and DPI scale, forwarding physical dimensions to [`NuiManager::resize`].
    pub fn set_viewport(&mut self, viewport: ViewportConfig) {
        self.viewport = viewport;
        let (pw, ph) = viewport.physical_size();
        self.nui.resize(pw, ph);
        self.record_console(
            ConsoleLevel::Info,
            "viewport",
            format!(
                "Viewport set to {} ({}x{}, DPI {:.0}%)",
                viewport.preset.id(),
                pw,
                ph,
                viewport.dpi_scale * 100.0
            ),
            None,
            None,
        );
    }

    /// Sets simulated NUI focus, cursor, and `keep_input` state for the target resource.
    ///
    /// Returns `false` if focus acquisition was suppressed by an active `Shift+Esc` emergency
    /// focus lockout (`EMERGENCY_FOCUS_LOCKOUT`).
    pub fn set_focus(&mut self, has_focus: bool, has_cursor: bool, keep_input: bool) -> bool {
        if (has_focus || has_cursor)
            && self
                .focus_lockout_until_ms
                .is_some_and(|until| self.clock_ms < until)
        {
            self.record_console(
                ConsoleLevel::Warn,
                "focus",
                "Focus grant ignored during Shift+Esc emergency lockout window",
                None,
                None,
            );
            return false;
        }
        let res = self.resource_name.clone();
        self.nui.set_nui_focus_for(&res, has_focus, has_cursor);
        if has_focus || has_cursor {
            self.nui.set_nui_focus_keep_input(keep_input);
        } else {
            self.nui.set_nui_focus_keep_input(false);
        }
        true
    }

    /// Simulates the user pressing `Shift+Esc`: immediately releases focus/cursor/keep_input
    /// and starts the 10-second [`EMERGENCY_FOCUS_LOCKOUT`] window.
    pub fn emergency_release_focus(&mut self) {
        self.nui.emergency_release_focus();
        let lockout_ms = EMERGENCY_FOCUS_LOCKOUT.as_millis() as u64;
        self.focus_lockout_until_ms = Some(self.clock_ms.saturating_add(lockout_ms));
        self.record_console(
            ConsoleLevel::Warn,
            "focus",
            format!(
                "Shift+Esc emergency focus release triggered (lockout {}ms)",
                lockout_ms
            ),
            None,
            None,
        );
    }

    /// Returns remaining emergency focus lockout milliseconds (0 if inactive).
    pub fn focus_lockout_remaining_ms(&self) -> u64 {
        self.focus_lockout_until_ms
            .map_or(0, |until| until.saturating_sub(self.clock_ms))
    }

    /// Simulates a keyboard, mouse, or controller input event and computes its exact routing
    /// using live [`NuiFocusState`] rules.
    pub fn simulate_input(&mut self, event: SimulatedInputEvent) -> InputEventRecord {
        let focus_before = self.nui.focus();
        let route = match &event {
            SimulatedInputEvent::Key {
                key,
                pressed: true,
                shift: true,
                ..
            } if key.eq_ignore_ascii_case("escape") || key.eq_ignore_ascii_case("esc") => {
                self.emergency_release_focus();
                InputRouteTarget::EmergencyFocusRelease
            }
            SimulatedInputEvent::Key { .. }
            | SimulatedInputEvent::ControllerButton { .. }
            | SimulatedInputEvent::ControllerAxis { .. } => {
                if focus_before.should_route_keyboard_to_nui() {
                    if focus_before.should_pass_input_to_game() {
                        InputRouteTarget::NuiAndGame
                    } else {
                        InputRouteTarget::NuiOnly
                    }
                } else {
                    InputRouteTarget::GameOnly
                }
            }
            SimulatedInputEvent::MouseMove { .. }
            | SimulatedInputEvent::MouseButton { .. }
            | SimulatedInputEvent::MouseWheel { .. } => {
                if focus_before.should_route_mouse_to_nui() {
                    if focus_before.should_pass_input_to_game() {
                        InputRouteTarget::NuiAndGame
                    } else {
                        InputRouteTarget::NuiOnly
                    }
                } else {
                    InputRouteTarget::GameOnly
                }
            }
        };

        let focus_after = self.nui.focus();
        let seq = self.next_input_seq;
        self.next_input_seq = self.next_input_seq.saturating_add(1);
        let rec = InputEventRecord {
            seq,
            timestamp_ms: self.clock_ms,
            event,
            route,
            focus_before,
            focus_after,
        };
        while self.input_history.len() >= MAX_INPUT_HISTORY {
            self.input_history.pop_front();
        }
        self.input_history.push_back(rec.clone());
        rec
    }

    /// Sends a simulated game `SendNUIMessage` JSON payload to the resource frame,
    /// enforcing live payload size, JSON framing, and XSS validation rules.
    pub fn send_nui_message(&mut self, json_payload: &str) -> Result<MessageHistoryRecord, NuiError> {
        if let Err(err) = validate_nui_json_payload(json_payload) {
            self.record_console(
                ConsoleLevel::Error,
                "send-nui-message",
                format!("Rejected SendNUIMessage payload: {err}"),
                None,
                None,
            );
            return Err(err);
        }
        if contains_xss_or_unsafe_script(json_payload) {
            let err = NuiError::InvalidPayload(
                "rejected potential XSS/script injection in SendNUIMessage payload".to_owned(),
            );
            self.record_console(
                ConsoleLevel::CspViolation,
                "send-nui-message",
                err.to_string(),
                None,
                None,
            );
            return Err(err);
        }

        let res = self.resource_name.clone();
        self.nui.send_nui_message_to(&res, json_payload)?;

        let seq = self.next_message_seq;
        self.next_message_seq = self.next_message_seq.saturating_add(1);
        let rec = MessageHistoryRecord {
            seq,
            timestamp_ms: self.clock_ms,
            resource: res,
            payload_json: json_payload.to_owned(),
        };
        while self.message_history.len() >= MAX_MESSAGE_HISTORY {
            self.message_history.pop_front();
        }
        self.message_history.push_back(rec.clone());
        Ok(rec)
    }

    /// Configures simulated callback latency, timeout, and jitter bounds.
    pub fn set_latency_config(&mut self, config: LatencyConfig) -> Result<(), NuiError> {
        config.validate()?;
        self.latency = config;
        Ok(())
    }

    /// Inserts or replaces a mock callback rule.
    pub fn upsert_mock(&mut self, rule: MockCallbackRule) -> Result<(), NuiError> {
        rule.validate()?;
        if !self.mocks.contains_key(&rule.callback) && self.mocks.len() >= MAX_MOCK_RULES {
            return Err(NuiError::InvalidPayload(format!(
                "maximum mock callback rules ({MAX_MOCK_RULES}) reached"
            )));
        }
        self.mocks.insert(rule.callback.clone(), rule);
        Ok(())
    }

    /// Removes a mock callback rule by callback name.
    pub fn remove_mock(&mut self, callback: &str) -> bool {
        self.mocks.remove(callback).is_some()
    }

    /// Loads one or more mock callback rules from a JSON array string.
    pub fn load_mocks_from_json(&mut self, json: &str) -> Result<usize, NuiError> {
        let rules = parse_mock_rules_json(json)?;
        let mut count = 0usize;
        for rule in rules {
            self.upsert_mock(rule)?;
            count += 1;
        }
        Ok(count)
    }

    /// Dispatches an inbound JS->Host NUI callback through exact live security validation,
    /// mock rule lookup (with `NuiManager` callback fallback), latency scheduling, and timeout
    /// simulation, recording the result in the bounded Callback Inspector.
    pub fn dispatch_callback(
        &mut self,
        origin: &str,
        callback: &str,
        req_id: u64,
        payload_json: &str,
    ) -> Result<CallbackInspectionRecord, NuiError> {
        let seq = self.next_callback_seq;
        self.next_callback_seq = self.next_callback_seq.saturating_add(1);

        // Enforce exact live NUI bridge security & RP-policy boundary (even when mocks exist).
        let validation: Result<(), NuiError> = (|| {
            validate_nui_origin(origin)?;
            validate_callback_name(callback)?;
            validate_nui_json_payload(payload_json)?;
            if contains_xss_or_unsafe_script(payload_json) {
                return Err(NuiError::InvalidPayload(
                    "rejected potential XSS/script injection in NUI callback payload".to_owned(),
                ));
            }
            let rp = self.nui.rp_policy();
            if callback == "character:create" && rp.character_locked {
                return Err(NuiError::RpPolicyDenied(
                    "character is already permanently locked".to_owned(),
                ));
            }
            if callback == "shop:applyClothing"
                && !matches!(
                    rp.active_shop_zone,
                    Some((_, americasm_proto::ShopKind::Clothing))
                )
            {
                return Err(NuiError::RpPolicyDenied(
                    "clothing edits require a server-verified Clothing Store zone".to_owned(),
                ));
            }
            if callback == "shop:applyBarber"
                && !matches!(
                    rp.active_shop_zone,
                    Some((_, americasm_proto::ShopKind::Barber))
                )
            {
                return Err(NuiError::RpPolicyDenied(
                    "barber edits require a server-verified Barber Shop zone".to_owned(),
                ));
            }
            Ok(())
        })();

        if let Err(err) = validation {
            let rec = CallbackInspectionRecord {
                seq,
                timestamp_ms: self.clock_ms,
                completed_at_ms: Some(self.clock_ms),
                resource: self.resource_name.clone(),
                callback: callback.to_owned(),
                req_id,
                request_json: payload_json.to_owned(),
                response_json: Some(format!(r#"{{"error":{}}}"#, json_quote(&err.to_string()))),
                status: CallbackStatus::Rejected,
                simulated_latency_ms: 0,
                timeout_ms: self.latency.default_timeout_ms,
                mock_matched: false,
            };
            self.push_callback_record(rec);
            self.record_console(
                ConsoleLevel::CspViolation,
                "callback-bridge",
                format!("Rejected callback '{callback}': {err}"),
                None,
                None,
            );
            return Err(err);
        }

        let timeout_ms = self.latency.default_timeout_ms;
        let mock_opt = self.mocks.get(callback).cloned();
        let (mock_matched, effective_latency_ms, force_timeout, resolved_ok, resolved_json, final_status) =
            if let Some(rule) = mock_opt {
                let lat = self.latency.effective_latency_ms(rule.latency_ms, seq);
                let timed_out = rule.force_timeout || lat > timeout_ms;
                if timed_out {
                    (
                        true,
                        if rule.force_timeout {
                            rule.latency_ms.map_or(timeout_ms, |m| m.min(timeout_ms))
                        } else {
                            lat
                        },
                        true,
                        false,
                        format!(
                            r#"{{"error":"callback timed out","callback":{},"timeoutMs":{timeout_ms}}}"#,
                            json_quote(callback)
                        ),
                        CallbackStatus::TimedOut,
                    )
                } else {
                    let st = if rule.ok {
                        CallbackStatus::Completed
                    } else {
                        CallbackStatus::MockError
                    };
                    (true, lat, false, rule.ok, rule.response_json, st)
                }
            } else {
                // Fall back to any real host/resource callback registered on NuiManager.
                let lat = self.latency.effective_latency_ms(None, seq);
                let timed_out = lat > timeout_ms;
                match self.nui.dispatch_incoming_callback_from(
                    Some(&self.resource_name),
                    origin,
                    callback,
                    payload_json,
                ) {
                    Ok(reply) if !timed_out => {
                        (false, lat, false, true, reply, CallbackStatus::Completed)
                    }
                    Ok(_) => (
                        false,
                        lat,
                        true,
                        false,
                        format!(
                            r#"{{"error":"callback timed out","callback":{},"timeoutMs":{timeout_ms}}}"#,
                            json_quote(callback)
                        ),
                        CallbackStatus::TimedOut,
                    ),
                    Err(NuiError::UnknownCallback(_)) => (
                        false,
                        lat,
                        false,
                        false,
                        format!(
                            r#"{{"error":"unmocked callback","callback":{}}}"#,
                            json_quote(callback)
                        ),
                        CallbackStatus::Unmocked,
                    ),
                    Err(err) => {
                        let rec = CallbackInspectionRecord {
                            seq,
                            timestamp_ms: self.clock_ms,
                            completed_at_ms: Some(self.clock_ms),
                            resource: self.resource_name.clone(),
                            callback: callback.to_owned(),
                            req_id,
                            request_json: payload_json.to_owned(),
                            response_json: Some(format!(
                                r#"{{"error":{}}}"#,
                                json_quote(&err.to_string())
                            )),
                            status: CallbackStatus::Rejected,
                            simulated_latency_ms: 0,
                            timeout_ms,
                            mock_matched: false,
                        };
                        self.push_callback_record(rec);
                        self.record_console(
                            ConsoleLevel::Error,
                            "callback-bridge",
                            format!("Callback '{callback}' denied: {err}"),
                            None,
                            None,
                        );
                        return Err(err);
                    }
                }
            };

        let delay_ms = if force_timeout {
            timeout_ms.min(effective_latency_ms)
        } else {
            effective_latency_ms
        };

        if delay_ms == 0 {
            let _ = self.nui.reply_to_callback(
                &self.resource_name,
                req_id,
                resolved_ok,
                &resolved_json,
            );
            if matches!(final_status, CallbackStatus::TimedOut | CallbackStatus::Unmocked) {
                self.record_console(
                    ConsoleLevel::Warn,
                    "callback-inspector",
                    format!(
                        "Callback '{callback}' (reqId={req_id}) finished with status={}",
                        final_status.as_str()
                    ),
                    None,
                    None,
                );
            }
            let rec = CallbackInspectionRecord {
                seq,
                timestamp_ms: self.clock_ms,
                completed_at_ms: Some(self.clock_ms),
                resource: self.resource_name.clone(),
                callback: callback.to_owned(),
                req_id,
                request_json: payload_json.to_owned(),
                response_json: Some(resolved_json),
                status: final_status,
                simulated_latency_ms: effective_latency_ms,
                timeout_ms,
                mock_matched,
            };
            self.push_callback_record(rec.clone());
            return Ok(rec);
        }

        // Schedule delayed reply for deterministic virtual clock or wall-clock flushing.
        let deliver_at_ms = self.clock_ms.saturating_add(delay_ms);
        while self.pending_replies.len() >= MAX_PENDING_CALLBACK_REPLIES {
            self.pending_replies.pop_front();
        }
        self.pending_replies.push_back(PendingCallbackReply {
            record_seq: seq,
            deliver_at_ms,
            resource: self.resource_name.clone(),
            callback: callback.to_owned(),
            req_id,
            ok: resolved_ok,
            response_json: resolved_json,
            final_status,
        });

        let rec = CallbackInspectionRecord {
            seq,
            timestamp_ms: self.clock_ms,
            completed_at_ms: None,
            resource: self.resource_name.clone(),
            callback: callback.to_owned(),
            req_id,
            request_json: payload_json.to_owned(),
            response_json: None,
            status: CallbackStatus::Pending,
            simulated_latency_ms: effective_latency_ms,
            timeout_ms,
            mock_matched,
        };
        self.push_callback_record(rec.clone());
        Ok(rec)
    }

    /// Advances the workbench clock by `delta_ms` and delivers all due delayed callback replies.
    pub fn advance_clock_ms(&mut self, delta_ms: u64) -> Vec<CallbackInspectionRecord> {
        let target = self.clock_ms.saturating_add(delta_ms);
        self.flush_due_replies_at(target)
    }

    /// Sets the workbench clock monotonically to `now_ms` and delivers any replies with `deliver_at_ms <= now_ms`.
    pub fn flush_due_replies_at(&mut self, now_ms: u64) -> Vec<CallbackInspectionRecord> {
        if now_ms > self.clock_ms {
            self.clock_ms = now_ms;
        }
        if self
            .focus_lockout_until_ms
            .is_some_and(|until| self.clock_ms >= until)
        {
            self.focus_lockout_until_ms = None;
        }

        let mut remaining = VecDeque::with_capacity(self.pending_replies.len());
        let mut due = Vec::new();
        while let Some(pending) = self.pending_replies.pop_front() {
            if pending.deliver_at_ms <= self.clock_ms {
                due.push(pending);
            } else {
                remaining.push_back(pending);
            }
        }
        self.pending_replies = remaining;

        let mut completed = Vec::with_capacity(due.len());
        for item in due {
            let _ = self.nui.reply_to_callback(
                &item.resource,
                item.req_id,
                item.ok,
                &item.response_json,
            );
            if matches!(
                item.final_status,
                CallbackStatus::TimedOut | CallbackStatus::Unmocked
            ) {
                self.record_console(
                    ConsoleLevel::Warn,
                    "callback-inspector",
                    format!(
                        "Callback '{}' (reqId={}) finished with status={}",
                        item.callback,
                        item.req_id,
                        item.final_status.as_str()
                    ),
                    None,
                    None,
                );
            }
            if let Some(rec) = self
                .callback_log
                .iter_mut()
                .find(|r| r.seq == item.record_seq)
            {
                rec.completed_at_ms = Some(self.clock_ms);
                rec.response_json = Some(item.response_json);
                rec.status = item.final_status;
                completed.push(rec.clone());
            }
        }
        completed
    }

    /// Drains inbound callback requests from the attached [`NuiManager`] / WebView2 bridge and
    /// routes them through the workbench mock/inspector pipeline.
    pub fn pump_inbound_callbacks(&mut self, max_count: usize) -> Vec<CallbackInspectionRecord> {
        let requests = self.nui.drain_inbound_callbacks(max_count);
        let mut out = Vec::with_capacity(requests.len());
        for req in requests {
            if let Ok(rec) = self.dispatch_callback(
                VIRTUAL_HOST_ORIGIN,
                &req.callback,
                req.req_id,
                &req.payload_json,
            ) {
                out.push(rec);
            }
        }
        out
    }

    /// Appends a console or error entry to the bounded ring buffer.
    pub fn record_console(
        &mut self,
        level: ConsoleLevel,
        source: impl Into<String>,
        message: impl Into<String>,
        file: Option<String>,
        line: Option<u32>,
    ) -> ConsoleEntry {
        let seq = self.next_console_seq;
        self.next_console_seq = self.next_console_seq.saturating_add(1);
        let entry = ConsoleEntry {
            seq,
            timestamp_ms: self.clock_ms,
            level,
            source: source.into(),
            message: message.into(),
            file,
            line,
        };
        while self.console.len() >= MAX_CONSOLE_ENTRIES {
            self.console.pop_front();
        }
        self.console.push_back(entry.clone());
        entry
    }

    /// Clears all captured console entries.
    pub fn clear_console(&mut self) {
        self.console.clear();
    }

    /// Clears callback inspector history (pending replies remain tracked until delivered).
    pub fn clear_callback_log(&mut self) {
        self.callback_log.clear();
    }

    /// Reloads the resource bundle from disk, computes changed files, re-runs full live-parity
    /// BLAKE3 + strict CSP audits on every declared NUI asset, swaps the active bundle map,
    /// and triggers [`NuiManager::reload_frame`].
    pub fn reload_from_disk(&mut self) -> Result<ReloadReport, NuiError> {
        let bundle = ResourceBundle::load_from_dir(&self.resource_dir).map_err(|err| {
            let msg = format!("reload failed for '{}': {err}", self.resource_dir.display());
            self.record_console(ConsoleLevel::Error, "live-reload", msg.clone(), None, None);
            NuiError::InvalidPayload(msg)
        })?;
        let new_hashes = snapshot_bundle_hashes(&bundle);
        let changed_files = diff_hash_maps(&self.file_hashes, &new_hashes);
        let old_name = self.resource_name.clone();
        let new_page = bundle
            .manifest
            .nui
            .page
            .clone()
            .or_else(|| bundle.manifest.nui.loadscreen.clone())
            .unwrap_or_else(|| self.nui_page.clone());
        let new_layer = if bundle.manifest.nui.page.is_none()
            && bundle.manifest.nui.loadscreen.is_some()
            && bundle.manifest.nui.layer == NuiLayer::Modal
        {
            NuiLayer::Loading
        } else {
            bundle.manifest.nui.layer
        };
        let new_name = bundle.manifest.resource.name.clone();

        {
            let mut guard = self.bundles.write().map_err(|_| {
                NuiError::InvalidPayload("workbench bundle lock poisoned".to_owned())
            })?;
            guard.clear();
            guard.insert(new_name.clone(), bundle);
        }

        if old_name != new_name {
            let _ = self.nui.unregister_resource(&old_name);
        }

        self.resource_name = new_name.clone();
        self.nui_page = new_page;
        self.nui_layer = new_layer;
        self.file_hashes = new_hashes;
        self.reload_count = self.reload_count.saturating_add(1);

        let (audit_entries, csp_errors) = self.audit_current_bundle();
        let files_audited = audit_entries.len();
        self.last_audit = audit_entries;
        for err in &csp_errors {
            self.record_console(
                ConsoleLevel::CspViolation,
                "csp-audit",
                err.clone(),
                None,
                None,
            );
        }

        let page_url = self.nui_page_url();
        let frame_rev = if old_name == new_name {
            if let Some(rev) = self.nui.reload_frame(&new_name) {
                rev
            } else {
                let mounted = self.nui.mount_frame(&new_name, &page_url, new_layer)?;
                mounted.rev
            }
        } else {
            let mounted = self.nui.mount_frame(&new_name, &page_url, new_layer)?;
            mounted.rev
        };

        self.record_console(
            ConsoleLevel::Info,
            "live-reload",
            format!(
                "Reload #{} complete ({} changed, {} audited, {} CSP error(s))",
                self.reload_count,
                changed_files.len(),
                files_audited,
                csp_errors.len()
            ),
            None,
            None,
        );

        Ok(ReloadReport {
            reload_count: self.reload_count,
            resource_name: new_name,
            files_audited,
            csp_errors,
            changed_files,
            frame_rev,
        })
    }

    /// Scans the resource directory on disk and automatically triggers [`Self::reload_from_disk`]
    /// if any manifest or NUI asset file was added, removed, or modified.
    pub fn poll_file_changes(&mut self) -> Result<Option<ReloadReport>, NuiError> {
        let current = scan_dir_blake3(&self.resource_dir, &self.file_hashes)?;
        if diff_hash_maps(&self.file_hashes, &current).is_empty() {
            return Ok(None);
        }
        self.reload_from_disk().map(Some)
    }

    /// Produces a complete JSON state snapshot for the Workbench UI and CLI `--json` reporting.
    pub fn state_snapshot_json(&self) -> String {
        let focus = self.nui.focus();
        let audit_json = format!(
            "[{}]",
            self.last_audit
                .iter()
                .map(AssetAuditEntry::to_json)
                .collect::<Vec<_>>()
                .join(",")
        );
        let mocks_json = format!(
            "[{}]",
            self.mocks
                .values()
                .map(MockCallbackRule::to_json)
                .collect::<Vec<_>>()
                .join(",")
        );
        let console_json = format!(
            "[{}]",
            self.console
                .iter()
                .map(ConsoleEntry::to_json)
                .collect::<Vec<_>>()
                .join(",")
        );
        let callbacks_json = format!(
            "[{}]",
            self.callback_log
                .iter()
                .map(CallbackInspectionRecord::to_json)
                .collect::<Vec<_>>()
                .join(",")
        );
        let messages_json = format!(
            "[{}]",
            self.message_history
                .iter()
                .map(MessageHistoryRecord::to_json)
                .collect::<Vec<_>>()
                .join(",")
        );
        let inputs_json = format!(
            "[{}]",
            self.input_history
                .iter()
                .map(InputEventRecord::to_json)
                .collect::<Vec<_>>()
                .join(",")
        );
        let frame_rev = self
            .nui
            .mounted_frames()
            .into_iter()
            .find(|f| f.resource == self.resource_name)
            .map_or(0, |f| f.rev);

        format!(
            concat!(
                r#"{{"resource":{},"page":{},"pageUrl":{},"layer":{},"backendMode":{},"#,
                r#""reloadCount":{},"frameRev":{},"clockMs":{},"pendingReplies":{},"#,
                r#""viewport":{},"latency":{},"#,
                r#""focus":{{"hasFocus":{},"hasCursor":{},"keepInput":{},"visible":{},"#,
                r#""keyboardToNui":{},"mouseToNui":{},"passToGame":{},"lockoutRemainingMs":{}}},"#,
                r#""auditErrorCount":{},"audit":{},"mocks":{},"callbacks":{},"console":{},"#,
                r#""messages":{},"inputs":{}}}"#
            ),
            json_quote(&self.resource_name),
            json_quote(&self.nui_page),
            json_quote(&self.nui_page_url()),
            json_quote(self.nui_layer.as_str()),
            json_quote(&format!("{:?}", self.nui.backend_mode())),
            self.reload_count,
            frame_rev,
            self.clock_ms,
            self.pending_replies.len(),
            self.viewport.to_json(),
            self.latency.to_json(),
            focus.has_focus,
            focus.has_cursor,
            focus.keep_input,
            focus.visible,
            focus.should_route_keyboard_to_nui(),
            focus.should_route_mouse_to_nui(),
            focus.should_pass_input_to_game(),
            self.focus_lockout_remaining_ms(),
            self.audit_error_count(),
            audit_json,
            mocks_json,
            callbacks_json,
            console_json,
            messages_json,
            inputs_json
        )
    }

    fn push_callback_record(&mut self, record: CallbackInspectionRecord) {
        while self.callback_log.len() >= MAX_CALLBACK_INSPECTOR_RECORDS {
            self.callback_log.pop_front();
        }
        self.callback_log.push_back(record);
    }

    fn audit_current_bundle(&self) -> (Vec<AssetAuditEntry>, Vec<String>) {
        let Ok(guard) = self.bundles.read() else {
            return (Vec::new(), vec!["workbench bundle lock poisoned".to_owned()]);
        };
        let Some(bundle) = guard.get(&self.resource_name) else {
            return (Vec::new(), vec!["resource bundle missing".to_owned()]);
        };
        let mut entries = Vec::new();
        let mut errors = Vec::new();
        for (rel, indexed) in &bundle.files {
            if indexed.kind != FileKind::NuiFile {
                continue;
            }
            let url = format!("{VIRTUAL_HOST_PREFIX}{}/{rel}", self.resource_name);
            match VirtualHostMapper::resolve_bundle_map(&guard, &url) {
                Ok(resp) => entries.push(AssetAuditEntry {
                    rel_path: rel.clone(),
                    content_type: resp.content_type,
                    csp_header: resp.csp_header,
                    blake3_hex: resp.blake3_hex,
                    size_bytes: resp.body.len(),
                    audit_error: None,
                }),
                Err(err) => {
                    let msg = format!("{rel}: {err}");
                    errors.push(msg.clone());
                    entries.push(AssetAuditEntry {
                        rel_path: rel.clone(),
                        content_type: crate::security::mime_type_for_path(rel),
                        csp_header: crate::security::STRICT_NUI_FRAME_CSP,
                        blake3_hex: indexed.blake3_hex.clone(),
                        size_bytes: indexed.size_bytes as usize,
                        audit_error: Some(msg),
                    });
                }
            }
        }
        (entries, errors)
    }
}

fn snapshot_bundle_hashes(bundle: &ResourceBundle) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (rel, file) in &bundle.files {
        if matches!(file.kind, FileKind::NuiFile | FileKind::Manifest) {
            out.insert(rel.clone(), file.blake3_hex.clone());
        }
    }
    out
}

fn scan_dir_blake3(
    resource_dir: &Path,
    tracked: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, NuiError> {
    let mut next = BTreeMap::new();
    for rel in tracked.keys() {
        let full = resource_dir.join(rel);
        match fs::read(&full) {
            Ok(bytes) => {
                let hex = blake3::hash(&bytes).to_hex().to_string();
                next.insert(rel.clone(), hex);
            }
            Err(_) => {
                // Missing file is represented by its absence so diff detects deletion.
            }
        }
    }
    Ok(next)
}

fn diff_hash_maps(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>) -> Vec<String> {
    let mut changed = Vec::new();
    for (k, v) in new {
        if old.get(k) != Some(v) {
            changed.push(k.clone());
        }
    }
    for k in old.keys() {
        if !new.contains_key(k) {
            changed.push(k.clone());
        }
    }
    changed.sort();
    changed
}

fn json_string_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_quote(item));
    }
    out.push(']');
    out
}

/// Parses a JSON array of mock callback rules (pure-std, zero extra Cargo dependencies).
///
/// Expected shape:
/// `[{"callback":"ui:save","response":{"ok":true},"ok":true,"latencyMs":50,"forceTimeout":false,"description":"..."}]`
/// Also accepts `"responseJson":"{\"ok\":true}"` as a string form.
pub fn parse_mock_rules_json(raw: &str) -> Result<Vec<MockCallbackRule>, NuiError> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return Err(NuiError::InvalidPayload(
            "mock rules JSON must be a JSON array [...]".to_owned(),
        ));
    }
    let objects = split_top_level_json_objects(&trimmed[1..trimmed.len() - 1])?;
    let mut rules = Vec::with_capacity(objects.len());
    for obj in objects {
        let callback = json_extract_string(&obj, "callback").ok_or_else(|| {
            NuiError::InvalidPayload("mock rule missing 'callback' string field".to_owned())
        })?;
        let response_json = if let Some(s) = json_extract_string(&obj, "responseJson") {
            s
        } else if let Some(raw_val) = json_extract_raw_container(&obj, "response") {
            raw_val
        } else {
            "{}".to_owned()
        };
        let ok = json_extract_bool(&obj, "ok").unwrap_or(true);
        let latency_ms = json_extract_u64(&obj, "latencyMs")
            .or_else(|| json_extract_u64(&obj, "latency_ms"));
        let force_timeout = json_extract_bool(&obj, "forceTimeout")
            .or_else(|| json_extract_bool(&obj, "force_timeout"))
            .unwrap_or(false);
        let description = json_extract_string(&obj, "description").unwrap_or_default();
        let rule = MockCallbackRule {
            callback,
            response_json,
            ok,
            latency_ms,
            force_timeout,
            description,
        };
        rule.validate()?;
        rules.push(rule);
    }
    Ok(rules)
}

fn split_top_level_json_objects(inner: &str) -> Result<Vec<String>, NuiError> {
    let bytes = inner.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] != b'{' {
            return Err(NuiError::InvalidPayload(
                "expected JSON object '{...}' inside mock rules array".to_owned(),
            ));
        }
        let start = i;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if esc {
                    esc = false;
                } else if b == b'\\' {
                    esc = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else {
                match b {
                    b'"' => in_str = true,
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            out.push(inner[start..=i].to_owned());
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        if depth != 0 {
            return Err(NuiError::InvalidPayload(
                "unterminated JSON object in mock rules array".to_owned(),
            ));
        }
    }
    Ok(out)
}

/// Pure-std JSON string field extractor (top-level key inside a JSON object).
pub fn json_extract_string(json: &str, field: &str) -> Option<String> {
    let start = json_find_field_start(json, field)?;
    let bytes = json.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return Some(out);
        }
        if b == b'\\' {
            i += 1;
            let esc = *bytes.get(i)?;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000C}'),
                b'u' => {
                    let hex = json.get(i + 1..i + 5)?;
                    let code = u32::from_str_radix(hex, 16).ok()?;
                    let ch = char::from_u32(code)?;
                    out.push(ch);
                    i += 4;
                }
                _ => return None,
            }
            i += 1;
            continue;
        }
        let ch = json[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    None
}

/// Pure-std JSON boolean field extractor (top-level key inside a JSON object).
pub fn json_extract_bool(json: &str, field: &str) -> Option<bool> {
    let start = json_find_field_start(json, field)?;
    let rest = &json[start..];
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

/// Pure-std JSON unsigned integer field extractor (top-level key inside a JSON object).
pub fn json_extract_u64(json: &str, field: &str) -> Option<u64> {
    let start = json_find_field_start(json, field)?;
    let rest = &json[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    rest[..end].parse::<u64>().ok()
}

/// Pure-std JSON signed integer field extractor (top-level key inside a JSON object).
pub fn json_extract_i32(json: &str, field: &str) -> Option<i32> {
    let start = json_find_field_start(json, field)?;
    let rest = &json[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '-'))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    rest[..end].parse::<i32>().ok()
}

/// Pure-std JSON float field extractor (top-level key inside a JSON object).
pub fn json_extract_f32(json: &str, field: &str) -> Option<f32> {
    let start = json_find_field_start(json, field)?;
    let rest = &json[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    rest[..end].parse::<f32>().ok()
}

/// Pure-std JSON raw `{...}` or `[...]` container extractor (top-level key inside a JSON object).
pub fn json_extract_raw_container(json: &str, field: &str) -> Option<String> {
    let start = json_find_field_start(json, field)?;
    let bytes = json.as_bytes();
    let open = *bytes.get(start)?;
    if open != b'{' && open != b'[' {
        return None;
    }
    let close = if open == b'{' { b'}' } else { b']' };
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(json[start..=i].to_owned());
            }
        }
        i += 1;
    }
    None
}

fn json_find_field_start(json: &str, field: &str) -> Option<usize> {
    let bytes = json.as_bytes();
    let needle = format!("\"{field}\"");
    let mut i = 0usize;
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'"' => {
                if depth == 1 && json[i..].starts_with(&needle) {
                    let mut j = i + needle.len();
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b':' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        return Some(j);
                    }
                }
                in_str = true;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Formats a compact human-readable table summarizing a [`WorkbenchSession`] for CLI output.
pub fn format_workbench_summary(session: &WorkbenchSession) -> String {
    let mut out = String::new();
    let (pw, ph) = session.viewport().physical_size();
    let (lw, lh) = session.viewport().logical_size();
    let focus = session.nui_manager().focus();
    let _ = writeln!(out, "AmericasM Visual NUI Workbench");
    let _ = writeln!(out, "  Resource : {} ({})", session.resource_name(), session.nui_page());
    let _ = writeln!(out, "  URL      : {}", session.nui_page_url());
    let _ = writeln!(out, "  Layer    : {}", session.nui_layer().as_str());
    let _ = writeln!(
        out,
        "  Viewport : {} ({}x{} physical, {}x{} logical @ {:.0}% DPI)",
        session.viewport().preset.id(),
        pw,
        ph,
        lw,
        lh,
        session.viewport().dpi_scale * 100.0
    );
    let _ = writeln!(
        out,
        "  Focus    : focus={} cursor={} keep_input={}",
        focus.has_focus, focus.has_cursor, focus.keep_input
    );
    let _ = writeln!(
        out,
        "  Latency  : default={}ms timeout={}ms jitter={}ms",
        session.latency_config().default_latency_ms,
        session.latency_config().default_timeout_ms,
        session.latency_config().jitter_ms
    );
    let _ = writeln!(
        out,
        "  Assets   : {} audited, {} CSP error(s)",
        session.last_audit().len(),
        session.audit_error_count()
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempResourceDir {
        path: PathBuf,
    }

    impl TempResourceDir {
        fn create(name: &str, html: &str, css: &str, js: &str) -> Self {
            let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "americasm-nui-workbench-test-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("ui")).expect("create ui dir");
            let manifest = format!(
                r#"[resource]
api_version = 2
name = "{name}"
version = "1.0.0"

[capabilities]
nui = true

[nui]
page = "ui/index.html"
layer = "modal"
cursor_allowed = true
files = ["ui/index.html", "ui/style.css", "ui/app.js"]
"#
            );
            fs::write(dir.join("resource.toml"), manifest).expect("write manifest");
            fs::write(dir.join("ui/index.html"), html).expect("write html");
            fs::write(dir.join("ui/style.css"), css).expect("write css");
            fs::write(dir.join("ui/app.js"), js).expect("write js");
            Self { path: dir }
        }
    }

    impl Drop for TempResourceDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    const VALID_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Test NUI</title>
  <link rel="stylesheet" href="https://americasm-nui.local/americasm-test-ui/ui/style.css">
</head>
<body>
  <div id="root">Ready</div>
  <script src="https://americasm-nui.local/americasm-test-ui/ui/app.js"></script>
</body>
</html>
"#;

    const VALID_CSS: &str = "body { margin: 0; background: #1B222C; color: #F0F4F8; }\n";
    const VALID_JS: &str = "\"use strict\";\nwindow.addEventListener(\"message\", function () {});\n";

    #[test]
    fn viewport_presets_and_dpi_scaling() {
        let cases = [
            ("720p", (1280, 720), "16:9"),
            ("1080p", (1920, 1080), "16:9"),
            ("1440p", (2560, 1440), "16:9"),
            ("4k", (3840, 2160), "16:9"),
            ("21:9-fhd", (2560, 1080), "21:9"),
            ("21:9", (3440, 1440), "21:9"),
            ("32:9", (5120, 1440), "32:9"),
            ("1600x900", (1600, 900), "custom"),
        ];
        for (raw, expected_dims, expected_aspect) in cases {
            let preset = ViewportPreset::parse(raw).expect("parse preset");
            assert_eq!(preset.dimensions(), expected_dims);
            assert_eq!(preset.aspect_label(), expected_aspect);
        }
        assert!(ViewportPreset::parse("99999x100").is_err());
        assert!(ViewportPreset::parse("not-a-preset").is_err());

        let cfg = ViewportConfig::new(ViewportPreset::Uhd4k, 1.5).expect("valid dpi");
        assert_eq!(cfg.physical_size(), (3840, 2160));
        assert_eq!(cfg.logical_size(), (2560, 1440));
        assert!(ViewportConfig::new(ViewportPreset::Fhd1080p, 0.1).is_err());
        assert!(ViewportConfig::new(ViewportPreset::Fhd1080p, f32::NAN).is_err());
    }

    #[test]
    fn open_audits_csp_and_enforces_live_parity() {
        let dir = TempResourceDir::create("americasm-test-ui", VALID_HTML, VALID_CSS, VALID_JS);
        let session = WorkbenchSession::open(&dir.path).expect("open workbench");
        assert_eq!(session.resource_name(), "americasm-test-ui");
        assert_eq!(session.audit_error_count(), 0);
        assert_eq!(session.last_audit().len(), 3);

        let resolver = session.asset_resolver();
        let resp = resolver("https://americasm-nui.local/americasm-test-ui/ui/index.html")
            .expect("resolve index.html");
        assert_eq!(resp.csp_header, crate::STRICT_NUI_FRAME_CSP);
        assert_eq!(resp.x_content_type_options, "nosniff");
        assert!(resolver("https://evil.example/a.html").is_err());

        // First-party CSS gradient must fail strict CSP audit just like live NUI.
        let bad = TempResourceDir::create(
            "americasm-bad-ui",
            VALID_HTML,
            "body { background: linear-gradient(90deg, #000, #fff); }\n",
            VALID_JS,
        );
        let bad_session = WorkbenchSession::open(&bad.path).expect("open bad workbench");
        assert_eq!(bad_session.audit_error_count(), 1);
        assert!(
            bad_session
                .console_entries()
                .iter()
                .any(|e| e.level == ConsoleLevel::CspViolation)
        );
    }

    #[test]
    fn live_reload_detects_file_edits_and_updates_hashes() {
        let dir = TempResourceDir::create("americasm-test-ui", VALID_HTML, VALID_CSS, VALID_JS);
        let mut session = WorkbenchSession::open(&dir.path).expect("open workbench");
        assert!(session.poll_file_changes().expect("poll").is_none());

        fs::write(
            dir.path.join("ui/style.css"),
            "body { margin: 0; background: #232C39; color: #F0F4F8; }\n",
        )
        .expect("modify css");
        let report = session
            .poll_file_changes()
            .expect("poll")
            .expect("change detected");
        assert_eq!(report.reload_count, 1);
        assert_eq!(report.changed_files, vec!["ui/style.css".to_owned()]);
        assert!(report.is_clean());
        assert_eq!(report.frame_rev, 1);
    }

    #[test]
    fn simulated_input_routing_and_emergency_shift_esc_lockout() {
        let dir = TempResourceDir::create("americasm-test-ui", VALID_HTML, VALID_CSS, VALID_JS);
        let mut session = WorkbenchSession::open(&dir.path).expect("open");

        // Unfocused -> all inputs go to game.
        let rec = session.simulate_input(SimulatedInputEvent::Key {
            key: "W".to_owned(),
            code: "KeyW".to_owned(),
            pressed: true,
            repeat: false,
            shift: false,
            ctrl: false,
            alt: false,
        });
        assert_eq!(rec.route, InputRouteTarget::GameOnly);

        // Focus + cursor, keep_input=false -> keyboard & mouse go to NUI only.
        assert!(session.set_focus(true, true, false));
        let mouse = session.simulate_input(SimulatedInputEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            x: 640,
            y: 360,
        });
        assert_eq!(mouse.route, InputRouteTarget::NuiOnly);

        // Keep input=true -> controller/keyboard route to both NUI and game.
        assert!(session.set_focus(true, true, true));
        let pad = session.simulate_input(SimulatedInputEvent::ControllerButton {
            button: ControllerButton::A,
            pressed: true,
        });
        assert_eq!(pad.route, InputRouteTarget::NuiAndGame);

        // Shift+Escape releases focus and arms 10s lockout.
        let esc = session.simulate_input(SimulatedInputEvent::Key {
            key: "Escape".to_owned(),
            code: "Escape".to_owned(),
            pressed: true,
            repeat: false,
            shift: true,
            ctrl: false,
            alt: false,
        });
        assert_eq!(esc.route, InputRouteTarget::EmergencyFocusRelease);
        assert!(!esc.focus_after.has_focus);
        assert!(!session.set_focus(true, true, false));

        // After 10s lockout expires, focus can be acquired again.
        session.advance_clock_ms(10_000);
        assert!(session.set_focus(true, false, false));
    }

    #[test]
    fn mock_callbacks_latency_timeout_and_security_parity() {
        let dir = TempResourceDir::create("americasm-test-ui", VALID_HTML, VALID_CSS, VALID_JS);
        let mut session = WorkbenchSession::open(&dir.path).expect("open");

        session
            .set_latency_config(LatencyConfig {
                default_latency_ms: 120,
                default_timeout_ms: 500,
                jitter_ms: 0,
            })
            .expect("set latency");

        session
            .upsert_mock(MockCallbackRule::ok("ui:submit", r#"{"saved":true}"#))
            .expect("add mock");
        session
            .upsert_mock(MockCallbackRule {
                callback: "ui:slow".to_owned(),
                response_json: r#"{"late":true}"#.to_owned(),
                ok: true,
                latency_ms: Some(900),
                force_timeout: false,
                description: "exceeds 500ms timeout".to_owned(),
            })
            .expect("add slow mock");

        // Untrusted origin rejected with exact live parity.
        assert!(
            session
                .dispatch_callback("https://evil.example", "ui:submit", 1, r#"{}"#)
                .is_err()
        );
        // XSS payload rejected.
        assert!(
            session
                .dispatch_callback(
                    VIRTUAL_HOST_ORIGIN,
                    "ui:submit",
                    2,
                    r#"{"note":"<script>alert(1)</script>"}"#
                )
                .is_err()
        );

        // Delayed valid mock starts Pending and completes after 120ms.
        let pending = session
            .dispatch_callback(VIRTUAL_HOST_ORIGIN, "ui:submit", 10, r#"{"item":"coffee"}"#)
            .expect("dispatch");
        assert_eq!(pending.status, CallbackStatus::Pending);
        assert_eq!(session.pending_reply_count(), 1);
        assert!(session.advance_clock_ms(100).is_empty());
        let done = session.advance_clock_ms(20);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].status, CallbackStatus::Completed);
        assert_eq!(done[0].response_json.as_deref(), Some(r#"{"saved":true}"#));

        // Slow mock exceeds 500ms timeout and finishes TimedOut at +500ms.
        let slow = session
            .dispatch_callback(VIRTUAL_HOST_ORIGIN, "ui:slow", 11, r#"{}"#)
            .expect("dispatch slow");
        assert_eq!(slow.status, CallbackStatus::Pending);
        let timed_out = session.advance_clock_ms(500);
        assert_eq!(timed_out.len(), 1);
        assert_eq!(timed_out[0].status, CallbackStatus::TimedOut);
    }

    #[test]
    fn parse_mock_rules_json_handles_object_and_string_responses() {
        let json = r#"[
            {"callback":"shop:buy","response":{"ok":true,"balance":450},"latencyMs":40},
            {"callback":"shop:fail","responseJson":"{\"error\":\"empty\"}","ok":false,"forceTimeout":true}
        ]"#;
        let rules = parse_mock_rules_json(json).expect("parse rules");
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].callback, "shop:buy");
        assert_eq!(rules[0].response_json, r#"{"ok":true,"balance":450}"#);
        assert_eq!(rules[0].latency_ms, Some(40));
        assert!(!rules[1].ok);
        assert!(rules[1].force_timeout);
    }

    #[test]
    fn loadscreen_only_resource_opens_and_rename_unmounts_previous_frame() {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "americasm-nui-workbench-loadscreen-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("ui")).expect("create ui dir");

        let manifest_v1 = r#"[resource]
api_version = 2
name = "custom-loadscreen-v1"
version = "1.0.0"

[capabilities]
nui = true

[nui]
loadscreen = "ui/load.html"
files = ["ui/load.html"]
"#;
        let load_html = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Load</title></head><body>Loading</body></html>"#;
        fs::write(dir.join("resource.toml"), manifest_v1).expect("write manifest v1");
        fs::write(dir.join("ui/load.html"), load_html).expect("write load.html");

        let mut session = WorkbenchSession::open(&dir).expect("open loadscreen-only resource");
        assert_eq!(session.resource_name(), "custom-loadscreen-v1");
        assert_eq!(session.nui_page(), "ui/load.html");
        assert_eq!(session.nui_layer(), NuiLayer::Loading);
        assert_eq!(session.nui_manager().mounted_frame_count(), 1);
        assert_eq!(session.audit_error_count(), 0);

        // Rename resource in resource.toml and reload -> old frame MUST be unmounted.
        let manifest_v2 = manifest_v1.replace("custom-loadscreen-v1", "custom-loadscreen-v2");
        fs::write(dir.join("resource.toml"), manifest_v2).expect("write manifest v2");

        let report = session.reload_from_disk().expect("reload after rename");
        assert_eq!(report.resource_name, "custom-loadscreen-v2");
        assert_eq!(session.resource_name(), "custom-loadscreen-v2");
        assert_eq!(session.nui_manager().mounted_frame_count(), 1);
        let mounted = session.nui_manager().mounted_frames();
        assert_eq!(mounted.len(), 1);
        assert_eq!(mounted[0].resource, "custom-loadscreen-v2");

        let _ = fs::remove_dir_all(&dir);
    }
}

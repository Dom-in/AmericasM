//! PII-stripped symbolized crash bundles (`crash_bundle.rs`).
//!
//! Combines `asi-crash.log` and `stall_watch` snapshots into a clean, PII-scrubbed JSON
//! diagnostic bundle with automatic **RVA-to-subsystem bucketing** against resolved
//! `americasm-signatures.toml` symbols:
//! - Redacts Windows user-profile paths (`C:\Users\<name>\...`), IPv4/IPv6 endpoints, auth /
//!   priority / session tokens, and supplied player nicknames.
//! - Buckets RVA frames into stable AmericasM subsystems (`HostCore`, `WorldSync`, `PauseUi`,
//!   `OverlayHud`, `MetaPedWardrobe`, `AudioRadio`, `StreamFiDevice`, `NativeInvoker`,
//!   `StabilityHooks`, `Unknown`).
//! - Persists atomically inside `<data-mp>/crash-bundles/` via SP-isolation write guards.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Subdirectory under `<data-mp>` storing PII-scrubbed symbolized crash bundles.
pub const CRASH_BUNDLES_SUBDIR: &str = "crash-bundles";

/// Default maximum byte span from a resolved symbol's start RVA to match an interior crash/stall
/// frame (`16 KiB`).
pub const DEFAULT_SYMBOL_SPAN_BYTES: usize = 0x4000;

/// Coarse AmericasM client subsystem used for automatic crash & stall bucketing.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum SubsystemBucket {
    HostCore,
    WorldSync,
    PauseUi,
    OverlayHud,
    MetaPedWardrobe,
    AudioRadio,
    StreamFiDevice,
    NativeInvoker,
    StabilityHooks,
    Unknown,
}

impl SubsystemBucket {
    /// Stable lowercase identifier emitted in diagnostic JSON bundles.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HostCore => "host_core",
            Self::WorldSync => "world_sync",
            Self::PauseUi => "pause_ui",
            Self::OverlayHud => "overlay_hud",
            Self::MetaPedWardrobe => "metaped_wardrobe",
            Self::AudioRadio => "audio_radio",
            Self::StreamFiDevice => "stream_fidevice",
            Self::NativeInvoker => "native_invoker",
            Self::StabilityHooks => "stability_hooks",
            Self::Unknown => "unknown",
        }
    }

    /// Classifies an `americasm-signatures.toml` symbol name into its owning subsystem bucket.
    pub fn classify_symbol_name(name: &str) -> Self {
        let n = name.trim().to_ascii_lowercase();
        if matches!(
            n.as_str(),
            "script_tick_call_site"
                | "create_thread"
                | "ped_factory_create"
                | "ped_creation_params_ctor"
                | "world_create_player"
                | "vehicle_factory_create"
                | "vehicle_creation_params_ctor"
                | "ped_teleport"
                | "blip_pool"
                | "local_player"
                | "ped_pool"
                | "vehicle_pool"
                | "script_threads"
        ) {
            return Self::HostCore;
        }
        if n.starts_with("pause_") || n.starts_with("fwui_") || n.starts_with("ui_frontend") {
            return Self::PauseUi;
        }
        if n.starts_with("hud_")
            || n.starts_with("map_")
            || n.starts_with("minimap_")
            || n.starts_with("settings_")
            || n.starts_with("native_notify")
            || n.starts_with("ui_feed")
            || n.starts_with("cam_")
            || n.starts_with("camera_")
            || n.starts_with("photo_")
        {
            return Self::OverlayHud;
        }
        if n.starts_with("metaped_")
            || n.starts_with("outfit_")
            || n.starts_with("look_inv_")
            || n.starts_with("body_")
            || n.starts_with("ped_comp_variation")
            || n.starts_with("ped_gen_")
            || n.starts_with("veh_comp_appearance")
        {
            return Self::MetaPedWardrobe;
        }
        if n.starts_with("audio_") || n.contains("radio") {
            return Self::AudioRadio;
        }
        if n.starts_with("fi_device")
            || n.starts_with("g_fi_mount")
            || n.starts_with("str_register")
            || n == "rage_alloc"
        {
            return Self::StreamFiDevice;
        }
        if n.starts_with("script_vm_native") || n.starts_with("native_") {
            return Self::NativeInvoker;
        }
        if n.starts_with("stability_")
            || n.starts_with("account_picker")
            || n.starts_with("crim_profile")
            || n.starts_with("player_switch")
            || n.starts_with("pad_")
        {
            return Self::StabilityHooks;
        }
        if n.starts_with("ped_")
            || n.starts_with("veh_")
            || n.starts_with("vehicle_")
            || n.starts_with("world_")
            || n.starts_with("entity_")
            || n.starts_with("weapon_")
            || n.starts_with("clock_")
            || n.starts_with("weather_")
            || n.starts_with("task_")
            || n.starts_with("event_")
            || n.starts_with("clip_")
            || n.starts_with("motion_")
            || n.starts_with("loco_")
            || n.starts_with("model_")
            || n.starts_with("stream_")
        {
            return Self::WorldSync;
        }
        Self::Unknown
    }
}

/// One symbolized stack/exception RVA frame mapped against resolved signatures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SymbolizedFrame {
    pub rva: usize,
    pub nearest_symbol: Option<String>,
    pub offset_in_symbol: usize,
    pub bucket: SubsystemBucket,
}

/// Sorted RVA index built from resolved `americasm-signatures.toml` symbols for O(log N)
/// RVA-to-subsystem bucketing.
#[derive(Clone, Debug, Default)]
pub struct RvaSymbolIndex {
    /// Sorted ascending by `rva`.
    entries: Vec<(usize, String, SubsystemBucket)>,
}

impl RvaSymbolIndex {
    /// Constructs a sorted RVA index from a resolved `name -> rva` map.
    pub fn from_resolved_map(map: &HashMap<String, usize>) -> Self {
        let mut entries: Vec<(usize, String, SubsystemBucket)> = map
            .iter()
            .filter(|&(_, &rva)| rva > 0)
            .map(|(name, &rva)| (rva, name.clone(), SubsystemBucket::classify_symbol_name(name)))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Buckets `rva` against the nearest preceding resolved symbol within `max_span` bytes.
    pub fn bucket_for_rva(&self, rva: usize, max_span: usize) -> SymbolizedFrame {
        if self.entries.is_empty() || rva == 0 {
            return SymbolizedFrame {
                rva,
                nearest_symbol: None,
                offset_in_symbol: 0,
                bucket: SubsystemBucket::Unknown,
            };
        }
        let idx = self.entries.partition_point(|(sym_rva, _, _)| *sym_rva <= rva);
        if idx > 0 {
            let (sym_rva, ref name, bucket) = self.entries[idx - 1];
            let delta = rva.saturating_sub(sym_rva);
            if delta <= max_span {
                return SymbolizedFrame {
                    rva,
                    nearest_symbol: Some(name.clone()),
                    offset_in_symbol: delta,
                    bucket,
                };
            }
        }
        SymbolizedFrame {
            rva,
            nearest_symbol: None,
            offset_in_symbol: 0,
            bucket: SubsystemBucket::Unknown,
        }
    }

    /// Symbolizes an ordered slice of raw image RVAs and selects the primary non-`Unknown`
    /// subsystem bucket (if any).
    pub fn symbolize_chain(&self, rvas: &[usize]) -> (Vec<SymbolizedFrame>, SubsystemBucket) {
        let frames: Vec<SymbolizedFrame> = rvas
            .iter()
            .map(|&rva| self.bucket_for_rva(rva, DEFAULT_SYMBOL_SPAN_BYTES))
            .collect();
        let primary = frames
            .iter()
            .find(|f| f.bucket != SubsystemBucket::Unknown)
            .map_or(SubsystemBucket::Unknown, |f| f.bucket);
        (frames, primary)
    }
}

/// Extracts deduplicated title-relative hex RVAs from a captured [`crate::stall_watch::StallSnapshot`]
/// and/or raw `asi-crash.log` text (`rva=0x...`, `+0x...`, or `[wait>2215c|1040]` chains).
pub fn extract_rva_frames(
    crash_log: &str,
    stall: Option<&crate::stall_watch::StallSnapshot>,
) -> Vec<usize> {
    let mut frames = Vec::new();
    let mut push_unique = |rva: usize| {
        if rva > 0 && !frames.contains(&rva) && frames.len() < 64 {
            frames.push(rva);
        }
    };
    if let Some(snap) = stall {
        for entry in &snap.chains {
            for tok in entry.chain.split(|c: char| !c.is_ascii_hexdigit()) {
                if !tok.is_empty()
                    && let Ok(rva) = usize::from_str_radix(tok, 16)
                {
                    push_unique(rva);
                }
            }
        }
    }
    let bytes = crash_log.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let prefix_len = if bytes[i..].starts_with(b"rva=0x") || bytes[i..].starts_with(b"rva=0X") {
            6
        } else if bytes[i..].starts_with(b"+0x") || bytes[i..].starts_with(b"+0X") {
            3
        } else {
            0
        };
        if prefix_len > 0 {
            let start = i + prefix_len;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            if end > start
                && let Ok(hex) = std::str::from_utf8(&bytes[start..end])
                && let Ok(rva) = usize::from_str_radix(hex, 16)
            {
                push_unique(rva);
            }
            i = end;
            continue;
        }
        i += 1;
    }
    frames
}

/// Scrubs PII from diagnostic log text:
/// - Windows user profile paths (`C:\Users\<name>\...` and `C:/Users/<name>/...`),
/// - IPv4 addresses (with optional `:port`) and bracketed IPv6 endpoints,
/// - Auth/session/priority tokens (`token=...`, `secret=...`, `Bearer ...`, `key=...`), and
/// - Caller-supplied player nicknames (case-insensitive).
pub fn scrub_pii(raw: &str, player_names: &[&str]) -> String {
    let s1 = redact_windows_user_paths(raw);
    let s2 = redact_ip_endpoints(&s1);
    let s3 = redact_tokens(&s2);
    redact_player_names(&s3, player_names)
}

fn redact_windows_user_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Match `<Drive>:\Users\<username>` or `<Drive>:/Users/<username>` (case-insensitive).
        if i + 9 <= bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && matches!(bytes[i + 2], b'\\' | b'/')
            && bytes[i + 3..i + 8].eq_ignore_ascii_case(b"users")
            && matches!(bytes[i + 8], b'\\' | b'/')
        {
            let sep = bytes[i + 2] as char;
            let user_start = i + 9;
            // First scan ahead (bounded to 128 bytes) to see if a path separator follows a
            // Windows username containing spaces (e.g. `C:\Users\Alice Smith\AppData\...`).
            let mut scan = user_start;
            let max_scan = bytes.len().min(user_start + 128);
            let mut sep_pos = None;
            while scan < max_scan {
                match bytes[scan] {
                    b'\\' | b'/' => {
                        sep_pos = Some(scan);
                        break;
                    }
                    b'\r' | b'\n' | b'\t' | b'"' | b'\'' | b',' | b')' | b';' | b'<' | b'>' => {
                        break;
                    }
                    _ => scan += 1,
                }
            }
            let mut j = if let Some(sp) = sep_pos {
                sp
            } else {
                let mut k = user_start;
                while k < bytes.len()
                    && !matches!(
                        bytes[k],
                        b'\\' | b'/' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b',' | b')'
                    )
                {
                    k += 1;
                }
                k
            };
            out.push_str("%USERPROFILE%");
            if j < bytes.len() && matches!(bytes[j], b'\\' | b'/') {
                out.push(sep);
                j += 1;
            }
            i = j;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_ip_endpoints(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Bracketed IPv6 literal `[::1]:30120` or `[2001:db8::1]`.
        if bytes[i] == b'['
            && let Some(close_rel) = bytes[i + 1..].iter().position(|&b| b == b']')
        {
            let inner = &input[i + 1..i + 1 + close_rel];
            if inner.contains(':')
                && inner
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            {
                let mut end = i + 2 + close_rel;
                if end < bytes.len() && bytes[end] == b':' {
                    let port_start = end + 1;
                    let mut p = port_start;
                    while p < bytes.len() && bytes[p].is_ascii_digit() {
                        p += 1;
                    }
                    if p > port_start {
                        end = p;
                    }
                }
                out.push_str("[REDACTED_IP]");
                i = end;
                continue;
            }
        }
        // IPv4 address `a.b.c.d` (+ optional `:port`) when not preceded by alphanumeric/dot.
        let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.');
        if prev_ok
            && bytes[i].is_ascii_digit()
            && let Some(end) = match_ipv4_end(bytes, i)
        {
            out.push_str("[REDACTED_IP]");
            i = end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_ipv4_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    for octet_idx in 0..4 {
        let dig_start = pos;
        let mut val: u32 = 0;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() && pos - dig_start < 3 {
            val = val * 10 + u32::from(bytes[pos] - b'0');
            pos += 1;
        }
        if pos == dig_start || val > 255 {
            return None;
        }
        if octet_idx < 3 {
            if pos >= bytes.len() || bytes[pos] != b'.' {
                return None;
            }
            pos += 1;
        }
    }
    // Reject version strings like `1.0.2.1.5` or trailing digits/alpha.
    if pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'.') {
        return None;
    }
    // Consume optional `:port`.
    if pos < bytes.len() && bytes[pos] == b':' {
        let port_start = pos + 1;
        let mut p = port_start;
        while p < bytes.len() && bytes[p].is_ascii_digit() {
            p += 1;
        }
        if p > port_start {
            pos = p;
        }
    }
    Some(pos)
}

fn redact_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (line_idx, line) in input.split('\n').enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        let mut rest = line;
        while !rest.is_empty() {
            // Check for `Authorization: Bearer <tok>`, `Bearer <tok>`, `<key>=<val>`, or JSON
            // `"<key>": "<val>"` secret prefixes.
            if let Some(prefix_end) = find_next_token_prefix(rest) {
                out.push_str(&rest[..prefix_end]);
                let after = &rest[prefix_end..];
                let val_end = after
                    .find(|c: char| {
                        c.is_ascii_whitespace()
                            || matches!(c, ',' | ';' | '"' | '\'' | ')' | '}' | ']')
                    })
                    .unwrap_or(after.len());
                out.push_str("[REDACTED_TOKEN]");
                rest = &after[val_end..];
            } else {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

fn find_next_token_prefix(s: &str) -> Option<usize> {
    const LITERAL_PREFIXES: &[&str] = &[
        "authorization: bearer ",
        "bearer ",
        "priority_token=",
        "session_token=",
        "access_token=",
        "refresh_token=",
        "auth_token=",
        "token=",
        "secret=",
        "api_key=",
        "join_secret=",
    ];
    const JSON_KEYS: &[&str] = &[
        "\"priority_token\"",
        "\"session_token\"",
        "\"access_token\"",
        "\"refresh_token\"",
        "\"auth_token\"",
        "\"token\"",
        "\"secret\"",
        "\"api_key\"",
        "\"join_secret\"",
        "\"authorization\"",
    ];

    let lower = s.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut best: Option<(usize, usize)> = None;

    for &p in LITERAL_PREFIXES {
        if let Some(pos) = lower.find(p) {
            let mut end = pos + p.len();
            // Skip any extra spaces or opening quote right after `=`.
            while end < bytes.len() && bytes[end] == b' ' {
                end += 1;
            }
            if end < bytes.len() && matches!(bytes[end], b'"' | b'\'') {
                end += 1;
            }
            if best.is_none_or(|(bpos, _)| pos < bpos) {
                best = Some((pos, end));
            }
        }
    }

    // Also match JSON `"key" : "value"` or `"key": value` pairs.
    for &k in JSON_KEYS {
        let mut search = 0usize;
        while let Some(rel) = lower[search..].find(k) {
            let pos = search + rel;
            let mut cur = pos + k.len();
            while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
                cur += 1;
            }
            if cur < bytes.len() && bytes[cur] == b':' {
                cur += 1;
                while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
                    cur += 1;
                }
                if cur < bytes.len() && bytes[cur] == b'"' {
                    cur += 1;
                    // Inside JSON `"authorization": "Bearer <tok>"`, advance past `"Bearer "`.
                    if lower[cur..].starts_with("bearer ") {
                        cur += "bearer ".len();
                    }
                }
                if best.is_none_or(|(bpos, _)| pos < bpos) {
                    best = Some((pos, cur));
                }
                break;
            }
            search = pos + k.len();
        }
    }

    best.map(|(_, end)| end)
}

fn redact_player_names(input: &str, player_names: &[&str]) -> String {
    let mut current = input.to_owned();
    for &name in player_names {
        let trimmed = name.trim();
        if trimmed.len() < 2 {
            continue;
        }
        let needle = trimmed.to_ascii_lowercase();
        let mut next = String::with_capacity(current.len());
        let mut search_from = 0usize;
        let lower = current.to_ascii_lowercase();
        while let Some(rel) = lower[search_from..].find(&needle) {
            let match_start = search_from + rel;
            let match_end = match_start + needle.len();
            next.push_str(&current[search_from..match_start]);
            next.push_str("[REDACTED_PLAYER]");
            search_from = match_end;
        }
        next.push_str(&current[search_from..]);
        current = next;
    }
    current
}

/// Inputs assembled into a [`SymbolizedCrashBundle`].
pub struct CrashBundleInput<'a> {
    pub build_version: &'a str,
    pub crash_log: &'a str,
    pub stall_snapshot: &'a str,
    pub rva_frames: &'a [usize],
    pub player_names: &'a [&'a str],
}

/// PII-scrubbed, subsystem-bucketed crash & stall diagnostic bundle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SymbolizedCrashBundle {
    pub schema_version: u32,
    pub build_version: String,
    pub primary_bucket: SubsystemBucket,
    pub frames: Vec<SymbolizedFrame>,
    pub scrubbed_crash_log: String,
    pub scrubbed_stall_snapshot: String,
}

impl SymbolizedCrashBundle {
    /// Builds a PII-scrubbed, symbolized crash bundle using `index` for RVA-to-subsystem bucketing.
    pub fn build(input: CrashBundleInput<'_>, index: &RvaSymbolIndex) -> Self {
        let (frames, primary_bucket) = index.symbolize_chain(input.rva_frames);
        Self {
            schema_version: 1,
            build_version: input.build_version.to_owned(),
            primary_bucket,
            frames,
            scrubbed_crash_log: scrub_pii(input.crash_log, input.player_names),
            scrubbed_stall_snapshot: scrub_pii(input.stall_snapshot, input.player_names),
        }
    }

    /// Serializes this bundle to deterministic, strictly escaped JSON.
    pub fn to_json_pretty(&self) -> String {
        let mut out = String::with_capacity(512 + self.scrubbed_crash_log.len());
        out.push_str("{\n");
        out.push_str(&format!("  \"schema_version\": {},\n", self.schema_version));
        out.push_str(&format!(
            "  \"build_version\": \"{}\",\n",
            json_escape(&self.build_version)
        ));
        out.push_str(&format!(
            "  \"primary_bucket\": \"{}\",\n",
            self.primary_bucket.as_str()
        ));
        out.push_str("  \"frames\": [\n");
        for (idx, f) in self.frames.iter().enumerate() {
            let sym_json = match &f.nearest_symbol {
                Some(s) => format!("\"{}\"", json_escape(s)),
                None => "null".to_owned(),
            };
            let comma = if idx + 1 < self.frames.len() { "," } else { "" };
            out.push_str(&format!(
                "    {{\"rva\": \"0x{:X}\", \"symbol\": {sym_json}, \"offset\": \"0x{:X}\", \"bucket\": \"{}\"}}{comma}\n",
                f.rva,
                f.offset_in_symbol,
                f.bucket.as_str()
            ));
        }
        out.push_str("  ],\n");
        out.push_str(&format!(
            "  \"crash_log\": \"{}\",\n",
            json_escape(&self.scrubbed_crash_log)
        ));
        out.push_str(&format!(
            "  \"stall_snapshot\": \"{}\"\n",
            json_escape(&self.scrubbed_stall_snapshot)
        ));
        out.push_str("}\n");
        out
    }

    /// Writes this bundle atomically to `<data_mp>/crash-bundles/<file_name>` under SP-isolation
    /// write guards.
    pub fn write_atomic_in_data_mp(
        &self,
        data_mp: &Path,
        file_name: &str,
    ) -> io::Result<PathBuf> {
        if file_name.is_empty()
            || file_name.contains(['/', '\\', ':', '\0'])
            || file_name.contains("..")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid crash bundle filename",
            ));
        }
        let dest = data_mp.join(CRASH_BUNDLES_SUBDIR).join(file_name);
        let guarded = crate::sp_isolation::guard_mp_write_path_io(&dest)?;
        if let Some(parent) = guarded.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = guarded.with_extension("json.tmp");
        let guarded_tmp = crate::sp_isolation::guard_mp_write_path_io(&tmp)?;
        fs::write(&guarded_tmp, self.to_json_pretty())?;
        fs::rename(&guarded_tmp, &guarded)?;
        Ok(guarded)
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_pii_redacts_windows_paths_ips_tokens_and_player_names() {
        let raw = concat!(
            "crash at C:\\Users\\Alice Smith\\AppData\\Local\\AmericasM\\data-mp\\asi.log\n",
            "peer=192.168.1.44:30120 ipv6=[2001:db8::42]:30120\n",
            "Authorization: Bearer supersecretJWT12345 priority_token=deadbeef9988\n",
            "{\"token\": \"jsonTok777\", \"api_key\": \"jsonKey888\"}\n",
            "player AliceRP disconnected from C:/Users/Alice Smith/Desktop/test\n",
        );
        let clean = scrub_pii(raw, &["AliceRP"]);
        assert!(!clean.contains("Alice"));
        assert!(!clean.contains("Smith"));
        assert!(!clean.contains("192.168.1.44"));
        assert!(!clean.contains("2001:db8::42"));
        assert!(!clean.contains("supersecretJWT12345"));
        assert!(!clean.contains("deadbeef9988"));
        assert!(!clean.contains("jsonTok777"));
        assert!(!clean.contains("jsonKey888"));
        assert!(!clean.contains("AliceRP"));
        assert!(clean.contains("%USERPROFILE%\\AppData"));
        assert!(clean.contains("%USERPROFILE%/Desktop"));
        assert!(clean.contains("[REDACTED_IP]"));
        assert!(clean.contains("[REDACTED_TOKEN]"));
        assert!(clean.contains("[REDACTED_PLAYER]"));
    }

    #[test]
    fn rva_symbol_index_buckets_frames_to_subsystems_and_writes_json_bundle() {
        let mut syms = HashMap::new();
        syms.insert("script_tick_call_site".to_owned(), 0x0010_0000);
        syms.insert("pause_menu_update".to_owned(), 0x0020_0000);
        syms.insert("veh_pending_drop".to_owned(), 0x0030_0000);
        syms.insert("metaped_direct_equip_item".to_owned(), 0x0040_0000);
        let idx = RvaSymbolIndex::from_resolved_map(&syms);

        let bundle = SymbolizedCrashBundle::build(
            CrashBundleInput {
                build_version: "3.0.0-rc1",
                crash_log: "EX at C:\\Users\\Bob\\game.exe peer 203.0.113.9:30120 token=abc999",
                stall_snapshot: "stall_frames: BobPlayer stalled on vehicle sync",
                rva_frames: &[0x0030_0048, 0x0010_0010, 0x00FF_0000],
                player_names: &["BobPlayer"],
            },
            &idx,
        );

        assert_eq!(bundle.primary_bucket, SubsystemBucket::WorldSync);
        assert_eq!(bundle.frames.len(), 3);
        assert_eq!(
            bundle.frames[0].nearest_symbol.as_deref(),
            Some("veh_pending_drop")
        );
        assert_eq!(bundle.frames[0].offset_in_symbol, 0x48);
        assert_eq!(bundle.frames[1].bucket, SubsystemBucket::HostCore);
        assert_eq!(bundle.frames[2].bucket, SubsystemBucket::Unknown);

        let json = bundle.to_json_pretty();
        assert!(json.contains("\"primary_bucket\": \"world_sync\""));
        assert!(json.contains("\"symbol\": \"veh_pending_drop\""));
        assert!(!json.contains("203.0.113.9"));
        assert!(!json.contains("abc999"));
        assert!(!json.contains("BobPlayer"));

        let dir = std::env::temp_dir().join(format!(
            "am_crash_bundle_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data_mp = dir.join("data-mp");
        fs::create_dir_all(&data_mp).unwrap();
        let saved = bundle
            .write_atomic_in_data_mp(&data_mp, "bundle-001.json")
            .expect("write bundle");
        assert!(saved.exists());
        assert_eq!(fs::read_to_string(&saved).unwrap(), json);
        let _ = fs::remove_dir_all(&dir);
    }
}

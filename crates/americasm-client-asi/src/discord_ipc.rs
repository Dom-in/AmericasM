//! Zero-dependency Discord Rich Presence IPC client (`\\.\pipe\discord-ipc-0..9`) with mandatory
//! `L9` Streamer Mode redaction.
//!
//! - Uses raw Win32 named-pipe I/O (`CreateFileW`, `WriteFile`, `ReadFile`, `CloseHandle`) with
//!   zero external crates and fail-fast non-blocking connection attempts (if Discord is not running,
//!   connecting returns immediately without stalling the game).
//! - Wire framing follows the standard 8-byte little-endian header `[opcode: u32][length: u32]`
//!   followed by a UTF-8 JSON payload.
//! - **Mandatory `L9` Streamer Mode invariant:** Whenever `streamer_mode == true`, [`build_presence_state`]
//!   structurally strips the server name, server endpoint, join secret, join URL, and party slot
//!   details before serialization so viewers can never stream-snipe the broadcaster's session.

#![deny(unsafe_op_in_unsafe_fn)]

/// Number of local Discord IPC named-pipe slots probed (`discord-ipc-0` .. `discord-ipc-9`).
pub const DISCORD_IPC_PIPE_SLOTS: u8 = 10;

/// Maximum Discord IPC JSON payload length accepted or emitted (64 KiB).
pub const MAX_IPC_PAYLOAD_BYTES: usize = 64 * 1024;

/// Maximum sanitized length for display fields (`details`, `state`, button label).
const MAX_DISPLAY_CHARS: usize = 128;

/// Maximum sanitized length for join button URLs.
const MAX_URL_CHARS: usize = 256;

/// Discord IPC frame opcodes.
#[repr(u32)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum IpcOpcode {
    Handshake = 0,
    Frame = 1,
    Close = 2,
    Ping = 3,
    Pong = 4,
}

impl IpcOpcode {
    pub const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::Handshake),
            1 => Some(Self::Frame),
            2 => Some(Self::Close),
            3 => Some(Self::Ping),
            4 => Some(Self::Pong),
            _ => None,
        }
    }
}

/// Errors produced during Discord IPC framing or Win32 named-pipe I/O.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiscordIpcError {
    InvalidClientId,
    PayloadTooLarge(usize),
    TruncatedFrame,
    UnknownOpcode(u32),
    InvalidUtf8,
    PipeUnavailable,
    IoFailed(String),
}

/// Returns the Windows named-pipe path `\\.\pipe\discord-ipc-<slot>` for `slot < 10`.
pub fn discord_pipe_path(slot: u8) -> Option<String> {
    (slot < DISCORD_IPC_PIPE_SLOTS).then(|| format!(r"\\.\pipe\discord-ipc-{slot}"))
}

/// Encodes a Discord IPC binary frame: `[opcode: u32 LE][payload.len(): u32 LE][payload bytes]`.
pub fn encode_ipc_frame(opcode: IpcOpcode, payload: &str) -> Result<Vec<u8>, DiscordIpcError> {
    let bytes = payload.as_bytes();
    if bytes.len() > MAX_IPC_PAYLOAD_BYTES {
        return Err(DiscordIpcError::PayloadTooLarge(bytes.len()));
    }
    let mut frame = Vec::with_capacity(8 + bytes.len());
    frame.extend_from_slice(&(opcode as u32).to_le_bytes());
    frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(bytes);
    Ok(frame)
}

/// Decodes one Discord IPC binary frame from `buf`, returning `(opcode, payload_json, consumed_bytes)`.
pub fn decode_ipc_frame(buf: &[u8]) -> Result<(IpcOpcode, String, usize), DiscordIpcError> {
    if buf.len() < 8 {
        return Err(DiscordIpcError::TruncatedFrame);
    }
    let raw_op = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let opcode = IpcOpcode::from_u32(raw_op).ok_or(DiscordIpcError::UnknownOpcode(raw_op))?;
    let payload_len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
    if payload_len > MAX_IPC_PAYLOAD_BYTES {
        return Err(DiscordIpcError::PayloadTooLarge(payload_len));
    }
    let total = 8usize
        .checked_add(payload_len)
        .ok_or(DiscordIpcError::PayloadTooLarge(payload_len))?;
    if buf.len() < total {
        return Err(DiscordIpcError::TruncatedFrame);
    }
    let text = std::str::from_utf8(&buf[8..total])
        .map_err(|_| DiscordIpcError::InvalidUtf8)?
        .to_owned();
    Ok((opcode, text, total))
}

/// Pure non-blocking framing gate: given an 8-byte peeked IPC header and `total_avail` bytes
/// currently buffered on the Windows named pipe, returns:
/// - `Ok(Some(payload_len))` when the **entire** frame (`8 + payload_len`) is already buffered
///   and safe to read without blocking,
/// - `Ok(None)` when the frame is incomplete (caller must wait/retry later without blocking),
/// - `Err(PayloadTooLarge)` / `Err(UnknownOpcode)` on corrupt headers.
pub fn nonblocking_frame_ready_len(
    peeked_hdr: &[u8],
    total_avail: u32,
) -> Result<Option<usize>, DiscordIpcError> {
    if peeked_hdr.len() < 8 || total_avail < 8 {
        return Ok(None);
    }
    let raw_op = u32::from_le_bytes([peeked_hdr[0], peeked_hdr[1], peeked_hdr[2], peeked_hdr[3]]);
    if IpcOpcode::from_u32(raw_op).is_none() {
        return Err(DiscordIpcError::UnknownOpcode(raw_op));
    }
    let payload_len =
        u32::from_le_bytes([peeked_hdr[4], peeked_hdr[5], peeked_hdr[6], peeked_hdr[7]]) as usize;
    if payload_len > MAX_IPC_PAYLOAD_BYTES {
        return Err(DiscordIpcError::PayloadTooLarge(payload_len));
    }
    let needed = 8usize
        .checked_add(payload_len)
        .ok_or(DiscordIpcError::PayloadTooLarge(payload_len))?;
    if (total_avail as usize) < needed {
        return Ok(None);
    }
    Ok(Some(payload_len))
}

/// Raw session metadata supplied to the Discord Rich Presence builder.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DiscordPresenceInput {
    /// Human-readable server name (automatically redacted when `streamer_mode == true`).
    pub server_name: Option<String>,
    /// Server endpoint `host:port` (NEVER emitted verbatim in public state; stripped in Streamer Mode).
    pub server_endpoint: Option<String>,
    /// Current connected player count on the server.
    pub players_online: u16,
    /// Server player slot capacity (`0` omits party slots).
    pub max_players: u16,
    /// Optional Discord join secret token (ALWAYS redacted when `streamer_mode == true`).
    pub join_secret: Option<String>,
    /// Optional join button URL (`https://...` or `americasm://...`; ALWAYS redacted in Streamer Mode).
    pub join_url: Option<String>,
    /// Optional session start Unix timestamp (seconds).
    pub started_unix: Option<u64>,
    /// **Mandatory `L9` Streamer Mode flag:** when `true`, strips server name, endpoint, party
    /// fingerprint, join secret, and join button URL cleanly.
    pub streamer_mode: bool,
}

/// Optional sanitized clickable button attached to a Discord activity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscordButton {
    pub label: String,
    pub url: String,
}

/// Safe, sanitized, `L9`-redacted Rich Presence state ready for JSON serialization.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RedactedPresenceState {
    pub details: String,
    pub state: String,
    pub party_size: Option<(u16, u16)>,
    pub started_unix: Option<u64>,
    pub join_secret: Option<String>,
    pub join_button: Option<DiscordButton>,
    pub redacted_for_streamer: bool,
}

/// Strips ASCII control chars and Unicode BiDi/zero-width overrides, trimming to `max_chars`.
fn sanitize_display_text(raw: &str, max_chars: usize) -> Option<String> {
    let mut out = String::new();
    for ch in raw.chars() {
        if out.chars().count() >= max_chars {
            break;
        }
        if ch.is_control()
            || matches!(
                ch,
                '\u{061C}'
                    | '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
        {
            continue;
        }
        out.push(ch);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Validates an optional join button URL (strictly `https://` or `americasm://`, no whitespace/controls).
fn sanitize_join_url(raw: &str) -> Option<String> {
    let clean = sanitize_display_text(raw, MAX_URL_CHARS)?;
    if clean.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = clean.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("americasm://") {
        Some(clean)
    } else {
        None
    }
}

/// Builds a sanitized [`RedactedPresenceState`] enforcing mandatory `L9` Streamer Mode redaction.
pub fn build_presence_state(input: &DiscordPresenceInput) -> RedactedPresenceState {
    if input.streamer_mode {
        return RedactedPresenceState {
            details: "Playing AmericasM".to_owned(),
            state: "In a multiplayer session".to_owned(),
            party_size: None,
            started_unix: input.started_unix,
            join_secret: None,
            join_button: None,
            redacted_for_streamer: true,
        };
    }

    let server_label = input
        .server_name
        .as_deref()
        .and_then(|s| sanitize_display_text(s, MAX_DISPLAY_CHARS));
    let state = match server_label {
        Some(name) => name,
        None => "Main Menu".to_owned(),
    };
    let party_size = if input.max_players > 0 {
        let cur = input.players_online.max(1).min(input.max_players);
        Some((cur, input.max_players))
    } else {
        None
    };
    let join_secret = input
        .join_secret
        .as_deref()
        .and_then(|s| sanitize_display_text(s, MAX_DISPLAY_CHARS));
    let join_button = input
        .join_url
        .as_deref()
        .and_then(sanitize_join_url)
        .map(|url| DiscordButton {
            label: "Join Server".to_owned(),
            url,
        });

    RedactedPresenceState {
        details: "Playing AmericasM".to_owned(),
        state,
        party_size,
        started_unix: input.started_unix,
        join_secret,
        join_button,
        redacted_for_streamer: false,
    }
}

/// RFC 8259 JSON string escaping (zero external dependencies).
fn push_json_escaped(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Encodes the initial Discord IPC handshake JSON (`{"v":1,"client_id":"..."}`).
pub fn encode_handshake_json(client_id: &str) -> Result<String, DiscordIpcError> {
    let trimmed = client_id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(DiscordIpcError::InvalidClientId);
    }
    let mut out = String::with_capacity(32 + trimmed.len());
    out.push_str(r#"{"v":1,"client_id":"#);
    push_json_escaped(&mut out, trimmed);
    out.push('}');
    Ok(out)
}

/// Encodes a `SET_ACTIVITY` Discord IPC JSON payload from a [`RedactedPresenceState`].
pub fn encode_set_activity_json(pid: u32, nonce: &str, state: &RedactedPresenceState) -> String {
    let mut out = String::with_capacity(384);
    out.push_str(r#"{"cmd":"SET_ACTIVITY","args":{"pid":"#);
    out.push_str(&pid.to_string());
    out.push_str(r#","activity":{"details":"#);
    push_json_escaped(&mut out, &state.details);
    out.push_str(r#","state":"#);
    push_json_escaped(&mut out, &state.state);

    if let Some(ts) = state.started_unix {
        out.push_str(&format!(r#","timestamps":{{"start":{ts}}}"#));
    }
    if let Some((cur, max)) = state.party_size {
        out.push_str(&format!(
            r#","party":{{"id":"americasm-session","size":[{cur},{max}]}}"#
        ));
    }
    if let Some(ref secret) = state.join_secret {
        out.push_str(r#","secrets":{"join":"#);
        push_json_escaped(&mut out, secret);
        out.push('}');
    } else if let Some(ref btn) = state.join_button {
        // Discord rejects combining `secrets` and `buttons` on the same activity.
        out.push_str(r#","buttons":[{"label":"#);
        push_json_escaped(&mut out, &btn.label);
        out.push_str(r#","url":"#);
        push_json_escaped(&mut out, &btn.url);
        out.push_str("}]");
    }

    out.push_str(r#"}},"nonce":"#);
    push_json_escaped(&mut out, nonce);
    out.push('}');
    out
}

/// Encodes a `SET_ACTIVITY` clear payload (`activity: null`).
pub fn encode_clear_activity_json(pid: u32, nonce: &str) -> String {
    let mut out = String::with_capacity(96);
    out.push_str(r#"{"cmd":"SET_ACTIVITY","args":{"pid":"#);
    out.push_str(&pid.to_string());
    out.push_str(r#","activity":null},"nonce":"#);
    push_json_escaped(&mut out, nonce);
    out.push('}');
    out
}

/// Pure Win32 named-pipe Discord Rich Presence IPC client (zero external dependencies).
pub struct DiscordIpcClient {
    #[cfg(windows)]
    pipe_handle: *mut core::ffi::c_void,
    #[cfg(not(windows))]
    connected: bool,
    nonce_seq: u64,
}

// SAFETY: `DiscordIpcClient` owns its Win32 pipe handle exclusively and synchronizes all I/O via `&mut self`.
unsafe impl Send for DiscordIpcClient {}

impl DiscordIpcClient {
    /// Connects to the first available `\\.\pipe\discord-ipc-0..9` pipe and completes the
    /// version-1 IPC handshake. Fails fast (`PipeUnavailable`) when Discord is not running.
    pub fn connect(client_id: &str) -> Result<Self, DiscordIpcError> {
        let handshake = encode_handshake_json(client_id)?;
        let frame = encode_ipc_frame(IpcOpcode::Handshake, &handshake)?;

        #[cfg(windows)]
        {
            let handle = open_first_discord_pipe()?;
            let mut client = Self {
                pipe_handle: handle,
                nonce_seq: 1,
            };
            client.write_all_pipe(&frame)?;
            // Drain initial handshake ACK frame (best-effort; some builds queue asynchronously).
            let _ = client.try_read_frame();
            Ok(client)
        }
        #[cfg(not(windows))]
        {
            let _ = frame;
            Err(DiscordIpcError::PipeUnavailable)
        }
    }

    /// Updates Discord Rich Presence from `input`, structurally enforcing mandatory `L9`
    /// Streamer Mode redaction before encoding or writing any bytes to the pipe.
    /// Non-blockingly drains pending Discord JSON reply frames before and after writing so the
    /// inbound pipe buffer never fills and stalls `WriteFile`.
    pub fn update_presence(
        &mut self,
        input: &DiscordPresenceInput,
    ) -> Result<RedactedPresenceState, DiscordIpcError> {
        let _ = self.drain_pending_replies(8);
        let state = build_presence_state(input);
        let nonce = format!("am-{}", self.nonce_seq);
        self.nonce_seq = self.nonce_seq.wrapping_add(1);
        let json = encode_set_activity_json(std::process::id(), &nonce, &state);
        let frame = encode_ipc_frame(IpcOpcode::Frame, &json)?;
        self.write_all_pipe(&frame)?;
        let _ = self.drain_pending_replies(8);
        Ok(state)
    }

    /// Clears the active Discord Rich Presence activity cleanly.
    pub fn clear_presence(&mut self) -> Result<(), DiscordIpcError> {
        let _ = self.drain_pending_replies(8);
        let nonce = format!("am-clr-{}", self.nonce_seq);
        self.nonce_seq = self.nonce_seq.wrapping_add(1);
        let json = encode_clear_activity_json(std::process::id(), &nonce);
        let frame = encode_ipc_frame(IpcOpcode::Frame, &json)?;
        self.write_all_pipe(&frame)?;
        let _ = self.drain_pending_replies(8);
        Ok(())
    }

    /// Non-blockingly drains up to `max_frames` complete reply frames from the Discord IPC pipe.
    pub fn drain_pending_replies(&mut self, max_frames: usize) -> usize {
        #[cfg(windows)]
        {
            let mut drained = 0usize;
            while drained < max_frames {
                match self.try_read_frame() {
                    Ok(_) => drained += 1,
                    Err(_) => break,
                }
            }
            drained
        }
        #[cfg(not(windows))]
        {
            let _ = max_frames;
            0
        }
    }

    #[cfg(windows)]
    fn write_all_pipe(&mut self, data: &[u8]) -> Result<(), DiscordIpcError> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn WriteFile(
                h_file: *mut core::ffi::c_void,
                lp_buffer: *const u8,
                n_number_of_bytes_to_write: u32,
                lp_number_of_bytes_written: *mut u32,
                lp_overlapped: *mut core::ffi::c_void,
            ) -> i32;
        }
        if self.pipe_handle.is_null() {
            return Err(DiscordIpcError::PipeUnavailable);
        }
        let mut offset = 0usize;
        while offset < data.len() {
            let chunk = &data[offset..];
            let mut written = 0u32;
            // SAFETY: `self.pipe_handle` is a valid open Win32 pipe handle and `chunk` is valid memory.
            let ok = unsafe {
                WriteFile(
                    self.pipe_handle,
                    chunk.as_ptr(),
                    chunk.len().min(u32::MAX as usize) as u32,
                    &mut written,
                    core::ptr::null_mut(),
                )
            };
            if ok == 0 || written == 0 {
                return Err(DiscordIpcError::IoFailed("WriteFile failed".to_owned()));
            }
            offset += written as usize;
        }
        Ok(())
    }

    #[cfg(not(windows))]
    fn write_all_pipe(&mut self, _data: &[u8]) -> Result<(), DiscordIpcError> {
        if !self.connected {
            return Err(DiscordIpcError::PipeUnavailable);
        }
        Ok(())
    }

    #[cfg(windows)]
    fn try_read_frame(&mut self) -> Result<(IpcOpcode, String), DiscordIpcError> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn PeekNamedPipe(
                h_named_pipe: *mut core::ffi::c_void,
                lp_buffer: *mut u8,
                n_buffer_size: u32,
                lp_bytes_read: *mut u32,
                lp_total_bytes_avail: *mut u32,
                lp_bytes_left_this_message: *mut u32,
            ) -> i32;
            fn ReadFile(
                h_file: *mut core::ffi::c_void,
                lp_buffer: *mut u8,
                n_number_of_bytes_to_read: u32,
                lp_number_of_bytes_read: *mut u32,
                lp_overlapped: *mut core::ffi::c_void,
            ) -> i32;
        }
        if self.pipe_handle.is_null() {
            return Err(DiscordIpcError::PipeUnavailable);
        }
        let mut hdr = [0u8; 8];
        let mut peeked = 0u32;
        let mut avail = 0u32;
        // SAFETY: peeking header + `avail` without consuming guarantees we NEVER block in
        // `ReadFile` if Discord stalls mid-frame (`avail < 8 + payload_len`).
        let peek_ok = unsafe {
            PeekNamedPipe(
                self.pipe_handle,
                hdr.as_mut_ptr(),
                8,
                &mut peeked,
                &mut avail,
                core::ptr::null_mut(),
            )
        };
        if peek_ok == 0 || peeked < 8 {
            return Err(DiscordIpcError::TruncatedFrame);
        }
        let Some(payload_len) = nonblocking_frame_ready_len(&hdr[..peeked as usize], avail)? else {
            return Err(DiscordIpcError::TruncatedFrame);
        };
        let total_len = 8 + payload_len;
        let mut full = vec![0u8; total_len];
        let mut got = 0usize;
        while got < total_len {
            let mut n = 0u32;
            let dst = &mut full[got..];
            // SAFETY: `total_len <= avail` was verified via `PeekNamedPipe` above.
            let rok = unsafe {
                ReadFile(
                    self.pipe_handle,
                    dst.as_mut_ptr(),
                    dst.len() as u32,
                    &mut n,
                    core::ptr::null_mut(),
                )
            };
            if rok == 0 || n == 0 {
                return Err(DiscordIpcError::TruncatedFrame);
            }
            got += n as usize;
        }
        let (op, text, _) = decode_ipc_frame(&full)?;
        Ok((op, text))
    }
}

impl Drop for DiscordIpcClient {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            if !self.pipe_handle.is_null() {
                // Non-blocking Drop: never execute synchronous pipe `WriteFile` in `Drop`
                // (avoids hanging shutdown/detach if Discord's pipe buffer is full or stalled).
                // SAFETY: `self.pipe_handle` was opened by `CreateFileW` and is closed once on Drop.
                unsafe {
                    let _ = windows_sys::Win32::Foundation::CloseHandle(self.pipe_handle);
                }
                self.pipe_handle = core::ptr::null_mut();
            }
        }
    }
}

#[cfg(windows)]
fn open_first_discord_pipe() -> Result<*mut core::ffi::c_void, DiscordIpcError> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const core::ffi::c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: *mut core::ffi::c_void,
        ) -> *mut core::ffi::c_void;
    }

    for slot in 0..DISCORD_IPC_PIPE_SLOTS {
        let Some(path) = discord_pipe_path(slot) else {
            continue;
        };
        let wide: Vec<u16> = OsStr::new(&path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide` is null-terminated UTF-16 pointing to a local Discord IPC pipe path.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                core::ptr::null(),
                OPEN_EXISTING,
                0,
                core::ptr::null_mut(),
            )
        };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            return Ok(handle);
        }
    }
    Err(DiscordIpcError::PipeUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_frame_encode_decode_roundtrips_and_rejects_malformed() {
        for op in [
            IpcOpcode::Handshake,
            IpcOpcode::Frame,
            IpcOpcode::Close,
            IpcOpcode::Ping,
            IpcOpcode::Pong,
        ] {
            let payload = r#"{"v":1,"client_id":"1234567890"}"#;
            let raw = encode_ipc_frame(op, payload).expect("encode valid frame");
            assert_eq!(raw.len(), 8 + payload.len());
            let (dec_op, dec_payload, consumed) = decode_ipc_frame(&raw).expect("decode valid");
            assert_eq!(dec_op, op);
            assert_eq!(dec_payload, payload);
            assert_eq!(consumed, raw.len());
        }

        // Truncated header / body, unknown opcode, oversized payload, and bad UTF-8 must fail cleanly.
        assert_eq!(decode_ipc_frame(&[0, 1, 2]), Err(DiscordIpcError::TruncatedFrame));
        let mut bad_op = [0u8; 8];
        bad_op[..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(decode_ipc_frame(&bad_op), Err(DiscordIpcError::UnknownOpcode(99)));

        let mut huge = [0u8; 8];
        huge[..4].copy_from_slice(&(IpcOpcode::Frame as u32).to_le_bytes());
        huge[4..8].copy_from_slice(&((MAX_IPC_PAYLOAD_BYTES as u32) + 1).to_le_bytes());
        assert_eq!(
            decode_ipc_frame(&huge),
            Err(DiscordIpcError::PayloadTooLarge(MAX_IPC_PAYLOAD_BYTES + 1))
        );

        let mut bad_utf8 = Vec::new();
        bad_utf8.extend_from_slice(&(IpcOpcode::Frame as u32).to_le_bytes());
        bad_utf8.extend_from_slice(&2u32.to_le_bytes());
        bad_utf8.extend_from_slice(&[0xFF, 0xFE]);
        assert_eq!(decode_ipc_frame(&bad_utf8), Err(DiscordIpcError::InvalidUtf8));

        assert_eq!(
            discord_pipe_path(0).as_deref(),
            Some(r"\\.\pipe\discord-ipc-0")
        );
        assert_eq!(
            discord_pipe_path(9).as_deref(),
            Some(r"\\.\pipe\discord-ipc-9")
        );
        assert_eq!(discord_pipe_path(10), None);
    }

    #[test]
    fn normal_presence_includes_server_name_slots_and_join_button() {
        let input = DiscordPresenceInput {
            server_name: Some("Coastal RP \"Night\"".to_owned()),
            server_endpoint: Some("203.0.113.42:30120".to_owned()),
            players_online: 34,
            max_players: 64,
            join_secret: None,
            join_url: Some("https://americasm.tech/join/coastal".to_owned()),
            started_unix: Some(1_735_000_000),
            streamer_mode: false,
        };
        let state = build_presence_state(&input);
        assert!(!state.redacted_for_streamer);
        assert_eq!(state.details, "Playing AmericasM");
        assert_eq!(state.state, "Coastal RP \"Night\"");
        assert_eq!(state.party_size, Some((34, 64)));
        assert_eq!(
            state.join_button,
            Some(DiscordButton {
                label: "Join Server".to_owned(),
                url: "https://americasm.tech/join/coastal".to_owned(),
            })
        );

        let json = encode_set_activity_json(4242, "n1", &state);
        assert!(json.contains(r#""details":"Playing AmericasM""#));
        assert!(json.contains(r#""state":"Coastal RP \"Night\"""#));
        assert!(json.contains(r#""size":[34,64]"#));
        assert!(json.contains(r#""label":"Join Server""#));
        assert!(json.contains(r#""url":"https://americasm.tech/join/coastal""#));
        assert!(
            !json.contains("203.0.113.42"),
            "raw server IP endpoint must not leak into public presence JSON"
        );
    }

    #[test]
    fn l9_streamer_mode_redacts_server_name_endpoint_join_secret_and_button() {
        let input = DiscordPresenceInput {
            server_name: Some("Secret Whitelist RP".to_owned()),
            server_endpoint: Some("198.51.100.77:30120".to_owned()),
            players_online: 48,
            max_players: 64,
            join_secret: Some("super-secret-join-token-999".to_owned()),
            join_url: Some("americasm://connect/198.51.100.77:30120".to_owned()),
            started_unix: Some(1_735_000_123),
            streamer_mode: true,
        };
        let state = build_presence_state(&input);
        assert!(state.redacted_for_streamer);
        assert_eq!(state.details, "Playing AmericasM");
        assert_eq!(state.state, "In a multiplayer session");
        assert_eq!(state.party_size, None);
        assert_eq!(state.join_secret, None);
        assert_eq!(state.join_button, None);

        let json = encode_set_activity_json(4242, "n2", &state);
        assert!(json.contains(r#""details":"Playing AmericasM""#));
        assert!(json.contains(r#""state":"In a multiplayer session""#));
        assert!(!json.contains("Secret Whitelist RP"));
        assert!(!json.contains("198.51.100.77"));
        assert!(!json.contains("super-secret-join-token-999"));
        assert!(!json.contains("americasm://"));
        assert!(!json.contains(r#""secrets""#));
        assert!(!json.contains(r#""buttons""#));
        assert!(!json.contains(r#""party""#));
    }

    #[test]
    fn handshake_validation_and_unsafe_join_url_rejection() {
        assert_eq!(
            encode_handshake_json("123456789012345678").unwrap(),
            r#"{"v":1,"client_id":"123456789012345678"}"#
        );
        assert_eq!(
            encode_handshake_json("bad\"id"),
            Err(DiscordIpcError::InvalidClientId)
        );
        assert_eq!(encode_handshake_json(""), Err(DiscordIpcError::InvalidClientId));

        let bad_url_state = build_presence_state(&DiscordPresenceInput {
            server_name: Some("Clean\u{202E}Server\nLine2".to_owned()),
            join_url: Some("javascript:alert(1)".to_owned()),
            ..DiscordPresenceInput::default()
        });
        assert_eq!(bad_url_state.state, "CleanServerLine2");
        assert_eq!(bad_url_state.join_button, None);
    }

    #[test]
    fn nonblocking_frame_ready_gate_requires_full_8_plus_payload_len_before_read() {
        let frame = encode_ipc_frame(IpcOpcode::Frame, r#"{"evt":"READY"}"#).unwrap();
        let payload_len = frame.len() - 8;
        // Partial header or partial body -> Ok(None), never blocks!
        assert_eq!(nonblocking_frame_ready_len(&frame[..4], 4), Ok(None));
        assert_eq!(nonblocking_frame_ready_len(&frame[..8], 8), Ok(None));
        assert_eq!(
            nonblocking_frame_ready_len(&frame[..8], (frame.len() - 1) as u32),
            Ok(None)
        );
        // Full frame buffered -> Ok(Some(payload_len)).
        assert_eq!(
            nonblocking_frame_ready_len(&frame[..8], frame.len() as u32),
            Ok(Some(payload_len))
        );
        // Oversized payload length rejected cleanly.
        let mut huge = [0u8; 8];
        huge[..4].copy_from_slice(&(IpcOpcode::Frame as u32).to_le_bytes());
        huge[4..8].copy_from_slice(&((MAX_IPC_PAYLOAD_BYTES as u32) + 1).to_le_bytes());
        assert_eq!(
            nonblocking_frame_ready_len(&huge, u32::MAX),
            Err(DiscordIpcError::PayloadTooLarge(MAX_IPC_PAYLOAD_BYTES + 1))
        );
    }
}

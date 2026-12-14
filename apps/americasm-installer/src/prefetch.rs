//! `L4a` Explicit Parallel Asset Pre-Fetcher (`apps/americasm-installer/src/prefetch.rs`).
//!
//! Pure-stdlib bounded 6-worker parallel HTTP/1.1 Keep-Alive `Range` downloader designed for
//! **explicit user-clicked** server asset pre-downloads (never silent on hover!):
//! - Verifies every downloaded file's BLAKE3 digest against the server manifest `(blake3, size)`
//!   before committing atomically from `.part` to `<cache_dir>/<blake3_hex>`.
//! - Supports resumable `.part` staging via HTTP `Range: bytes=<offset>-` (`206 Partial Content`)
//!   with seamless fallback to full `200 OK` downloads when a server omits range support.
//! - Reports per-file and aggregate byte/file progress to caller-supplied UI callbacks.

#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Default (and maximum) parallel HTTP/1.1 Keep-Alive worker count.
pub const DEFAULT_PREFETCH_WORKERS: usize = 6;
pub const MAX_PREFETCH_WORKERS: usize = 6;

/// Maximum single asset size accepted by the prefetcher (256 MiB).
pub const MAX_PREFETCH_ASSET_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum number of manifest asset entries accepted in one prefetch job.
pub const MAX_PREFETCH_MANIFEST_ASSETS: usize = 2048;

/// Maximum aggregate byte budget across all assets in a single prefetch job (4 GiB).
pub const MAX_PREFETCH_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Maximum HTTP response header block size accepted from an asset endpoint (16 KiB).
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;

/// Chunk size used for streaming socket reads and BLAKE3 verification (32 KiB).
const IO_CHUNK_BYTES: usize = 32 * 1024;

/// Explicit trigger provenance required to start a prefetch job.
///
/// Prevents accidental background or hover-triggered downloads: only [`Self::UserClicked`] is
/// permitted to perform network I/O.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PrefetchTrigger {
    /// User explicitly clicked the "Pre-download" / "Join" button for this server.
    UserClicked,
    /// Hover / passive preview — structurally refused by [`prefetch_assets_parallel`].
    HoverPreview,
}

/// One asset entry from a server's advertised manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrefetchAssetSpec {
    /// Expected 64-character lowercase hexadecimal BLAKE3 digest.
    pub blake3_hex: String,
    /// Expected exact asset byte length (`1..=MAX_PREFETCH_ASSET_BYTES`).
    pub expected_size: u64,
    /// HTTP request target path on the asset host (e.g. `"/assets/<blake3>"`).
    pub url_path: String,
}

/// Configuration for [`prefetch_assets_parallel`].
#[derive(Clone, Debug)]
pub struct PrefetchConfig {
    /// Explicit provenance; MUST be [`PrefetchTrigger::UserClicked`].
    pub trigger: PrefetchTrigger,
    /// Asset HTTP host (`"host:port"`, e.g. `"127.0.0.1:30121"` or `"assets.example.com:80"`).
    pub host_port: String,
    /// Destination BLAKE3 resource-cache directory (`<data-mp>/resource-cache`).
    pub cache_dir: PathBuf,
    /// Parallel worker count (clamped to `1..=MAX_PREFETCH_WORKERS`).
    pub max_workers: usize,
    /// Per-socket connect/read/write timeout.
    pub io_timeout: Duration,
    /// Optional cooperative cancellation flag tripped on launcher close / game join.
    pub cancel: Option<Arc<AtomicBool>>,
    /// Test-only opt-in allowing loopback hosts for local mock HTTP tests (always `false` in
    /// release builds and in `explicit_user_click`).
    #[cfg_attr(not(any(test, debug_assertions)), allow(dead_code))]
    allow_non_public_hosts: bool,
}

impl PrefetchConfig {
    pub fn explicit_user_click(host_port: impl Into<String>, cache_dir: PathBuf) -> Self {
        Self {
            trigger: PrefetchTrigger::UserClicked,
            host_port: host_port.into(),
            cache_dir,
            max_workers: DEFAULT_PREFETCH_WORKERS,
            io_timeout: Duration::from_secs(10),
            cancel: None,
            allow_non_public_hosts: false,
        }
    }

    /// Test-only helper enabling loopback mock servers in debug/test binaries (compile-time no-op
    /// in release builds so production binaries can never bypass SSRF protection).
    #[doc(hidden)]
    #[cfg_attr(not(any(test, debug_assertions)), allow(unused_mut))]
    pub fn with_loopback_test_opt_in(mut self) -> Self {
        #[cfg(any(test, debug_assertions))]
        {
            self.allow_non_public_hosts = true;
        }
        self
    }
}

/// Incremental progress snapshot emitted to UI callbacks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrefetchProgress {
    pub asset_blake3: String,
    pub file_bytes_done: u64,
    pub file_bytes_total: u64,
    pub total_bytes_done: u64,
    pub total_bytes: u64,
    pub files_completed: usize,
    pub files_total: usize,
    pub from_cache: bool,
}

/// Summary returned when all manifest assets are cached and BLAKE3-verified.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrefetchReport {
    pub total_files: usize,
    pub downloaded_files: usize,
    pub cached_files: usize,
    pub resumed_files: usize,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub elapsed_ms: u64,
}

/// Errors produced by [`prefetch_assets_parallel`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PrefetchError {
    /// Refused because caller did not supply [`PrefetchTrigger::UserClicked`].
    RequiresExplicitUserClick,
    InvalidSpec(String),
    InvalidHost(String),
    HttpStatus {
        url_path: String,
        status: u16,
    },
    SizeMismatch {
        blake3_hex: String,
        expected: u64,
        actual: u64,
    },
    HashMismatch {
        expected: String,
        actual: String,
    },
    Cancelled,
    Io(String),
}

impl std::fmt::Display for PrefetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RequiresExplicitUserClick => {
                write!(f, "asset prefetch requires an explicit user click")
            }
            Self::InvalidSpec(msg) => write!(f, "invalid prefetch spec: {msg}"),
            Self::InvalidHost(msg) => write!(f, "invalid asset host: {msg}"),
            Self::HttpStatus { url_path, status } => {
                write!(f, "HTTP {status} fetching '{url_path}'")
            }
            Self::SizeMismatch {
                blake3_hex,
                expected,
                actual,
            } => write!(
                f,
                "size mismatch for {blake3_hex}: expected {expected} bytes, got {actual}"
            ),
            Self::HashMismatch { expected, actual } => {
                write!(f, "BLAKE3 mismatch: expected {expected}, got {actual}")
            }
            Self::Cancelled => write!(f, "asset prefetch cancelled"),
            Self::Io(msg) => write!(f, "prefetch I/O error: {msg}"),
        }
    }
}

impl std::error::Error for PrefetchError {}

fn is_valid_blake3_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_spec(spec: &PrefetchAssetSpec) -> Result<(), PrefetchError> {
    if !is_valid_blake3_hex(&spec.blake3_hex) {
        return Err(PrefetchError::InvalidSpec(format!(
            "invalid blake3 hex '{}'",
            spec.blake3_hex
        )));
    }
    if spec.expected_size == 0 || spec.expected_size > MAX_PREFETCH_ASSET_BYTES {
        return Err(PrefetchError::InvalidSpec(format!(
            "asset size {} out of bounds",
            spec.expected_size
        )));
    }
    if !spec.url_path.starts_with('/')
        || spec.url_path.len() > 512
        || spec.url_path.contains("..")
        || spec.url_path.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return Err(PrefetchError::InvalidSpec(format!(
            "invalid url_path '{}'",
            spec.url_path
        )));
    }
    Ok(())
}

/// Strict SSRF guard: returns `true` ONLY for globally routable unicast IPs (matching
/// `americasm-proto/src/browser.rs::is_globally_routable_ip`).
pub fn is_globally_routable_ip(ip: IpAddr) -> bool {
    let canon = match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
    };
    match canon {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            let is_this_network = octets[0] == 0;
            let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
            let is_ietf_protocol = octets[0] == 192 && octets[1] == 0 && octets[2] == 0;
            let is_benchmark = octets[0] == 198 && (octets[1] & 0xfe) == 18;
            let is_reserved = octets[0] >= 240;
            !(is_this_network
                || v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || is_cgnat
                || is_ietf_protocol
                || is_benchmark
                || is_reserved)
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            let is_ipv4_compat = segs[0] == 0
                && segs[1] == 0
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0;
            let is_ipv4_translated = segs[0] == 0
                && segs[1] == 0
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0xffff
                && segs[5] == 0;
            let is_6to4 = segs[0] == 0x2002;
            let is_ula = (segs[0] & 0xfe00) == 0xfc00;
            let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
            let is_site_local = (segs[0] & 0xffc0) == 0xfec0;
            let is_nat64 = (segs[0] == 0x0064 && segs[1] == 0xff9b)
                && ((segs[2] == 0 && segs[3] == 0 && segs[4] == 0 && segs[5] == 0)
                    || segs[2] == 0x0001);
            let is_discard = segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0;
            let is_teredo_or_ietf = segs[0] == 0x2001 && (segs[1] & 0xfe00) == 0;
            let is_documentation = segs[0] == 0x2001 && segs[1] == 0x0db8;
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || is_ipv4_compat
                || is_ipv4_translated
                || is_6to4
                || is_ula
                || is_link_local
                || is_site_local
                || is_nat64
                || is_discard
                || is_teredo_or_ietf
                || is_documentation)
        }
    }
}

fn validate_host_port(host_port: &str, allow_non_public: bool) -> Result<SocketAddr, PrefetchError> {
    let trimmed = host_port.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return Err(PrefetchError::InvalidHost(trimmed.to_owned()));
    }
    let resolved: Vec<SocketAddr> = trimmed
        .to_socket_addrs()
        .map_err(|e| PrefetchError::InvalidHost(format!("{trimmed}: {e}")))?
        .collect();
    if resolved.is_empty() {
        return Err(PrefetchError::InvalidHost(trimmed.to_owned()));
    }
    if !allow_non_public {
        for addr in &resolved {
            if !is_globally_routable_ip(addr.ip()) {
                return Err(PrefetchError::InvalidHost(format!(
                    "{trimmed} resolves to non-public address {}",
                    addr.ip()
                )));
            }
        }
    }
    Ok(resolved[0])
}

fn hash_file_blake3(path: &Path) -> io::Result<(u64, String)> {
    let mut f = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; IO_CHUNK_BYTES];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, hasher.finalize().to_hex().to_string()))
}

struct ParsedHttpHead {
    status: u16,
    content_length: Option<u64>,
    content_range_start: Option<u64>,
    keep_alive: bool,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_http_head(raw: &[u8]) -> Result<ParsedHttpHead, PrefetchError> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| PrefetchError::Io("non-UTF8 HTTP response headers".to_owned()))?;
    let mut lines = text.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| PrefetchError::Io("empty HTTP response".to_owned()))?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or("");
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| PrefetchError::Io(format!("malformed HTTP status line: {status_line}")))?;

    let mut content_length = None;
    let mut content_range_start = None;
    let mut keep_alive = version.eq_ignore_ascii_case("HTTP/1.1");

    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse::<u64>().ok();
            } else if key.eq_ignore_ascii_case("connection") {
                if val.eq_ignore_ascii_case("close") {
                    keep_alive = false;
                } else if val.eq_ignore_ascii_case("keep-alive") {
                    keep_alive = true;
                }
            } else if key.eq_ignore_ascii_case("transfer-encoding") {
                return Err(PrefetchError::Io(
                    "Transfer-Encoding is not supported by asset prefetcher".to_owned(),
                ));
            } else if key.eq_ignore_ascii_case("content-range") {
                // Expected format: `bytes <start>-<end>/<total>`
                if let Some(after) = val.strip_prefix("bytes ")
                    && let Some((start_str, _)) = after.split_once('-')
                {
                    content_range_start = start_str.trim().parse::<u64>().ok();
                }
            }
        }
    }

    Ok(ParsedHttpHead {
        status,
        content_length,
        content_range_start,
        keep_alive,
    })
}

/// Reusable HTTP/1.1 Keep-Alive connection owned by a single prefetch worker thread.
struct KeepAliveClient {
    addr: SocketAddr,
    host_header: String,
    timeout: Duration,
    stream: Option<TcpStream>,
}

impl KeepAliveClient {
    fn new(addr: SocketAddr, host_header: String, timeout: Duration) -> Self {
        Self {
            addr,
            host_header,
            timeout,
            stream: None,
        }
    }

    fn take_or_connect(&mut self) -> Result<(TcpStream, bool), PrefetchError> {
        if let Some(s) = self.stream.take() {
            return Ok((s, true));
        }
        let s = TcpStream::connect_timeout(&self.addr, self.timeout)
            .map_err(|e| PrefetchError::Io(format!("connect {}: {e}", self.addr)))?;
        let _ = s.set_read_timeout(Some(self.timeout));
        let _ = s.set_write_timeout(Some(self.timeout));
        let _ = s.set_nodelay(true);
        Ok((s, false))
    }

    /// Sends one HTTP/1.1 Keep-Alive GET (with optional `Range: bytes=<offset>-`) and streams
    /// body chunks into `on_chunk`, retrying once automatically if a pooled keep-alive socket EOFs.
    fn fetch_into<S, H, F>(
        &mut self,
        url_path: &str,
        range_start: Option<u64>,
        mut on_head: H,
        mut on_chunk: F,
    ) -> Result<(S, u64), PrefetchError>
    where
        H: FnMut(&ParsedHttpHead) -> Result<S, PrefetchError>,
        F: FnMut(&mut S, &[u8]) -> Result<(), PrefetchError>,
    {
        for attempt in 0..2 {
            let req = match range_start {
                Some(offset) => format!(
                    "GET {url_path} HTTP/1.1\r\nHost: {}\r\nRange: bytes={offset}-\r\nConnection: keep-alive\r\n\r\n",
                    self.host_header
                ),
                None => format!(
                    "GET {url_path} HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\n\r\n",
                    self.host_header
                ),
            };
            let (mut stream, had_pooled) = self.take_or_connect()?;
            if let Err(e) = stream.write_all(req.as_bytes()) {
                if had_pooled && attempt == 0 {
                    continue;
                }
                return Err(PrefetchError::Io(format!("write request: {e}")));
            }

            let mut hdr_buf = Vec::with_capacity(512);
            let mut tmp = [0u8; 4096];
            let hdr_end = loop {
                match stream.read(&mut tmp) {
                    Ok(0) => {
                        if had_pooled && attempt == 0 && hdr_buf.is_empty() {
                            break None;
                        }
                        return Err(PrefetchError::Io(
                            "unexpected EOF reading HTTP response headers".to_owned(),
                        ));
                    }
                    Ok(n) => {
                        hdr_buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = find_header_end(&hdr_buf) {
                            break Some(pos);
                        }
                        if hdr_buf.len() > MAX_HTTP_HEADER_BYTES {
                            return Err(PrefetchError::Io(
                                "HTTP response headers exceed 16 KiB limit".to_owned(),
                            ));
                        }
                    }
                    Err(e) => {
                        if had_pooled && attempt == 0 && hdr_buf.is_empty() {
                            break None;
                        }
                        return Err(PrefetchError::Io(format!("read headers: {e}")));
                    }
                }
            };
            let Some(hdr_end) = hdr_end else {
                continue;
            };

            let head = parse_http_head(&hdr_buf[..hdr_end])?;
            let mut state = on_head(&head)?;

            let body_start = hdr_end + 4;
            let mut received = 0u64;
            let expected_len = head.content_length;
            if body_start < hdr_buf.len() {
                let extra = &hdr_buf[body_start..];
                let take = match expected_len {
                    Some(rem) => (rem as usize).min(extra.len()),
                    None => extra.len(),
                };
                if take > 0 {
                    on_chunk(&mut state, &extra[..take])?;
                    received = received.saturating_add(take as u64);
                }
            }

            let mut read_buf = [0u8; IO_CHUNK_BYTES];
            let mut closed_by_peer = false;
            loop {
                if let Some(target) = expected_len
                    && received >= target
                {
                    break;
                }
                let to_read = match expected_len {
                    Some(target) => ((target - received) as usize).min(read_buf.len()),
                    None => read_buf.len(),
                };
                match stream.read(&mut read_buf[..to_read]) {
                    Ok(0) => {
                        if expected_len.is_some_and(|t| received < t) {
                            return Err(PrefetchError::Io(
                                "connection closed before Content-Length completed".to_owned(),
                            ));
                        }
                        closed_by_peer = true;
                        break;
                    }
                    Ok(n) => {
                        on_chunk(&mut state, &read_buf[..n])?;
                        received = received.saturating_add(n as u64);
                    }
                    Err(e) => {
                        return Err(PrefetchError::Io(format!("read body: {e}")));
                    }
                }
            }

            if !closed_by_peer && head.keep_alive && expected_len.is_some() {
                self.stream = Some(stream);
            }
            return Ok((state, received));
        }
        Err(PrefetchError::Io("HTTP keep-alive retry exhausted".to_owned()))
    }
}

enum AssetOutcome {
    Cached,
    Downloaded { bytes: u64, resumed: bool },
}

struct ProgressReporter<F> {
    cb: F,
    max_bytes_done: u64,
    max_files_completed: usize,
}

impl<F: FnMut(PrefetchProgress)> ProgressReporter<F> {
    fn emit(&mut self, mut progress: PrefetchProgress) {
        self.max_bytes_done = self.max_bytes_done.max(progress.total_bytes_done);
        self.max_files_completed = self.max_files_completed.max(progress.files_completed);
        progress.total_bytes_done = self.max_bytes_done.min(progress.total_bytes);
        progress.files_completed = self.max_files_completed.min(progress.files_total);
        (self.cb)(progress);
    }
}

#[allow(clippy::too_many_arguments)]
fn fetch_single_asset<F>(
    client: &mut KeepAliveClient,
    cache_dir: &Path,
    spec: &PrefetchAssetSpec,
    total_bytes: u64,
    files_total: usize,
    total_bytes_done: &AtomicU64,
    files_completed: &AtomicUsize,
    progress_cb: &Mutex<ProgressReporter<&mut F>>,
    cancel: Option<&AtomicBool>,
) -> Result<AssetOutcome, PrefetchError>
where
    F: FnMut(PrefetchProgress) + Send,
{
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(PrefetchError::Cancelled);
    }
    let final_path = cache_dir.join(&spec.blake3_hex);
    let part_path = cache_dir.join(format!("{}.part", spec.blake3_hex));

    // 1. Cache-hit fast path: verify size + BLAKE3 on existing committed file.
    if final_path.is_file()
        && let Ok((len, hex)) = hash_file_blake3(&final_path)
        && len == spec.expected_size
        && hex == spec.blake3_hex
    {
        let _ = fs::remove_file(&part_path);
        let agg_bytes = total_bytes_done.fetch_add(spec.expected_size, Ordering::AcqRel)
            + spec.expected_size;
        let agg_files = files_completed.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut rep) = progress_cb.lock() {
            rep.emit(PrefetchProgress {
                asset_blake3: spec.blake3_hex.clone(),
                file_bytes_done: spec.expected_size,
                file_bytes_total: spec.expected_size,
                total_bytes_done: agg_bytes,
                total_bytes,
                files_completed: agg_files,
                files_total,
                from_cache: true,
            });
        }
        return Ok(AssetOutcome::Cached);
    }

    // 2. Inspect resumable `.part` staging file.
    let mut existing_part_len = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    if existing_part_len > spec.expected_size {
        let _ = fs::remove_file(&part_path);
        existing_part_len = 0;
    }

    let mut resumed = false;
    let mut bytes_downloaded = 0u64;

    if existing_part_len < spec.expected_size {
        let range_req = (existing_part_len > 0).then_some(existing_part_len);
        if existing_part_len > 0 {
            total_bytes_done.fetch_add(existing_part_len, Ordering::AcqRel);
        }

        struct StageState {
            file: File,
            file_done: u64,
            resumed: bool,
            bytes_downloaded: u64,
        }

        let fetch_res = client.fetch_into(
            &spec.url_path,
            range_req,
            |head| match head.status {
                206 if existing_part_len > 0
                    && head.content_range_start == Some(existing_part_len) =>
                {
                    let expected_remaining = spec.expected_size.saturating_sub(existing_part_len);
                    if let Some(cl) = head.content_length
                        && cl > expected_remaining
                    {
                        return Err(PrefetchError::SizeMismatch {
                            blake3_hex: spec.blake3_hex.clone(),
                            expected: spec.expected_size,
                            actual: existing_part_len.saturating_add(cl),
                        });
                    }
                    let mut f = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&part_path)
                        .map_err(|e| PrefetchError::Io(format!("open .part append: {e}")))?;
                    let _ = f.seek(SeekFrom::End(0));
                    Ok(StageState {
                        file: f,
                        file_done: existing_part_len,
                        resumed: true,
                        bytes_downloaded: 0,
                    })
                }
                200 => {
                    if let Some(cl) = head.content_length
                        && cl > spec.expected_size
                    {
                        return Err(PrefetchError::SizeMismatch {
                            blake3_hex: spec.blake3_hex.clone(),
                            expected: spec.expected_size,
                            actual: cl,
                        });
                    }
                    if existing_part_len > 0 {
                        total_bytes_done.fetch_sub(existing_part_len, Ordering::AcqRel);
                    }
                    let f = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(true)
                        .open(&part_path)
                        .map_err(|e| PrefetchError::Io(format!("create .part: {e}")))?;
                    Ok(StageState {
                        file: f,
                        file_done: 0,
                        resumed: false,
                        bytes_downloaded: 0,
                    })
                }
                status => Err(PrefetchError::HttpStatus {
                    url_path: spec.url_path.clone(),
                    status,
                }),
            },
            |st, chunk| {
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    return Err(PrefetchError::Cancelled);
                }
                let next_done = st.file_done.saturating_add(chunk.len() as u64);
                if next_done > spec.expected_size {
                    return Err(PrefetchError::SizeMismatch {
                        blake3_hex: spec.blake3_hex.clone(),
                        expected: spec.expected_size,
                        actual: next_done,
                    });
                }
                st.file
                    .write_all(chunk)
                    .map_err(|e| PrefetchError::Io(format!("write .part: {e}")))?;
                st.file_done = next_done;
                st.bytes_downloaded = st.bytes_downloaded.saturating_add(chunk.len() as u64);
                let agg_bytes = total_bytes_done.fetch_add(chunk.len() as u64, Ordering::AcqRel)
                    + chunk.len() as u64;
                if let Ok(mut rep) = progress_cb.lock() {
                    rep.emit(PrefetchProgress {
                        asset_blake3: spec.blake3_hex.clone(),
                        file_bytes_done: st.file_done,
                        file_bytes_total: spec.expected_size,
                        total_bytes_done: agg_bytes,
                        total_bytes,
                        files_completed: files_completed.load(Ordering::Acquire),
                        files_total,
                        from_cache: false,
                    });
                }
                Ok(())
            },
        );
        let (mut stage, _) = match fetch_res {
            Ok(v) => v,
            Err(err @ PrefetchError::SizeMismatch { .. }) => {
                // `StageState` (and its Windows file handle) is dropped on Err, so `.part` cleanup succeeds.
                let _ = fs::remove_file(&part_path);
                return Err(err);
            }
            Err(err) => return Err(err),
        };
        let _ = stage.file.flush();
        resumed = stage.resumed;
        bytes_downloaded = stage.bytes_downloaded;
    }

    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(PrefetchError::Cancelled);
    }

    // 3. Stream-verify full `.part` file size & BLAKE3 digest BEFORE atomic commit!
    let (actual_len, actual_hex) = hash_file_blake3(&part_path)
        .map_err(|e| PrefetchError::Io(format!("hash .part: {e}")))?;
    if actual_len != spec.expected_size {
        let _ = fs::remove_file(&part_path);
        return Err(PrefetchError::SizeMismatch {
            blake3_hex: spec.blake3_hex.clone(),
            expected: spec.expected_size,
            actual: actual_len,
        });
    }
    if actual_hex != spec.blake3_hex {
        let _ = fs::remove_file(&part_path);
        return Err(PrefetchError::HashMismatch {
            expected: spec.blake3_hex.clone(),
            actual: actual_hex,
        });
    }

    // 4. Atomic commit `.part` -> `<cache_dir>/<blake3_hex>`.
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path)
        .map_err(|e| PrefetchError::Io(format!("atomic commit {}: {e}", final_path.display())))?;

    let agg_files = files_completed.fetch_add(1, Ordering::AcqRel) + 1;
    let agg_bytes = total_bytes_done.load(Ordering::Acquire);
    if let Ok(mut rep) = progress_cb.lock() {
        rep.emit(PrefetchProgress {
            asset_blake3: spec.blake3_hex.clone(),
            file_bytes_done: spec.expected_size,
            file_bytes_total: spec.expected_size,
            total_bytes_done: agg_bytes,
            total_bytes,
            files_completed: agg_files,
            files_total,
            from_cache: false,
        });
    }

    Ok(AssetOutcome::Downloaded {
        bytes: bytes_downloaded,
        resumed,
    })
}

/// Downloads and verifies `assets` in parallel using up to 6 bounded HTTP/1.1 Keep-Alive `Range`
/// workers into `config.cache_dir`.
///
/// Refuses immediately unless `config.trigger == PrefetchTrigger::UserClicked`.
pub fn prefetch_assets_parallel<F>(
    config: &PrefetchConfig,
    assets: &[PrefetchAssetSpec],
    mut on_progress: F,
) -> Result<PrefetchReport, PrefetchError>
where
    F: FnMut(PrefetchProgress) + Send,
{
    if config.trigger != PrefetchTrigger::UserClicked {
        return Err(PrefetchError::RequiresExplicitUserClick);
    }
    if config.cancel.as_deref().is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(PrefetchError::Cancelled);
    }
    let started = Instant::now();
    if assets.is_empty() {
        return Ok(PrefetchReport {
            total_files: 0,
            downloaded_files: 0,
            cached_files: 0,
            resumed_files: 0,
            bytes_downloaded: 0,
            total_bytes: 0,
            elapsed_ms: 0,
        });
    }
    if assets.len() > MAX_PREFETCH_MANIFEST_ASSETS {
        return Err(PrefetchError::InvalidSpec(format!(
            "manifest asset count {} exceeds cap {}",
            assets.len(),
            MAX_PREFETCH_MANIFEST_ASSETS
        )));
    }

    // Validate & deduplicate by `blake3_hex` upfront so two workers never race on `<hash>.part`.
    let mut seen_sizes: HashMap<String, u64> = HashMap::with_capacity(assets.len());
    let mut unique_assets: Vec<PrefetchAssetSpec> = Vec::with_capacity(assets.len());
    let mut total_bytes = 0u64;
    for spec in assets {
        validate_spec(spec)?;
        if let Some(&prev_size) = seen_sizes.get(&spec.blake3_hex) {
            if prev_size != spec.expected_size {
                return Err(PrefetchError::InvalidSpec(format!(
                    "conflicting expected_size for duplicate hash {}",
                    spec.blake3_hex
                )));
            }
            continue;
        }
        seen_sizes.insert(spec.blake3_hex.clone(), spec.expected_size);
        total_bytes = total_bytes
            .checked_add(spec.expected_size)
            .ok_or_else(|| PrefetchError::InvalidSpec("aggregate manifest size overflow".to_owned()))?;
        if total_bytes > MAX_PREFETCH_TOTAL_BYTES {
            return Err(PrefetchError::InvalidSpec(format!(
                "aggregate manifest size {total_bytes} exceeds cap {MAX_PREFETCH_TOTAL_BYTES}"
            )));
        }
        unique_assets.push(spec.clone());
    }

    #[cfg(any(test, debug_assertions))]
    let allow_non_public = config.allow_non_public_hosts;
    #[cfg(not(any(test, debug_assertions)))]
    let allow_non_public = false;
    let addr = validate_host_port(&config.host_port, allow_non_public)?;
    fs::create_dir_all(&config.cache_dir)
        .map_err(|e| PrefetchError::Io(format!("create cache_dir: {e}")))?;

    let files_total = unique_assets.len();
    let worker_count = config
        .max_workers
        .clamp(1, MAX_PREFETCH_WORKERS)
        .min(files_total);

    let queue = Mutex::new(VecDeque::from(unique_assets));
    let first_error: Mutex<Option<PrefetchError>> = Mutex::new(None);
    let aborted = AtomicBool::new(false);
    let total_bytes_done = AtomicU64::new(0);
    let files_completed = AtomicUsize::new(0);
    let downloaded_files = AtomicUsize::new(0);
    let cached_files = AtomicUsize::new(0);
    let resumed_files = AtomicUsize::new(0);
    let bytes_downloaded = AtomicU64::new(0);
    let progress_cb = Mutex::new(ProgressReporter {
        cb: &mut on_progress,
        max_bytes_done: 0,
        max_files_completed: 0,
    });
    let cancel_ref = config.cancel.as_deref();

    thread::scope(|s| {
        for _ in 0..worker_count {
            let queue = &queue;
            let first_error = &first_error;
            let aborted = &aborted;
            let total_bytes_done = &total_bytes_done;
            let files_completed = &files_completed;
            let downloaded_files = &downloaded_files;
            let cached_files = &cached_files;
            let resumed_files = &resumed_files;
            let bytes_downloaded = &bytes_downloaded;
            let progress_cb = &progress_cb;
            let host_header = config.host_port.trim().to_owned();
            let cache_dir = &config.cache_dir;
            let timeout = config.io_timeout;

            s.spawn(move || {
                let mut client = KeepAliveClient::new(addr, host_header, timeout);
                loop {
                    if aborted.load(Ordering::Acquire)
                        || cancel_ref.is_some_and(|c| c.load(Ordering::Acquire))
                    {
                        break;
                    }
                    let next_spec = queue.lock().ok().and_then(|mut q| q.pop_front());
                    let Some(spec) = next_spec else {
                        break;
                    };
                    match fetch_single_asset(
                        &mut client,
                        cache_dir,
                        &spec,
                        total_bytes,
                        files_total,
                        total_bytes_done,
                        files_completed,
                        progress_cb,
                        cancel_ref,
                    ) {
                        Ok(AssetOutcome::Cached) => {
                            cached_files.fetch_add(1, Ordering::Relaxed);
                        }
                        Ok(AssetOutcome::Downloaded { bytes, resumed }) => {
                            downloaded_files.fetch_add(1, Ordering::Relaxed);
                            bytes_downloaded.fetch_add(bytes, Ordering::Relaxed);
                            if resumed {
                                resumed_files.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        Err(err) => {
                            aborted.store(true, Ordering::Release);
                            if let Ok(mut slot) = first_error.lock()
                                && slot.is_none()
                            {
                                *slot = Some(err);
                            }
                            break;
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_error.into_inner().ok().flatten() {
        return Err(err);
    }
    if cancel_ref.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(PrefetchError::Cancelled);
    }

    Ok(PrefetchReport {
        total_files: files_total,
        downloaded_files: downloaded_files.load(Ordering::Acquire),
        cached_files: cached_files.load(Ordering::Acquire),
        resumed_files: resumed_files.load(Ordering::Acquire),
        bytes_downloaded: bytes_downloaded.load(Ordering::Acquire),
        total_bytes,
        elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::net::TcpListener;
    use std::sync::Arc;

    /// Lightweight pure-std HTTP/1.1 Keep-Alive + `Range` loopback server for integration tests.
    fn spawn_mock_asset_server(
        assets: HashMap<String, Vec<u8>>,
    ) -> (SocketAddr, Arc<AtomicUsize>, Arc<AtomicBool>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback asset server");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let range_hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let assets = Arc::new(assets);

        let range_hits_bg = range_hits.clone();
        let stop_bg = stop.clone();
        let handle = thread::spawn(move || {
            let mut conns = Vec::new();
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let assets = assets.clone();
                        let range_hits = range_hits_bg.clone();
                        let stop = stop_bg.clone();
                        conns.push(thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let mut buf = Vec::new();
                            let mut tmp = [0u8; 2048];
                            while !stop.load(Ordering::Relaxed) {
                                let hdr_end = loop {
                                    if let Some(pos) = find_header_end(&buf) {
                                        break Some(pos);
                                    }
                                    match stream.read(&mut tmp) {
                                        Ok(0) => break None,
                                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                                        Err(e)
                                            if e.kind() == io::ErrorKind::WouldBlock
                                                || e.kind() == io::ErrorKind::TimedOut =>
                                        {
                                            if stop.load(Ordering::Relaxed) {
                                                break None;
                                            }
                                        }
                                        Err(_) => break None,
                                    }
                                };
                                let Some(hdr_end) = hdr_end else {
                                    break;
                                };
                                let head_str =
                                    String::from_utf8_lossy(&buf[..hdr_end]).into_owned();
                                buf.drain(..hdr_end + 4);

                                let mut lines = head_str.lines();
                                let req_line = lines.next().unwrap_or("");
                                let path = req_line.split_whitespace().nth(1).unwrap_or("");
                                let mut range_start = None;
                                for l in lines {
                                    if let Some((k, v)) = l.split_once(':')
                                        && k.trim().eq_ignore_ascii_case("range")
                                        && let Some(r) = v.trim().strip_prefix("bytes=")
                                        && let Some((start_s, _)) = r.split_once('-')
                                    {
                                        range_start = start_s.trim().parse::<usize>().ok();
                                    }
                                }

                                if let Some(data) = assets.get(path) {
                                    if let Some(start) = range_start
                                        && start < data.len()
                                    {
                                        range_hits.fetch_add(1, Ordering::Relaxed);
                                        let slice = &data[start..];
                                        let end = data.len() - 1;
                                        let total = data.len();
                                        let resp_hdr = format!(
                                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                                            slice.len()
                                        );
                                        if stream.write_all(resp_hdr.as_bytes()).is_err()
                                            || stream.write_all(slice).is_err()
                                        {
                                            break;
                                        }
                                    } else {
                                        let resp_hdr = format!(
                                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                                            data.len()
                                        );
                                        if stream.write_all(resp_hdr.as_bytes()).is_err()
                                            || stream.write_all(data).is_err()
                                        {
                                            break;
                                        }
                                    }
                                } else {
                                    let _ = stream.write_all(
                                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n",
                                    );
                                }
                            }
                        }));
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
            for h in conns {
                let _ = h.join();
            }
        });
        (addr, range_hits, stop, handle)
    }

    #[test]
    fn parallel_6_file_fetch_resumed_range_and_corrupted_blake3_rejection() {
        let mut server_assets = HashMap::new();
        let mut specs = Vec::new();
        for i in 0..6u8 {
            let payload: Vec<u8> = (0..48_000usize)
                .map(|j| ((j.wrapping_mul(31) ^ usize::from(i).wrapping_mul(17)) & 0xFF) as u8)
                .collect();
            let hash = blake3::hash(&payload).to_hex().to_string();
            let url_path = format!("/assets/{hash}");
            specs.push(PrefetchAssetSpec {
                blake3_hex: hash,
                expected_size: payload.len() as u64,
                url_path: url_path.clone(),
            });
            server_assets.insert(url_path, payload);
        }

        // Also add a corrupted asset (server serves 1 flipped byte).
        let legit_bytes = vec![0x5Au8; 16_384];
        let legit_hash = blake3::hash(&legit_bytes).to_hex().to_string();
        let mut bad_bytes = legit_bytes.clone();
        bad_bytes[777] ^= 0xFF;
        let bad_path = format!("/assets/{legit_hash}");
        server_assets.insert(bad_path.clone(), bad_bytes);

        let (addr, range_hits, stop, srv) = spawn_mock_asset_server(server_assets);
        let cache_dir = std::env::temp_dir().join(format!(
            "americasm-prefetch-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&cache_dir);

        // 0. Hover trigger is structurally refused!
        let mut hover_cfg = PrefetchConfig::explicit_user_click(addr.to_string(), cache_dir.clone());
        hover_cfg.trigger = PrefetchTrigger::HoverPreview;
        assert_eq!(
            prefetch_assets_parallel(&hover_cfg, &specs, |_| {}),
            Err(PrefetchError::RequiresExplicitUserClick)
        );

        // 1. Pre-seed `.part` for file #0 with first 20,000 bytes to exercise Range 206 resume!
        fs::create_dir_all(&cache_dir).unwrap();
        let file0_payload: Vec<u8> = (0..48_000usize)
            .map(|j| (j.wrapping_mul(31) & 0xFF) as u8)
            .collect();
        fs::write(
            cache_dir.join(format!("{}.part", specs[0].blake3_hex)),
            &file0_payload[..20_000],
        )
        .unwrap();

        let mut cfg = PrefetchConfig::explicit_user_click(addr.to_string(), cache_dir.clone());
        cfg.allow_non_public_hosts = true;
        let mut progress_events = Vec::new();
        let report = prefetch_assets_parallel(&cfg, &specs, |p| progress_events.push(p))
            .expect("parallel 6-file prefetch should succeed");
        // Verify strictly monotonic progress across parallel workers (P2-3).
        for win in progress_events.windows(2) {
            assert!(win[1].total_bytes_done >= win[0].total_bytes_done);
            assert!(win[1].files_completed >= win[0].files_completed);
        }
        assert_eq!(report.total_files, 6);
        assert_eq!(report.downloaded_files, 6);
        assert_eq!(report.cached_files, 0);
        assert_eq!(report.resumed_files, 1);
        assert_eq!(range_hits.load(Ordering::Relaxed), 1);
        assert_eq!(report.bytes_downloaded, 6 * 48_000 - 20_000);
        assert!(
            progress_events
                .iter()
                .any(|p| p.files_completed == 6 && p.total_bytes_done == report.total_bytes)
        );
        for spec in &specs {
            let final_path = cache_dir.join(&spec.blake3_hex);
            let (sz, hex) = hash_file_blake3(&final_path).unwrap();
            assert_eq!(sz, spec.expected_size);
            assert_eq!(hex, spec.blake3_hex);
            assert!(!cache_dir.join(format!("{}.part", spec.blake3_hex)).exists());
        }

        // 2. Second run hits local cache with 0 network bytes!
        let report2 =
            prefetch_assets_parallel(&cfg, &specs, |_| {}).expect("second run hits cache");
        assert_eq!(report2.cached_files, 6);
        assert_eq!(report2.downloaded_files, 0);
        assert_eq!(report2.bytes_downloaded, 0);

        // 3. Corrupted BLAKE3 payload is rejected and leaves ZERO file committed or `.part` behind!
        let bad_spec = PrefetchAssetSpec {
            blake3_hex: legit_hash.clone(),
            expected_size: legit_bytes.len() as u64,
            url_path: bad_path,
        };
        let err = prefetch_assets_parallel(&cfg, &[bad_spec], |_| {})
            .expect_err("corrupted BLAKE3 asset must be rejected");
        assert!(matches!(err, PrefetchError::HashMismatch { .. }));
        assert!(!cache_dir.join(&legit_hash).exists());
        assert!(!cache_dir.join(format!("{legit_hash}.part")).exists());

        stop.store(true, Ordering::Relaxed);
        let _ = srv.join();
        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn p0_4_and_p1_10_ssrf_caps_dedup_chunked_and_part_cleanup_guards() {
        let cache_dir = std::env::temp_dir().join(format!(
            "americasm-prefetch-sec-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&cache_dir);
        let dummy_hash = blake3::hash(b"hello").to_hex().to_string();
        let spec = PrefetchAssetSpec {
            blake3_hex: dummy_hash.clone(),
            expected_size: 5,
            url_path: format!("/assets/{dummy_hash}"),
        };

        // P0-4: SSRF guard blocks loopback, metadata, RFC1918 LAN, CGNAT, and ULA targets by default.
        for blocked in [
            "127.0.0.1:8080",
            "[::1]:8080",
            "169.254.169.254:80",
            "10.0.0.1:30120",
            "192.168.1.1:80",
            "100.64.0.1:80",
        ] {
            let cfg = PrefetchConfig::explicit_user_click(blocked, cache_dir.clone());
            let err = prefetch_assets_parallel(&cfg, std::slice::from_ref(&spec), |_| {})
                .expect_err(&format!("SSRF target {blocked} must be refused"));
            assert!(matches!(err, PrefetchError::InvalidHost(_)), "got {err:?}");
        }

        // P1-10: Rejects > 2048 manifest entries and > 4 GiB aggregate total_bytes.
        let cfg_pub = PrefetchConfig::explicit_user_click("1.1.1.1:80", cache_dir.clone());
        let too_many: Vec<PrefetchAssetSpec> = (0..=MAX_PREFETCH_MANIFEST_ASSETS)
            .map(|i| {
                let h = blake3::hash(&i.to_le_bytes()).to_hex().to_string();
                PrefetchAssetSpec {
                    blake3_hex: h.clone(),
                    expected_size: 16,
                    url_path: format!("/assets/{h}"),
                }
            })
            .collect();
        assert!(matches!(
            prefetch_assets_parallel(&cfg_pub, &too_many, |_| {}),
            Err(PrefetchError::InvalidSpec(_))
        ));

        let too_big: Vec<PrefetchAssetSpec> = (0..17u32)
            .map(|i| {
                let h = blake3::hash(&i.to_le_bytes()).to_hex().to_string();
                PrefetchAssetSpec {
                    blake3_hex: h.clone(),
                    expected_size: MAX_PREFETCH_ASSET_BYTES,
                    url_path: format!("/assets/{h}"),
                }
            })
            .collect();
        assert!(matches!(
            prefetch_assets_parallel(&cfg_pub, &too_big, |_| {}),
            Err(PrefetchError::InvalidSpec(_))
        ));

        // P1-10: Transfer-Encoding: chunked is rejected in parse_http_head.
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n";
        assert!(parse_http_head(chunked).is_err());

        // P1-10: Duplicate hashes deduplicate cleanly without racing; oversized body cleans `.part`.
        let mut server_assets = HashMap::new();
        server_assets.insert(format!("/assets/{dummy_hash}"), b"hello".to_vec());
        let over_hash = blake3::hash(b"12345").to_hex().to_string();
        server_assets.insert(format!("/assets/{over_hash}"), b"1234567890".to_vec());
        let (addr, _, stop, srv) = spawn_mock_asset_server(server_assets);

        let mut cfg_local = PrefetchConfig::explicit_user_click(addr.to_string(), cache_dir.clone());
        cfg_local.allow_non_public_hosts = true;
        let rep = prefetch_assets_parallel(&cfg_local, &[spec.clone(), spec], |_| {})
            .expect("duplicate hashes should deduplicate cleanly");
        assert_eq!(rep.total_files, 1);

        let over_spec = PrefetchAssetSpec {
            blake3_hex: over_hash.clone(),
            expected_size: 5,
            url_path: format!("/assets/{over_hash}"),
        };
        let err = prefetch_assets_parallel(&cfg_local, &[over_spec], |_| {})
            .expect_err("oversized Content-Length must fail SizeMismatch");
        assert!(matches!(err, PrefetchError::SizeMismatch { .. }));
        assert!(!cache_dir.join(format!("{over_hash}.part")).exists());

        stop.store(true, Ordering::Relaxed);
        let _ = srv.join();
        let _ = fs::remove_dir_all(&cache_dir);
    }
}

//! Safe server showcase media (icons & banners) and external link validation.
//!
//! Security invariants:
//! - Strictly `https://` public hosts only (rejects `http://`, `javascript:`, `data:`,
//!   `file:`, userinfo `@`, loopback, RFC1918, link-local, CGNAT, ULA, IPv4-mapped IPv6,
//!   obfuscated numeric IPs, `localhost`, `.local`, `.internal`, and single-label hosts).
//! - Discord invites strictly restricted to `https://discord.gg/<code>` or
//!   `https://discord.com/invite/<code>` (`<= 128` chars).
//! - Image downloads strictly bounded to `<= 512 KiB`, validated for PNG/JPEG magic bytes,
//!   and atomically cached in `%LOCALAPPDATA%\AmericasM\media-cache\` under a BLAKE3 hex key
//!   guarded by `guard_installer_safe_output_path` (singleplayer isolation preserved).
//! - Zero unsafe code (`#![forbid(unsafe_code)]`) and zero external crates.

#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::hub::news::sanitize_news_text;
use crate::{AppDataLayout, InstallerError, atomic_write, guard_installer_safe_output_path};

/// Maximum accepted server icon or banner payload size (512 KiB).
pub const MAX_SERVER_MEDIA_BYTES: usize = 512 * 1024;
/// Maximum allowed `icon_url` / `banner_url` length.
pub const MAX_MEDIA_URL_LEN: usize = 256;
/// Maximum allowed `website` URL length.
pub const MAX_WEBSITE_URL_LEN: usize = 200;
/// Maximum allowed `discord` invite URL length.
pub const MAX_DISCORD_URL_LEN: usize = 128;
/// Maximum allowed server `description` length.
pub const MAX_DESCRIPTION_LEN: usize = 500;
/// Default short HTTPS fetch timeout for off-thread icon/banner loading.
pub const MEDIA_FETCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Validated raster image format supported by the native launcher.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ImageKind {
    Png,
    Jpeg,
}

/// Deterministic fallback monogram styling for servers without a custom icon.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MonogramBadge {
    pub initials: String,
    pub bg_color: u32,
    pub fg_color: u32,
}

/// Detects supported raster image formats (PNG or JPEG) from magic bytes and enforces size bounds.
pub fn detect_image_kind(bytes: &[u8]) -> Option<ImageKind> {
    if bytes.len() < 8 || bytes.len() > MAX_SERVER_MEDIA_BYTES {
        return None;
    }
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.starts_with(PNG_MAGIC) {
        return Some(ImageKind::Png);
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(ImageKind::Jpeg);
    }
    None
}

fn is_forbidden_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        // CGNAT 100.64.0.0/10
        || (o[0] == 100 && (o[1] & 0xC0) == 64)
        // Reserved 0.0.0.0/8 & 240.0.0.0/4
        || o[0] == 0
        || o[0] >= 240
}

fn is_forbidden_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped().or_else(|| ip.to_ipv4()) {
        return is_forbidden_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // ULA fc00::/7
        || (seg0 & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (seg0 & 0xffc0) == 0xfe80
}

fn is_obfuscated_numeric_host(host: &str) -> bool {
    // Blocks decimal/octal/hex numeric IP forms like `2130706433`, `0x7f000001`, `0177.0.0.1`.
    if host.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if host.starts_with("0x") || host.starts_with("0X") {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    !parts.is_empty()
        && parts.len() <= 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && (p.bytes().all(|b| b.is_ascii_digit())
                    || p.starts_with("0x")
                    || p.starts_with("0X"))
        })
}

/// Validates a public `https://` URL (blocking private/SSRF hosts, userinfo, non-HTTPS schemes,
/// control characters, and lengths above `max_len`). Returns `(clean_url, lowercase_host)`.
pub fn validate_public_https_url(raw: &str, max_len: usize) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return None;
    }
    if trimmed
        .bytes()
        .any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace())
    {
        return None;
    }
    if !trimmed
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
    {
        return None;
    }
    let rest = &trimmed[8..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return None;
    }

    // Parse host (reject bracketed IPv6 literals or extract host before optional :port).
    if authority.starts_with('[') {
        let end = authority.find(']')?;
        let inner = &authority[1..end];
        let ip: Ipv6Addr = inner.parse().ok()?;
        if is_forbidden_ipv6(ip) {
            return None;
        }
        return Some((trimmed.to_owned(), format!("[{inner}]")));
    }

    let host_raw = match authority.rfind(':') {
        Some(idx) => {
            let port_str = &authority[idx + 1..];
            let port: u16 = port_str.parse().ok()?;
            if port == 0 {
                return None;
            }
            &authority[..idx]
        }
        None => authority,
    };

    let host = host_raw.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".arpa")
    {
        return None;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        let forbidden = match ip {
            IpAddr::V4(v4) => is_forbidden_ipv4(v4),
            IpAddr::V6(v6) => is_forbidden_ipv6(v6),
        };
        if forbidden {
            return None;
        }
        return Some((trimmed.to_owned(), host));
    }
    if is_obfuscated_numeric_host(&host) {
        return None;
    }
    // Require a valid multi-label DNS hostname with safe RFC 1123 characters.
    if !host.contains('.') || host.starts_with('.') || host.contains("..") {
        return None;
    }
    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return None;
        }
    }

    Some((trimmed.to_owned(), host))
}

/// Validates a server icon or banner URL (`https://`, public host, `<= 256` chars).
pub fn validate_media_url(raw: &str) -> Option<(String, String)> {
    validate_public_https_url(raw, MAX_MEDIA_URL_LEN)
}

/// Validates a server website URL (`https://`, public host, `<= 200` chars).
pub fn validate_website_url(raw: &str) -> Option<String> {
    validate_public_https_url(raw, MAX_WEBSITE_URL_LEN).map(|(url, _)| url)
}

/// Validates a Discord invite URL (`https://discord.gg/<code>` or `https://discord.com/invite/<code>`).
pub fn validate_discord_invite_url(raw: &str) -> Option<String> {
    let (url, host) = validate_public_https_url(raw, MAX_DISCORD_URL_LEN)?;
    let path = url[8..].find('/').map(|i| &url[8 + i..]).unwrap_or("");
    let code = if host == "discord.gg" {
        path.strip_prefix('/')?
    } else if host == "discord.com" || host == "www.discord.com" {
        path.strip_prefix("/invite/")?
    } else {
        return None;
    };
    let code = code.trim_end_matches('/');
    if code.len() < 2
        || code.len() > 64
        || !code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(url)
}

/// Sanitizes an owner-authored server description into plain readable text (`<= 500` chars).
pub fn sanitize_server_description(raw: &str) -> Option<String> {
    let clean = sanitize_news_text(raw, MAX_DESCRIPTION_LEN);
    if clean.is_empty() { None } else { Some(clean) }
}

/// Default local media cache directory (`%LOCALAPPDATA%\AmericasM\media-cache`).
pub fn default_media_cache_dir() -> Option<PathBuf> {
    AppDataLayout::resolve().map(|l| l.root.join("media-cache"))
}

/// Safe BLAKE3-keyed cache file path for a server icon/banner URL.
pub fn cache_path_for_url(cache_dir: &Path, url: &str) -> PathBuf {
    let hash = blake3::hash(url.as_bytes()).to_hex();
    cache_dir.join(format!("{}.img", &hash[..32]))
}

/// Reads and magic-byte-validates cached server media bytes if present on disk.
pub fn load_cached_media_bytes(cache_dir: &Path, url: &str) -> Option<Vec<u8>> {
    let path = cache_path_for_url(cache_dir, url);
    let meta = fs::symlink_metadata(&path).ok()?;
    if crate::is_symlink_or_reparse_point(&meta) || !meta.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    File::open(&path)
        .ok()?
        .take((MAX_SERVER_MEDIA_BYTES as u64) + 1)
        .read_to_end(&mut buf)
        .ok()?;
    detect_image_kind(&buf)?;
    Some(buf)
}

/// Atomically caches validated PNG/JPEG bytes to `cache_dir`, honoring SP isolation guards.
pub fn save_cached_media_bytes(
    cache_dir: &Path,
    url: &str,
    bytes: &[u8],
) -> Result<(), InstallerError> {
    if detect_image_kind(bytes).is_none() {
        return Err(InstallerError::Manifest(
            "refusing to cache unsupported or oversized server media".to_owned(),
        ));
    }
    let path = cache_path_for_url(cache_dir, url);
    guard_installer_safe_output_path(&path)?;
    fs::create_dir_all(cache_dir)?;
    atomic_write(&path, bytes)?;
    Ok(())
}

/// Fetches a server icon or banner over strict HTTPS (or returns cached bytes), enforcing
/// public host validation, `<= 512 KiB` size limit, and PNG/JPEG magic-byte checks.
pub fn fetch_server_media_bytes(
    url: &str,
    cache_dir: Option<&Path>,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let (clean_url, host) = validate_media_url(url)
        .ok_or_else(|| "rejected unsafe or non-HTTPS server media URL".to_owned())?;
    if let Some(dir) = cache_dir
        && let Some(cached) = load_cached_media_bytes(dir, &clean_url)
    {
        return Ok(cached);
    }
    let allowed = [host.as_str()];
    let bytes = crate::winhttp::https_get_bytes(
        &clean_url,
        &allowed,
        "image/png, image/jpeg",
        MAX_SERVER_MEDIA_BYTES,
        timeout,
    )
    .map_err(|e| format!("media download failed: {e}"))?;
    if detect_image_kind(&bytes).is_none() {
        return Err("downloaded media was not a valid PNG or JPEG image".to_owned());
    }
    if let Some(dir) = cache_dir {
        let _ = save_cached_media_bytes(dir, &clean_url, &bytes);
    }
    Ok(bytes)
}

/// Deterministic monogram icon styling for servers without a custom icon (or while loading).
pub fn monogram_for_server(name: &str, endpoint: &str) -> MonogramBadge {
    const PALETTE: &[(u32, u32)] = &[
        (rgb(31, 53, 38), rgb(120, 214, 107)), // emerald
        (rgb(27, 46, 66), rgb(94, 180, 245)),  // sky
        (rgb(54, 40, 26), rgb(240, 180, 73)),  // amber
        (rgb(40, 34, 58), rgb(178, 150, 245)), // violet
        (rgb(31, 42, 53), rgb(154, 176, 196)), // slate
        (rgb(46, 31, 42), rgb(235, 136, 176)), // rose
    ];
    let source = if name.trim().is_empty() {
        endpoint.trim()
    } else {
        name.trim()
    };
    let mut initials = String::new();
    for word in source.split(|c: char| !c.is_ascii_alphanumeric()) {
        if let Some(ch) = word.chars().next() {
            initials.push(ch.to_ascii_uppercase());
            if initials.len() == 2 {
                break;
            }
        }
    }
    if initials.is_empty() {
        initials.push_str("AM");
    }
    let hash = blake3::hash(endpoint.to_ascii_lowercase().as_bytes());
    let idx = usize::from(hash.as_bytes()[0]) % PALETTE.len();
    let (bg_color, fg_color) = PALETTE[idx];
    MonogramBadge {
        initials,
        bg_color,
        fg_color,
    }
}

/// Packs an sRGB triple as `0x00BBGGRR` (Win32 `COLORREF` layout).
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

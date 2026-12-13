//! SSRF-safe, rate-limited, off-tick outbound webhook dispatcher (`PerformHttpRequest`).
//!
//! Security guarantees:
//! - Disabled by default (`webhook_allowed_hosts` empty).
//! - Strict host allowlist (exact domain or `*.domain.tld`; bare `*` rejected).
//! - Rejects ALL private, loopback, link-local, cloud metadata, CGNAT, multicast, reserved,
//!   IPv4-mapped IPv6 (`::ffff:127.0.0.1`), and ULA addresses **after DNS resolution** AND pins
//!   the validated resolved `SocketAddr` for the TCP connect (preventing DNS rebinding!).
//! - Never follows HTTP 3xx redirects; enforces 16 KiB body cap, CRLF header injection guard,
//!   and per-resource + global token-bucket rate limits off the 30 Hz tick thread.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::Arc;

use americasm_scripting::HttpBridge;

use crate::webhook_queue::{
    DeliveryStatus, EnqueueWebhookRequest, ReliableWebhookHandle, ReliableWebhookService,
    WebhookDeliveryView, WebhookQueueError, WebhookQueuePolicy, WebhookTransport,
};

/// Maximum URL length accepted by `PerformHttpRequest`.
pub const MAX_WEBHOOK_URL_LEN: usize = 2_048;

/// Maximum request body byte length (`16 KiB`).
pub const MAX_WEBHOOK_BODY_BYTES: usize = 16_384;

/// Maximum custom headers per request.
pub const MAX_WEBHOOK_HEADERS: usize = 16;

/// Maximum byte length of a single header key or value.
pub const MAX_WEBHOOK_HEADER_LEN: usize = 256;

/// Bounded off-tick webhook queue capacity.
pub const WEBHOOK_QUEUE_CAPACITY: usize = 128;

/// Parsed and allowlist-validated outbound webhook target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedWebhookUrl {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

/// Returns `true` if `ip` is in ANY private, loopback, link-local, metadata, CGNAT, ULA,
/// multicast, unspecified, documentation, or reserved range that MUST be blocked for SSRF safety.
pub fn is_forbidden_webhook_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

fn is_forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    // 0.0.0.0/8 (unspecified / "this network")
    if o[0] == 0 {
        return true;
    }
    // 10.0.0.0/8 (RFC 1918 private)
    if o[0] == 10 {
        return true;
    }
    // 100.64.0.0/10 (RFC 6598 CGNAT)
    if o[0] == 100 && (o[1] & 0xC0) == 64 {
        return true;
    }
    // 127.0.0.0/8 (loopback)
    if o[0] == 127 {
        return true;
    }
    // 169.254.0.0/16 (link-local + cloud metadata 169.254.169.254)
    if o[0] == 169 && o[1] == 254 {
        return true;
    }
    // 172.16.0.0/12 (RFC 1918 private)
    if o[0] == 172 && (16..=31).contains(&o[1]) {
        return true;
    }
    // 192.0.0.0/24 (IETF protocol assignments) & 192.0.2.0/24 (TEST-NET-1)
    if o[0] == 192 && o[1] == 0 && (o[2] == 0 || o[2] == 2) {
        return true;
    }
    // 192.168.0.0/16 (RFC 1918 private)
    if o[0] == 192 && o[1] == 168 {
        return true;
    }
    // 198.18.0.0/15 (benchmarking)
    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
        return true;
    }
    // 198.51.100.0/24 (TEST-NET-2)
    if o[0] == 198 && o[1] == 51 && o[2] == 100 {
        return true;
    }
    // 203.0.113.0/24 (TEST-NET-3)
    if o[0] == 203 && o[1] == 0 && o[2] == 113 {
        return true;
    }
    // 224.0.0.0/4 multicast + 240.0.0.0/4 reserved + 255.255.255.255 broadcast
    o[0] >= 224
}

fn is_forbidden_ipv6(v6: Ipv6Addr) -> bool {
    if v6.is_unspecified() || v6.is_loopback() || v6.is_multicast() {
        return true;
    }
    // IPv4-mapped IPv6 (`::ffff:a.b.c.d`) -> apply full IPv4 SSRF rules!
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_forbidden_ipv4(mapped);
    }
    let seg = v6.segments();
    // Legacy IPv4-compatible `::a.b.c.d`
    if seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0 {
        let embedded = Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        );
        return is_forbidden_ipv4(embedded);
    }
    // IPv4-translated `::ffff:0:0/96`
    if seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0xFFFF && seg[5] == 0 {
        return true;
    }
    // fc00::/7 (Unique Local Address / private)
    if (seg[0] & 0xFE00) == 0xFC00 {
        return true;
    }
    // fe80::/10 (link-local) & fec0::/10 (deprecated site-local)
    if (seg[0] & 0xFFC0) == 0xFE80 || (seg[0] & 0xFFC0) == 0xFEC0 {
        return true;
    }
    // 64:ff9b::/96 & 64:ff9b:1::/48 (NAT64)
    if seg[0] == 0x0064 && seg[1] == 0xFF9B {
        return true;
    }
    // 2001::/23 (IETF protocol assignments: includes Teredo 2001::/32, benchmarking 2001:2::/48, ORCHID)
    if seg[0] == 0x2001 && seg[1] < 0x0200 {
        return true;
    }
    // 2002::/16 (6to4 embedded IPv4)
    if seg[0] == 0x2002 {
        let embedded = Ipv4Addr::new(
            (seg[1] >> 8) as u8,
            seg[1] as u8,
            (seg[2] >> 8) as u8,
            seg[2] as u8,
        );
        return is_forbidden_ipv4(embedded);
    }
    // 2001:db8::/32 (documentation) & 100::/64 (discard)
    (seg[0] == 0x2001 && seg[1] == 0x0DB8)
        || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0)
}

/// Checks whether `host` (already lowercased, without brackets/port) matches an entry in
/// `allowed_hosts`. Supports exact match (`hooks.example.com`) or single/multi-level subdomain
/// wildcard (`*.example.com`, requiring a real dot suffix; bare `*` is strictly rejected).
pub fn is_host_allowlisted(host: &str, allowed_hosts: &[String]) -> bool {
    if host.is_empty() || allowed_hosts.is_empty() {
        return false;
    }
    let host_lc = host.trim_end_matches('.').to_ascii_lowercase();
    for raw_rule in allowed_hosts {
        let rule = raw_rule.trim().trim_end_matches('.').to_ascii_lowercase();
        if rule.is_empty() || rule == "*" {
            continue;
        }
        if let Some(suffix) = rule.strip_prefix("*.") {
            if suffix.is_empty() || !suffix.contains('.') {
                continue;
            }
            if host_lc.len() > suffix.len() + 1
                && host_lc.ends_with(suffix)
                && host_lc.as_bytes()[host_lc.len() - suffix.len() - 1] == b'.'
            {
                return true;
            }
        } else if host_lc == rule {
            return true;
        }
    }
    false
}

/// Strictly parses `url`, verifies the host against `allowed_hosts`, and immediately blocks
/// forbidden IP literals (even before DNS resolution).
pub fn parse_and_validate_webhook_url(
    url: &str,
    allowed_hosts: &[String],
) -> Result<ParsedWebhookUrl, String> {
    if allowed_hosts.is_empty() {
        return Err("outbound webhooks are disabled (webhook_allowed_hosts is empty)".to_owned());
    }
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_WEBHOOK_URL_LEN {
        return Err(format!(
            "webhook URL must be 1..={MAX_WEBHOOK_URL_LEN} bytes"
        ));
    }
    if trimmed
        .bytes()
        .any(|b| !(0x21..=0x7E).contains(&b) || b == b'\\')
    {
        return Err(
            "webhook URL must contain only printable ASCII characters (0x21..=0x7E, no backslash)"
                .to_owned(),
        );
    }

    let (is_https, default_port, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, 443u16, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, 80u16, r)
    } else {
        return Err("webhook URL scheme must be http:// or https://".to_owned());
    };

    // Strip any fragment (`#...`).
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, path_and_query) = match rest.find(['/', '?']) {
        Some(idx) => {
            let (a, tail) = rest.split_at(idx);
            let pq = if tail.starts_with('/') {
                tail.to_owned()
            } else {
                format!("/{tail}")
            };
            (a, pq)
        }
        None => (rest, "/".to_owned()),
    };

    if authority.is_empty() || authority.contains('@') {
        return Err("webhook URL authority is empty or contains forbidden credentials".to_owned());
    }

    let (host_raw, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let Some((ipv6_part, after)) = stripped.split_once(']') else {
            return Err("malformed bracketed IPv6 host in webhook URL".to_owned());
        };
        let port = if after.is_empty() {
            default_port
        } else if let Some(port_str) = after.strip_prefix(':') {
            parse_valid_port(port_str)?
        } else {
            return Err("invalid suffix after IPv6 host in webhook URL".to_owned());
        };
        (ipv6_part, port)
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        (h, parse_valid_port(port_str)?)
    } else {
        (authority, default_port)
    };

    let host = host_raw.to_ascii_lowercase();
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
    {
        return Err("webhook URL host contains invalid characters".to_owned());
    }

    // Always block forbidden IP literals regardless of allowlist!
    if let Ok(ip) = host.parse::<IpAddr>()
        && is_forbidden_webhook_ip(ip)
    {
        return Err(format!("SSRF blocked: forbidden target IP '{ip}'"));
    }

    if !is_host_allowlisted(&host, allowed_hosts) {
        return Err(format!(
            "webhook host '{host}' is not in webhook_allowed_hosts"
        ));
    }

    Ok(ParsedWebhookUrl {
        is_https,
        host,
        port,
        path_and_query,
    })
}

fn parse_valid_port(port_str: &str) -> Result<u16, String> {
    let port = port_str
        .parse::<u16>()
        .map_err(|_| format!("invalid webhook port '{port_str}'"))?;
    if !matches!(port, 80 | 443) {
        return Err(format!(
            "webhook port {port} is forbidden (only standard HTTP/HTTPS ports 80 and 443 are allowed)"
        ));
    }
    Ok(port)
}

/// Validates HTTP method, payload size, and headers (blocking CRLF & request-smuggling overrides).
pub fn validate_webhook_request_parts(
    method: &str,
    body: &str,
    headers: &[(String, String)],
) -> Result<String, String> {
    let m = method.trim().to_ascii_uppercase();
    if !matches!(m.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
        return Err(format!("unsupported webhook HTTP method '{method}'"));
    }
    if body.len() > MAX_WEBHOOK_BODY_BYTES {
        return Err(format!(
            "webhook body length {} exceeds limit {MAX_WEBHOOK_BODY_BYTES}",
            body.len()
        ));
    }
    if headers.len() > MAX_WEBHOOK_HEADERS {
        return Err(format!(
            "too many webhook headers ({} > {MAX_WEBHOOK_HEADERS})",
            headers.len()
        ));
    }
    for (k, v) in headers {
        if k.is_empty() || k.len() > MAX_WEBHOOK_HEADER_LEN || v.len() > MAX_WEBHOOK_HEADER_LEN {
            return Err("webhook header key or value length out of bounds".to_owned());
        }
        if !k
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!("invalid webhook header name '{k}'"));
        }
        if v.bytes().any(|b| !(0x20..=0x7E).contains(&b)) {
            return Err(format!(
                "invalid non-ASCII or control character in header '{k}'"
            ));
        }
        let klc = k.to_ascii_lowercase();
        if matches!(
            klc.as_str(),
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "te"
                | "upgrade"
                | "expect"
                | "forwarded"
                | "proxy-authorization"
                | "proxy-connection"
        ) || klc.starts_with("x-forwarded-")
            || klc.starts_with("proxy-")
        {
            return Err(format!("header '{k}' cannot be overridden by script"));
        }
    }
    Ok(m)
}

/// Resolves `(parsed.host, parsed.port)` using `resolver` and rejects the request if ANY resolved
/// IP falls inside a forbidden private/loopback/link-local/metadata/ULA range.
pub fn resolve_and_validate_ssrf_with<F>(
    parsed: &ParsedWebhookUrl,
    resolver: F,
) -> Result<Vec<SocketAddr>, String>
where
    F: FnOnce(&str, u16) -> Result<Vec<SocketAddr>, String>,
{
    let addrs = resolver(&parsed.host, parsed.port)?;
    if addrs.is_empty() {
        return Err(format!(
            "DNS resolution returned no addresses for '{}'",
            parsed.host
        ));
    }
    for addr in &addrs {
        if is_forbidden_webhook_ip(addr.ip()) {
            return Err(format!(
                "SSRF blocked: host '{}' resolved to forbidden IP '{}'",
                parsed.host,
                addr.ip()
            ));
        }
    }
    Ok(addrs)
}

/// Resolves via system DNS and enforces strict post-DNS SSRF IP blocking.
pub fn resolve_and_validate_ssrf(parsed: &ParsedWebhookUrl) -> Result<Vec<SocketAddr>, String> {
    resolve_and_validate_ssrf_with(parsed, |host, port| {
        (host, port)
            .to_socket_addrs()
            .map(|iter| iter.collect::<Vec<_>>())
            .map_err(|e| format!("DNS resolution failed for '{host}': {e}"))
    })
}

/// Cloneable thread-safe handle implementing [`HttpBridge`] for server-side `PerformHttpRequest`.
///
/// Backed directly by [`ReliableWebhookHandle`] (F19) so every opted-in outbound webhook flows
/// through durable queueing, bounded exponential retry with stable `X-AmericasM-Delivery-Id`,
/// SSRF pinning, and redacted admin inspection instead of fire-and-forget dispatch.
#[derive(Clone)]
pub struct WebhookHandle {
    reliable: ReliableWebhookHandle,
}

impl WebhookHandle {
    pub fn enqueued_count(&self) -> u64 {
        self.reliable.accepted_count()
    }

    pub fn blocked_count(&self) -> u64 {
        self.reliable.rejected_count()
    }

    /// Returns the underlying durable [`ReliableWebhookHandle`] for queue inspection & controls.
    pub fn reliable(&self) -> &ReliableWebhookHandle {
        &self.reliable
    }

    /// Enqueues a durable webhook delivery and returns its initial redacted [`WebhookDeliveryView`].
    pub fn enqueue_delivery(
        &self,
        req: EnqueueWebhookRequest,
    ) -> Result<WebhookDeliveryView, WebhookQueueError> {
        self.reliable.enqueue_delivery(req)
    }

    /// Lists queued and historical webhook deliveries as redacted JSON.
    pub fn list_deliveries_json(
        &self,
        status: Option<DeliveryStatus>,
        limit: usize,
    ) -> Result<String, WebhookQueueError> {
        self.reliable.list_deliveries_json(status, limit)
    }

    /// Returns redacted detail and attempt history for one `whd_*` delivery ID.
    pub fn delivery_detail_json(&self, delivery_id: &str) -> Result<String, WebhookQueueError> {
        self.reliable.delivery_detail_json(delivery_id)
    }

    /// Re-queues a failed, dead-lettered, or expired webhook delivery for manual retry.
    pub fn manual_retry(
        &self,
        delivery_id: &str,
        extend_ttl_secs: Option<u64>,
    ) -> Result<WebhookDeliveryView, WebhookQueueError> {
        self.reliable.manual_retry(delivery_id, extend_ttl_secs)
    }

    /// Cancels a pending or retrying webhook delivery.
    pub fn cancel_delivery(
        &self,
        delivery_id: &str,
    ) -> Result<WebhookDeliveryView, WebhookQueueError> {
        self.reliable.cancel_delivery(delivery_id)
    }
}

impl HttpBridge for WebhookHandle {
    fn perform_request(
        &self,
        resource: &str,
        url: &str,
        method: &str,
        body: &str,
        headers: &[(String, String)],
    ) -> Result<String, String> {
        self.reliable
            .perform_request(resource, url, method, body, headers)
    }
}

/// Owned off-tick webhook worker held by [`crate::Server`].
///
/// Wraps [`ReliableWebhookService`] so opted-in webhooks receive durable retry, stable delivery
/// IDs, SSRF validation on every attempt, and redacted admin diagnostics off the 30 Hz tick loop.
pub struct WebhookDispatcher {
    service: ReliableWebhookService,
    handle: WebhookHandle,
}

impl WebhookDispatcher {
    /// Starts the off-tick SSRF-safe durable webhook worker with `allowed_hosts` (empty = disabled).
    pub fn new(allowed_hosts: Vec<String>) -> Self {
        let policy = WebhookQueuePolicy {
            allowed_hosts,
            ..WebhookQueuePolicy::default()
        };
        let service = ReliableWebhookService::start(None, policy)
            .expect("in-memory reliable webhook service initialization");
        let handle = WebhookHandle {
            reliable: service.handle(),
        };
        Self { service, handle }
    }

    /// Starts the durable webhook worker persisted to a SQLite WAL database at `db_path`.
    /// Passing `Path::new(":memory:")` safely opens an isolated in-memory queue without touching disk.
    pub fn with_sqlite(
        db_path: &Path,
        policy: WebhookQueuePolicy,
    ) -> Result<Self, WebhookQueueError> {
        let target = if crate::webhook_queue::is_in_memory_sqlite_path(db_path) {
            None
        } else {
            Some(db_path)
        };
        let service = ReliableWebhookService::start(target, policy)?;
        let handle = WebhookHandle {
            reliable: service.handle(),
        };
        Ok(Self { service, handle })
    }

    /// Starts the durable webhook worker with a custom [`WebhookTransport`] (for deterministic tests).
    pub fn with_transport(
        db_path: Option<&Path>,
        policy: WebhookQueuePolicy,
        transport: Arc<dyn WebhookTransport>,
    ) -> Result<Self, WebhookQueueError> {
        let service = ReliableWebhookService::start_with_transport(db_path, policy, transport)?;
        let handle = WebhookHandle {
            reliable: service.handle(),
        };
        Ok(Self { service, handle })
    }

    pub fn handle(&self) -> WebhookHandle {
        self.handle.clone()
    }

    pub fn reliable_service(&self) -> &ReliableWebhookService {
        &self.service
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webhook_queue::{OutboundWebhookRequest, pinned_https_curl_command};

    #[test]
    fn https_webhook_passes_one_literal_url_to_curl() {
        let host = "hooks.example.com";
        let parsed = parse_and_validate_webhook_url(
            "https://hooks.example.com/events/{a,b}/[1-3]?team=blue",
            &[host.to_owned()],
        )
        .unwrap();
        let req = OutboundWebhookRequest {
            delivery_id: "whd_0123456789abcdef0123456789abcdef".to_owned(),
            attempt_no: 1,
            resource: "test".to_owned(),
            parsed_url: parsed,
            method: "POST".to_owned(),
            body: "{}".to_owned(),
            headers: Vec::new(),
        };
        let cmd = pinned_https_curl_command("192.0.2.1:443".parse().unwrap(), &req, &[]);
        let args: Vec<_> = cmd.get_args().collect();
        let (options, urls) = args.split_at(args.iter().position(|arg| *arg == "--").unwrap());
        assert!(options.iter().any(|arg| *arg == "--globoff"));
        assert!(
            options
                .windows(2)
                .any(|p| p == ["--resolve", "hooks.example.com:443:192.0.2.1"])
        );
        assert_eq!(
            urls,
            [
                "--",
                "https://hooks.example.com:443/events/{a,b}/[1-3]?team=blue"
            ]
        );
    }

    #[test]
    fn blocks_nat64_teredo_ipv4_translated_non_http_ports_and_hop_by_hop_headers() {
        for v6_str in [
            "::ffff:0:127.0.0.1",
            "2001::1",
            "2001:2::1",
            "2001:1ff::1",
            "64:ff9b::192.0.2.1",
            "64:ff9b:1::1",
        ] {
            let ip: IpAddr = v6_str.parse().unwrap();
            assert!(is_forbidden_webhook_ip(ip), "{v6_str} must be blocked");
        }

        let allow = vec!["hooks.example.com".to_owned()];
        assert!(parse_and_validate_webhook_url("http://hooks.example.com:6379/", &allow).is_err());
        assert!(parse_and_validate_webhook_url("http://hooks.example.com:8080/", &allow).is_err());
        assert!(parse_and_validate_webhook_url("https://hooks.example.com:443/ok", &allow).is_ok());
        assert!(
            parse_and_validate_webhook_url("http://hooks.example.com/caf\u{00e9}", &allow).is_err()
        );

        for bad_hdr in [
            "TE",
            "Upgrade",
            "Expect",
            "Proxy-Authorization",
            "Proxy-Connection",
            "Forwarded",
            "X-Forwarded-For",
        ] {
            assert!(
                validate_webhook_request_parts(
                    "POST",
                    "{}",
                    &[(bad_hdr.to_owned(), "val".to_owned())]
                )
                .is_err(),
                "header {bad_hdr} must be blocked"
            );
        }
        assert!(
            validate_webhook_request_parts(
                "POST",
                "{}",
                &[("X-Custom".to_owned(), "non-ascii-\u{00ff}".to_owned())]
            )
            .is_err()
        );
    }
}

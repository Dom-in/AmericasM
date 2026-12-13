//! Built-in Whitelist Applications client & Ed25519-authenticated wire codec (F02).
//!
//! Players apply to private/whitelisted servers directly from the Server Browser using their
//! canonical Ed25519 identity (`cta:<32-hex>`). Every player mutation and status query is
//! cryptographically bound to `(server_id, identity_id, timestamp_unix, nonce)` so display names
//! can never collide, requests cannot be replayed across servers, and reconnects always recover
//! the exact same application history and decision notifications.

use std::fmt;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use americasm_proto::{
    PlayerIdentity, PlayerIdentityId, ServerListing, verify_ed25519_strict,
};

use crate::BrowserError;
use crate::masterlist::parse_masterlist_base_url;

/// Domain-separation prefix for Ed25519-signed whitelist application requests.
pub const WHITELIST_APP_SIGNING_DOMAIN: &[u8] = b"AMERICASM-WHITELIST-APP-V1\0";

/// Maximum clock skew accepted for signed whitelist application requests (seconds).
pub const APP_SIGNATURE_MAX_SKEW_SECS: u64 = 120;

/// Maximum HTTP response bytes read by [`WhitelistBrowserClient`] (256 KiB).
pub const MAX_WHITELIST_RESPONSE_BYTES: usize = 256 * 1024;

/// Maximum number of configurable questions/fields on a server's application form.
pub const MAX_FORM_FIELDS: usize = 16;

/// Maximum length of a form field identifier (ASCII slug).
pub const MAX_FIELD_ID_LEN: usize = 32;

/// Maximum length of a form field display label.
pub const MAX_FIELD_LABEL_LEN: usize = 96;

/// Maximum length of a form field help/placeholder string.
pub const MAX_FIELD_HELP_LEN: usize = 200;

/// Maximum options in a `Select` form field.
pub const MAX_SELECT_OPTIONS: usize = 16;

/// Maximum length of one `Select` option string.
pub const MAX_OPTION_LEN: usize = 64;

/// Maximum length of a single player answer (Unicode scalar values / bytes bounded).
pub const MAX_ANSWER_LEN: usize = 1024;

/// Maximum length of a player display name attached to an application (advisory only).
pub const MAX_DISPLAY_NAME_LEN: usize = 48;

/// Maximum length of a server intro text shown on the application form.
pub const MAX_INTRO_TEXT_LEN: usize = 512;

/// Maximum length of an admin decision reason / note.
pub const MAX_DECISION_NOTE_LEN: usize = 256;

/// Maximum length of a server identifier string.
pub const MAX_SERVER_ID_LEN: usize = 64;

/// Expected byte length of a per-request anti-replay nonce (16 bytes = 32 lowercase hex chars).
pub const NONCE_BYTES: usize = 16;

/// Hard maximum JSON nesting depth accepted by [`JsonReader::skip_value`] (prevents stack overflow DoS).
pub const MAX_JSON_DEPTH: usize = 32;

/// Supported input field types for configurable whitelist application forms.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormFieldType {
    ShortText,
    LongText,
    Select,
    Checkbox,
}

impl FormFieldType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ShortText => "short_text",
            Self::LongText => "long_text",
            Self::Select => "select",
            Self::Checkbox => "checkbox",
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "short_text" | "text" => Some(Self::ShortText),
            "long_text" | "textarea" => Some(Self::LongText),
            "select" | "dropdown" => Some(Self::Select),
            "checkbox" | "bool" => Some(Self::Checkbox),
            _ => None,
        }
    }
}

/// One configurable question in a server's whitelist application form.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicationFormField {
    pub id: String,
    pub label: String,
    pub field_type: FormFieldType,
    pub required: bool,
    pub max_len: usize,
    pub options: Vec<String>,
    pub placeholder: String,
    pub help_text: String,
}

impl ApplicationFormField {
    /// Validates field definition bounds and identifier syntax.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.is_empty()
            || self.id.len() > MAX_FIELD_ID_LEN
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        {
            return Err("field id must be 1..=32 lowercase ASCII slug characters");
        }
        if self.label.trim().is_empty()
            || self.label.chars().count() > MAX_FIELD_LABEL_LEN
            || has_forbidden_control(&self.label, false)
        {
            return Err("field label must be 1..=96 printable characters");
        }
        if self.placeholder.chars().count() > MAX_FIELD_HELP_LEN
            || has_forbidden_control(&self.placeholder, false)
        {
            return Err("field placeholder exceeds limit or contains control characters");
        }
        if self.help_text.chars().count() > MAX_FIELD_HELP_LEN
            || has_forbidden_control(&self.help_text, false)
        {
            return Err("field help_text exceeds limit or contains control characters");
        }
        if self.max_len == 0 || self.max_len > MAX_ANSWER_LEN {
            return Err("field max_len must be 1..=1024");
        }
        if self.field_type == FormFieldType::Select {
            if self.options.is_empty() || self.options.len() > MAX_SELECT_OPTIONS {
                return Err("select field must define 1..=16 options");
            }
            for opt in &self.options {
                if opt.trim().is_empty()
                    || opt.chars().count() > MAX_OPTION_LEN
                    || has_forbidden_control(opt, false)
                {
                    return Err("select option must be 1..=64 printable characters");
                }
            }
        }
        Ok(())
    }
}

/// Public form specification served by a private server to the Server Browser.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicationFormSpec {
    pub server_id: String,
    pub server_name: String,
    pub enabled: bool,
    pub intro_text: String,
    pub cooldown_secs: u64,
    pub expiry_secs: u64,
    pub fields: Vec<ApplicationFormField>,
}

/// Lifecycle state of a whitelist application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplicationStatus {
    Pending,
    Accepted,
    Rejected,
    Withdrawn,
}

impl ApplicationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Withdrawn => "withdrawn",
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pending" => Some(Self::Pending),
            "accepted" | "approved" => Some(Self::Accepted),
            "rejected" | "denied" => Some(Self::Rejected),
            "withdrawn" => Some(Self::Withdrawn),
            _ => None,
        }
    }

    #[inline]
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Pending)
    }
}

impl fmt::Display for ApplicationStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One field answer submitted by a player.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicationAnswer {
    pub field_id: String,
    pub value: String,
}

/// Ed25519-signed whitelist application submission sent from the Server Browser.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignedApplicationSubmit {
    pub server_id: String,
    pub identity_id: String,
    pub ed25519_pub_hex: String,
    pub display_name: String,
    pub answers: Vec<ApplicationAnswer>,
    pub timestamp_unix: u64,
    pub nonce_hex: String,
    pub signature_hex: String,
}

impl SignedApplicationSubmit {
    /// Signs an application submission with the player's Ed25519 identity.
    pub fn sign(
        identity: &PlayerIdentity,
        server_id: impl Into<String>,
        display_name: impl Into<String>,
        answers: Vec<ApplicationAnswer>,
        timestamp_unix: u64,
        nonce: [u8; NONCE_BYTES],
    ) -> Self {
        let server_id = server_id.into().trim().to_ascii_lowercase();
        let identity_id = identity.id().as_str().to_owned();
        let pubkey = identity.verifying_key_bytes();
        let ed25519_pub_hex = encode_hex(&pubkey);
        let display_name = sanitize_display_name(&display_name.into());
        let nonce_hex = encode_hex(&nonce);
        let digest = submit_signing_bytes(
            &server_id,
            &identity_id,
            &pubkey,
            &display_name,
            &answers,
            timestamp_unix,
            &nonce,
        );
        let sig = identity.sign(&digest);
        Self {
            server_id,
            identity_id,
            ed25519_pub_hex,
            display_name,
            answers,
            timestamp_unix,
            nonce_hex,
            signature_hex: encode_hex(&sig),
        }
    }

    /// Strictly verifies the Ed25519 signature, `cta:` key derivation, nonce format, and skew window.
    pub fn verify(&self, expected_server_id: &str, now_unix: u64) -> Result<PlayerIdentityId, &'static str> {
        verify_common_envelope(
            &self.server_id,
            expected_server_id,
            &self.identity_id,
            &self.ed25519_pub_hex,
            self.timestamp_unix,
            &self.nonce_hex,
            &self.signature_hex,
            now_unix,
        )
        .and_then(|(derived_id, pubkey, nonce, sig)| {
            if self.display_name.is_empty()
                || self.display_name.chars().count() > MAX_DISPLAY_NAME_LEN
                || has_forbidden_control(&self.display_name, false)
            {
                return Err("invalid display_name");
            }
            if self.answers.len() > MAX_FORM_FIELDS {
                return Err("too many answers");
            }
            let digest = submit_signing_bytes(
                &self.server_id.to_ascii_lowercase(),
                derived_id.as_str(),
                &pubkey,
                &self.display_name,
                &self.answers,
                self.timestamp_unix,
                &nonce,
            );
            if !verify_ed25519_strict(&pubkey, &digest, &sig) {
                return Err("invalid Ed25519 application signature");
            }
            Ok(derived_id)
        })
    }
}

/// Ed25519-signed withdrawal request for an active pending application.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignedApplicationWithdraw {
    pub server_id: String,
    pub identity_id: String,
    pub ed25519_pub_hex: String,
    pub application_id: String,
    pub timestamp_unix: u64,
    pub nonce_hex: String,
    pub signature_hex: String,
}

impl SignedApplicationWithdraw {
    pub fn sign(
        identity: &PlayerIdentity,
        server_id: impl Into<String>,
        application_id: impl Into<String>,
        timestamp_unix: u64,
        nonce: [u8; NONCE_BYTES],
    ) -> Self {
        let server_id = server_id.into().trim().to_ascii_lowercase();
        let identity_id = identity.id().as_str().to_owned();
        let application_id = application_id.into().trim().to_owned();
        let pubkey = identity.verifying_key_bytes();
        let ed25519_pub_hex = encode_hex(&pubkey);
        let nonce_hex = encode_hex(&nonce);
        let digest = withdraw_signing_bytes(
            &server_id,
            &identity_id,
            &pubkey,
            &application_id,
            timestamp_unix,
            &nonce,
        );
        let sig = identity.sign(&digest);
        Self {
            server_id,
            identity_id,
            ed25519_pub_hex,
            application_id,
            timestamp_unix,
            nonce_hex,
            signature_hex: encode_hex(&sig),
        }
    }

    pub fn verify(&self, expected_server_id: &str, now_unix: u64) -> Result<PlayerIdentityId, &'static str> {
        verify_common_envelope(
            &self.server_id,
            expected_server_id,
            &self.identity_id,
            &self.ed25519_pub_hex,
            self.timestamp_unix,
            &self.nonce_hex,
            &self.signature_hex,
            now_unix,
        )
        .and_then(|(derived_id, pubkey, nonce, sig)| {
            if self.application_id.is_empty() || self.application_id.len() > 64 {
                return Err("invalid application_id");
            }
            let digest = withdraw_signing_bytes(
                &self.server_id.to_ascii_lowercase(),
                derived_id.as_str(),
                &pubkey,
                &self.application_id,
                self.timestamp_unix,
                &nonce,
            );
            if !verify_ed25519_strict(&pubkey, &digest, &sig) {
                return Err("invalid Ed25519 withdraw signature");
            }
            Ok(derived_id)
        })
    }
}

/// Ed25519-signed query for a player's own application history, status, and unread notifications.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignedApplicationStatusQuery {
    pub server_id: String,
    pub identity_id: String,
    pub ed25519_pub_hex: String,
    pub timestamp_unix: u64,
    pub nonce_hex: String,
    pub signature_hex: String,
}

impl SignedApplicationStatusQuery {
    pub fn sign(
        identity: &PlayerIdentity,
        server_id: impl Into<String>,
        timestamp_unix: u64,
        nonce: [u8; NONCE_BYTES],
    ) -> Self {
        let server_id = server_id.into().trim().to_ascii_lowercase();
        let identity_id = identity.id().as_str().to_owned();
        let pubkey = identity.verifying_key_bytes();
        let ed25519_pub_hex = encode_hex(&pubkey);
        let nonce_hex = encode_hex(&nonce);
        let digest = status_signing_bytes(&server_id, &identity_id, &pubkey, timestamp_unix, &nonce);
        let sig = identity.sign(&digest);
        Self {
            server_id,
            identity_id,
            ed25519_pub_hex,
            timestamp_unix,
            nonce_hex,
            signature_hex: encode_hex(&sig),
        }
    }

    pub fn verify(&self, expected_server_id: &str, now_unix: u64) -> Result<PlayerIdentityId, &'static str> {
        verify_common_envelope(
            &self.server_id,
            expected_server_id,
            &self.identity_id,
            &self.ed25519_pub_hex,
            self.timestamp_unix,
            &self.nonce_hex,
            &self.signature_hex,
            now_unix,
        )
        .and_then(|(derived_id, pubkey, nonce, sig)| {
            let digest = status_signing_bytes(
                &self.server_id.to_ascii_lowercase(),
                derived_id.as_str(),
                &pubkey,
                self.timestamp_unix,
                &nonce,
            );
            if !verify_ed25519_strict(&pubkey, &digest, &sig) {
                return Err("invalid Ed25519 status query signature");
            }
            Ok(derived_id)
        })
    }
}

/// Ed25519-signed acknowledgement of delivered decision notifications.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignedNotificationAck {
    pub server_id: String,
    pub identity_id: String,
    pub ed25519_pub_hex: String,
    pub notification_ids: Vec<String>,
    pub timestamp_unix: u64,
    pub nonce_hex: String,
    pub signature_hex: String,
}

impl SignedNotificationAck {
    pub fn sign(
        identity: &PlayerIdentity,
        server_id: impl Into<String>,
        notification_ids: Vec<String>,
        timestamp_unix: u64,
        nonce: [u8; NONCE_BYTES],
    ) -> Self {
        let server_id = server_id.into().trim().to_ascii_lowercase();
        let identity_id = identity.id().as_str().to_owned();
        let pubkey = identity.verifying_key_bytes();
        let ed25519_pub_hex = encode_hex(&pubkey);
        let nonce_hex = encode_hex(&nonce);
        let digest = ack_signing_bytes(
            &server_id,
            &identity_id,
            &pubkey,
            &notification_ids,
            timestamp_unix,
            &nonce,
        );
        let sig = identity.sign(&digest);
        Self {
            server_id,
            identity_id,
            ed25519_pub_hex,
            notification_ids,
            timestamp_unix,
            nonce_hex,
            signature_hex: encode_hex(&sig),
        }
    }

    pub fn verify(&self, expected_server_id: &str, now_unix: u64) -> Result<PlayerIdentityId, &'static str> {
        verify_common_envelope(
            &self.server_id,
            expected_server_id,
            &self.identity_id,
            &self.ed25519_pub_hex,
            self.timestamp_unix,
            &self.nonce_hex,
            &self.signature_hex,
            now_unix,
        )
        .and_then(|(derived_id, pubkey, nonce, sig)| {
            if self.notification_ids.len() > 64 {
                return Err("too many notification_ids");
            }
            let digest = ack_signing_bytes(
                &self.server_id.to_ascii_lowercase(),
                derived_id.as_str(),
                &pubkey,
                &self.notification_ids,
                self.timestamp_unix,
                &nonce,
            );
            if !verify_ed25519_strict(&pubkey, &digest, &sig) {
                return Err("invalid Ed25519 notification ack signature");
            }
            Ok(derived_id)
        })
    }
}

/// Application record returned to the player in the Server Browser.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrowserApplicationRecord {
    pub application_id: String,
    pub server_id: String,
    pub identity_id: String,
    pub display_name: String,
    pub status: ApplicationStatus,
    pub expired: bool,
    pub submitted_at_unix: u64,
    pub updated_at_unix: u64,
    pub expires_at_unix: Option<u64>,
    pub decided_at_unix: Option<u64>,
    pub decision_note: String,
    pub revision: u64,
    pub answers: Vec<ApplicationAnswer>,
}

/// Decision notification delivered to the applicant on status poll or reconnect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrowserDecisionNotification {
    pub notification_id: String,
    pub application_id: String,
    pub status: ApplicationStatus,
    pub decision_note: String,
    pub created_at_unix: u64,
    pub read_at_unix: Option<u64>,
}

/// Combined status, history, cooldown, and notification summary for one Ed25519 applicant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicantStatusResponse {
    pub server_id: String,
    pub identity_id: String,
    pub whitelisted: bool,
    pub applications_enabled: bool,
    pub can_submit: bool,
    pub cooldown_remaining_secs: u64,
    pub active_application: Option<BrowserApplicationRecord>,
    pub history: Vec<BrowserApplicationRecord>,
    pub unread_notifications: Vec<BrowserDecisionNotification>,
}

/// Returns `true` when a [`ServerListing`] advertises whitelist access (eligible for in-browser apply UI).
pub fn server_advertises_whitelist(listing: &ServerListing) -> bool {
    listing.is_whitelisted()
}

/// Returns `true` when a [`ServerListing`] explicitly advertises built-in whitelist applications.
pub fn server_advertises_applications(listing: &ServerListing) -> bool {
    listing.is_whitelisted()
        && listing.tags.iter().any(|t| {
            t.eq_ignore_ascii_case("whitelist-apps") || t.eq_ignore_ascii_case("apply")
        })
}

/// Pure-Rust HTTP/1.1 client used by the Server Browser to interact with a server's whitelist
/// application endpoints (`/v1/whitelist/form`, `/apply`, `/withdraw`, `/status`, `/notifications/ack`).
#[derive(Clone, Debug)]
pub struct WhitelistBrowserClient {
    base_url: String,
    timeout: Duration,
}

impl WhitelistBrowserClient {
    /// Validates `base_url` (`http://host:port[/prefix]`) and constructs a bounded client.
    pub fn new(base_url: impl Into<String>, timeout: Duration) -> Result<Self, BrowserError> {
        let url = base_url.into();
        let ep = parse_masterlist_base_url(&url)?;
        if ep.https {
            return Err(BrowserError::InvalidMasterlistUrl(
                "direct server application endpoint must use http:// or a TLS-terminating proxy URL".to_owned(),
            ));
        }
        Ok(Self {
            base_url: url,
            timeout: timeout.clamp(Duration::from_millis(100), Duration::from_secs(15)),
        })
    }

    pub fn fetch_form(&self) -> Result<ApplicationFormSpec, BrowserError> {
        let (status, body) = self.http_request("GET", "/v1/whitelist/form", None)?;
        if status != 200 {
            return Err(BrowserError::HttpStatus { status });
        }
        parse_form_spec_json(&body).map_err(BrowserError::MalformedResponse)
    }

    pub fn submit_application(
        &self,
        req: &SignedApplicationSubmit,
    ) -> Result<BrowserApplicationRecord, BrowserError> {
        let payload = encode_signed_submit_json(req);
        let (status, body) = self.http_request("POST", "/v1/whitelist/apply", Some(&payload))?;
        if status != 200 && status != 201 {
            return Err(BrowserError::HttpStatus { status });
        }
        parse_application_record_json(&body).map_err(BrowserError::MalformedResponse)
    }

    pub fn withdraw_application(
        &self,
        req: &SignedApplicationWithdraw,
    ) -> Result<BrowserApplicationRecord, BrowserError> {
        let payload = encode_signed_withdraw_json(req);
        let (status, body) =
            self.http_request("POST", "/v1/whitelist/withdraw", Some(&payload))?;
        if status != 200 {
            return Err(BrowserError::HttpStatus { status });
        }
        parse_application_record_json(&body).map_err(BrowserError::MalformedResponse)
    }

    pub fn fetch_status(
        &self,
        req: &SignedApplicationStatusQuery,
    ) -> Result<ApplicantStatusResponse, BrowserError> {
        let payload = encode_signed_status_query_json(req);
        let (status, body) = self.http_request("POST", "/v1/whitelist/status", Some(&payload))?;
        if status != 200 {
            return Err(BrowserError::HttpStatus { status });
        }
        parse_applicant_status_json(&body).map_err(BrowserError::MalformedResponse)
    }

    pub fn ack_notifications(
        &self,
        req: &SignedNotificationAck,
    ) -> Result<usize, BrowserError> {
        let payload = encode_signed_notification_ack_json(req);
        let (status, body) =
            self.http_request("POST", "/v1/whitelist/notifications/ack", Some(&payload))?;
        if status != 200 {
            return Err(BrowserError::HttpStatus { status });
        }
        let mut reader = JsonReader::new(&body);
        reader.skip_ws();
        reader.expect('{').map_err(BrowserError::MalformedResponse)?;
        let mut acked = 0usize;
        reader.skip_ws();
        if reader.peek() != Some('}') {
            loop {
                reader.skip_ws();
                let key = reader.read_string().map_err(BrowserError::MalformedResponse)?;
                reader.skip_ws();
                reader.expect(':').map_err(BrowserError::MalformedResponse)?;
                reader.skip_ws();
                if key == "acknowledged" {
                    acked = reader.read_u64().map_err(BrowserError::MalformedResponse)? as usize;
                } else {
                    reader.skip_value().map_err(BrowserError::MalformedResponse)?;
                }
                reader.skip_ws();
                if reader.peek() == Some(',') {
                    reader.next_char();
                } else {
                    break;
                }
            }
        }
        reader.expect('}').map_err(BrowserError::MalformedResponse)?;
        reader.expect_eof().map_err(BrowserError::MalformedResponse)?;
        Ok(acked)
    }

    fn http_request(
        &self,
        method: &str,
        subpath: &str,
        body: Option<&str>,
    ) -> Result<(u16, String), BrowserError> {
        let ep = parse_masterlist_base_url(&self.base_url)?;
        let host_port = ep.host_port();
        let full_path = format!("{}{}", ep.base_path.trim_end_matches('/'), subpath);

        let started = Instant::now();
        let addr = host_port
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| BrowserError::InvalidEndpoint(host_port.clone()))?;
        let mut stream = TcpStream::connect_timeout(&addr, self.timeout)?;
        let _ = stream.set_read_timeout(Some(self.timeout));
        let _ = stream.set_write_timeout(Some(self.timeout));

        let body_bytes = body.unwrap_or("").as_bytes();
        let mut req = format!(
            "{method} {full_path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n"
        );
        if body.is_some() {
            req.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body_bytes.len()
            ));
        }
        req.push_str("\r\n");
        let mut wire = Vec::with_capacity(req.len() + body_bytes.len());
        wire.extend_from_slice(req.as_bytes());
        wire.extend_from_slice(body_bytes);
        stream.write_all(&wire)?;
        let _ = stream.flush();

        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            if started.elapsed() > self.timeout {
                return Err(BrowserError::Timeout);
            }
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if raw.len() + n > MAX_WHITELIST_RESPONSE_BYTES {
                        return Err(BrowserError::ResponseTooLarge {
                            max: MAX_WHITELIST_RESPONSE_BYTES,
                        });
                    }
                    raw.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(BrowserError::Io(e)),
            }
        }

        let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            return Err(BrowserError::MalformedResponse(
                "missing HTTP header terminator".to_owned(),
            ));
        };
        let header_str = std::str::from_utf8(&raw[..hdr_end])
            .map_err(|_| BrowserError::MalformedResponse("invalid UTF-8 HTTP headers".to_owned()))?;
        let status = header_str
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| BrowserError::MalformedResponse("missing HTTP status".to_owned()))?;
        let resp_body = String::from_utf8(raw[hdr_end + 4..].to_vec())
            .map_err(|_| BrowserError::MalformedResponse("invalid UTF-8 HTTP body".to_owned()))?;
        Ok((status, resp_body))
    }
}

// ---------------------------------------------------------------------------
// Signing & Verification Helpers
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn verify_common_envelope(
    server_id: &str,
    expected_server_id: &str,
    identity_id: &str,
    ed25519_pub_hex: &str,
    timestamp_unix: u64,
    nonce_hex: &str,
    signature_hex: &str,
    now_unix: u64,
) -> Result<(PlayerIdentityId, [u8; 32], [u8; NONCE_BYTES], [u8; 64]), &'static str> {
    if server_id.is_empty()
        || server_id.len() > MAX_SERVER_ID_LEN
        || !server_id.eq_ignore_ascii_case(expected_server_id)
    {
        return Err("server_id mismatch");
    }
    if now_unix.abs_diff(timestamp_unix) > APP_SIGNATURE_MAX_SKEW_SECS {
        return Err("request timestamp outside allowed skew window");
    }
    let pubkey =
        decode_hex_fixed::<32>(ed25519_pub_hex).ok_or("invalid ed25519_pub_hex")?;
    let nonce =
        decode_hex_fixed::<NONCE_BYTES>(nonce_hex).ok_or("invalid nonce_hex")?;
    let sig = decode_hex_fixed::<64>(signature_hex).ok_or("invalid signature_hex")?;
    let derived_id = PlayerIdentityId::from_pubkey(&pubkey);
    let parsed_claimed = PlayerIdentityId::parse(identity_id).ok_or("invalid identity_id")?;
    if derived_id != parsed_claimed {
        return Err("identity_id does not match ed25519 public key");
    }
    Ok((derived_id, pubkey, nonce, sig))
}

fn submit_signing_bytes(
    server_id: &str,
    identity_id: &str,
    pubkey: &[u8; 32],
    display_name: &str,
    answers: &[ApplicationAnswer],
    timestamp_unix: u64,
    nonce: &[u8; NONCE_BYTES],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(256);
    buf.extend_from_slice(WHITELIST_APP_SIGNING_DOMAIN);
    push_lp(&mut buf, b"submit");
    push_lp(&mut buf, server_id.as_bytes());
    push_lp(&mut buf, identity_id.as_bytes());
    buf.extend_from_slice(pubkey);
    push_lp(&mut buf, display_name.as_bytes());
    buf.extend_from_slice(&(answers.len() as u32).to_le_bytes());
    for ans in answers {
        push_lp(&mut buf, ans.field_id.as_bytes());
        push_lp(&mut buf, ans.value.as_bytes());
    }
    buf.extend_from_slice(&timestamp_unix.to_le_bytes());
    buf.extend_from_slice(nonce);
    buf
}

fn withdraw_signing_bytes(
    server_id: &str,
    identity_id: &str,
    pubkey: &[u8; 32],
    application_id: &str,
    timestamp_unix: u64,
    nonce: &[u8; NONCE_BYTES],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(192);
    buf.extend_from_slice(WHITELIST_APP_SIGNING_DOMAIN);
    push_lp(&mut buf, b"withdraw");
    push_lp(&mut buf, server_id.as_bytes());
    push_lp(&mut buf, identity_id.as_bytes());
    buf.extend_from_slice(pubkey);
    push_lp(&mut buf, application_id.as_bytes());
    buf.extend_from_slice(&timestamp_unix.to_le_bytes());
    buf.extend_from_slice(nonce);
    buf
}

fn status_signing_bytes(
    server_id: &str,
    identity_id: &str,
    pubkey: &[u8; 32],
    timestamp_unix: u64,
    nonce: &[u8; NONCE_BYTES],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(160);
    buf.extend_from_slice(WHITELIST_APP_SIGNING_DOMAIN);
    push_lp(&mut buf, b"status");
    push_lp(&mut buf, server_id.as_bytes());
    push_lp(&mut buf, identity_id.as_bytes());
    buf.extend_from_slice(pubkey);
    buf.extend_from_slice(&timestamp_unix.to_le_bytes());
    buf.extend_from_slice(nonce);
    buf
}

fn ack_signing_bytes(
    server_id: &str,
    identity_id: &str,
    pubkey: &[u8; 32],
    notification_ids: &[String],
    timestamp_unix: u64,
    nonce: &[u8; NONCE_BYTES],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(192);
    buf.extend_from_slice(WHITELIST_APP_SIGNING_DOMAIN);
    push_lp(&mut buf, b"ack");
    push_lp(&mut buf, server_id.as_bytes());
    push_lp(&mut buf, identity_id.as_bytes());
    buf.extend_from_slice(pubkey);
    buf.extend_from_slice(&(notification_ids.len() as u32).to_le_bytes());
    for id in notification_ids {
        push_lp(&mut buf, id.as_bytes());
    }
    buf.extend_from_slice(&timestamp_unix.to_le_bytes());
    buf.extend_from_slice(nonce);
    buf
}

fn push_lp(buf: &mut Vec<u8>, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
    buf.extend_from_slice(data);
}

pub fn sanitize_display_name(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_DISPLAY_NAME_LEN)
        .collect();
    if clean.trim().is_empty() {
        "Player".to_owned()
    } else {
        clean.trim().to_owned()
    }
}

pub fn has_forbidden_control(s: &str, allow_newlines: bool) -> bool {
    s.chars().any(|c| {
        if allow_newlines && (c == '\n' || c == '\r' || c == '\t') {
            false
        } else {
            c.is_control()
        }
    })
}

pub fn encode_hex(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn decode_hex_fixed<const N: usize>(hex: &str) -> Option<[u8; N]> {
    let bytes = hex.as_bytes();
    if bytes.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_val(bytes[i * 2])?;
        let lo = hex_val(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust JSON Codecs
// ---------------------------------------------------------------------------

pub fn push_json_str(out: &mut String, s: &str) {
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

pub fn encode_form_field_json(field: &ApplicationFormField) -> String {
    let mut out = String::with_capacity(192);
    out.push_str("{\"id\":");
    push_json_str(&mut out, &field.id);
    out.push_str(",\"label\":");
    push_json_str(&mut out, &field.label);
    out.push_str(",\"field_type\":");
    push_json_str(&mut out, field.field_type.as_str());
    out.push_str(&format!(
        ",\"required\":{},\"max_len\":{},\"options\":[",
        field.required, field.max_len
    ));
    for (i, opt) in field.options.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, opt);
    }
    out.push_str("],\"placeholder\":");
    push_json_str(&mut out, &field.placeholder);
    out.push_str(",\"help_text\":");
    push_json_str(&mut out, &field.help_text);
    out.push('}');
    out
}

pub fn encode_form_spec_json(spec: &ApplicationFormSpec) -> String {
    let mut out = String::with_capacity(512);
    out.push_str("{\"server_id\":");
    push_json_str(&mut out, &spec.server_id);
    out.push_str(",\"server_name\":");
    push_json_str(&mut out, &spec.server_name);
    out.push_str(&format!(",\"enabled\":{},\"intro_text\":", spec.enabled));
    push_json_str(&mut out, &spec.intro_text);
    out.push_str(&format!(
        ",\"cooldown_secs\":{},\"expiry_secs\":{},\"fields\":[",
        spec.cooldown_secs, spec.expiry_secs
    ));
    for (i, field) in spec.fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&encode_form_field_json(field));
    }
    out.push_str("]}");
    out
}

pub fn encode_signed_submit_json(req: &SignedApplicationSubmit) -> String {
    let mut out = String::with_capacity(512);
    out.push_str("{\"server_id\":");
    push_json_str(&mut out, &req.server_id);
    out.push_str(",\"identity_id\":");
    push_json_str(&mut out, &req.identity_id);
    out.push_str(",\"ed25519_pub_hex\":");
    push_json_str(&mut out, &req.ed25519_pub_hex);
    out.push_str(",\"display_name\":");
    push_json_str(&mut out, &req.display_name);
    out.push_str(",\"answers\":[");
    for (i, ans) in req.answers.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"field_id\":");
        push_json_str(&mut out, &ans.field_id);
        out.push_str(",\"value\":");
        push_json_str(&mut out, &ans.value);
        out.push('}');
    }
    out.push_str(&format!(
        "],\"timestamp_unix\":{},\"nonce_hex\":",
        req.timestamp_unix
    ));
    push_json_str(&mut out, &req.nonce_hex);
    out.push_str(",\"signature_hex\":");
    push_json_str(&mut out, &req.signature_hex);
    out.push('}');
    out
}

pub fn encode_signed_withdraw_json(req: &SignedApplicationWithdraw) -> String {
    let mut out = String::with_capacity(320);
    out.push_str("{\"server_id\":");
    push_json_str(&mut out, &req.server_id);
    out.push_str(",\"identity_id\":");
    push_json_str(&mut out, &req.identity_id);
    out.push_str(",\"ed25519_pub_hex\":");
    push_json_str(&mut out, &req.ed25519_pub_hex);
    out.push_str(",\"application_id\":");
    push_json_str(&mut out, &req.application_id);
    out.push_str(&format!(
        ",\"timestamp_unix\":{},\"nonce_hex\":",
        req.timestamp_unix
    ));
    push_json_str(&mut out, &req.nonce_hex);
    out.push_str(",\"signature_hex\":");
    push_json_str(&mut out, &req.signature_hex);
    out.push('}');
    out
}

pub fn encode_signed_status_query_json(req: &SignedApplicationStatusQuery) -> String {
    let mut out = String::with_capacity(280);
    out.push_str("{\"server_id\":");
    push_json_str(&mut out, &req.server_id);
    out.push_str(",\"identity_id\":");
    push_json_str(&mut out, &req.identity_id);
    out.push_str(",\"ed25519_pub_hex\":");
    push_json_str(&mut out, &req.ed25519_pub_hex);
    out.push_str(&format!(
        ",\"timestamp_unix\":{},\"nonce_hex\":",
        req.timestamp_unix
    ));
    push_json_str(&mut out, &req.nonce_hex);
    out.push_str(",\"signature_hex\":");
    push_json_str(&mut out, &req.signature_hex);
    out.push('}');
    out
}

pub fn encode_signed_notification_ack_json(req: &SignedNotificationAck) -> String {
    let mut out = String::with_capacity(320);
    out.push_str("{\"server_id\":");
    push_json_str(&mut out, &req.server_id);
    out.push_str(",\"identity_id\":");
    push_json_str(&mut out, &req.identity_id);
    out.push_str(",\"ed25519_pub_hex\":");
    push_json_str(&mut out, &req.ed25519_pub_hex);
    out.push_str(",\"notification_ids\":[");
    for (i, id) in req.notification_ids.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, id);
    }
    out.push_str(&format!(
        "],\"timestamp_unix\":{},\"nonce_hex\":",
        req.timestamp_unix
    ));
    push_json_str(&mut out, &req.nonce_hex);
    out.push_str(",\"signature_hex\":");
    push_json_str(&mut out, &req.signature_hex);
    out.push('}');
    out
}

pub fn encode_application_record_json(rec: &BrowserApplicationRecord) -> String {
    let mut out = String::with_capacity(384);
    out.push_str("{\"application_id\":");
    push_json_str(&mut out, &rec.application_id);
    out.push_str(",\"server_id\":");
    push_json_str(&mut out, &rec.server_id);
    out.push_str(",\"identity_id\":");
    push_json_str(&mut out, &rec.identity_id);
    out.push_str(",\"display_name\":");
    push_json_str(&mut out, &rec.display_name);
    out.push_str(",\"status\":");
    push_json_str(&mut out, rec.status.as_str());
    out.push_str(&format!(
        ",\"expired\":{},\"submitted_at_unix\":{},\"updated_at_unix\":{},\"expires_at_unix\":{},\"decided_at_unix\":{},\"decision_note\":",
        rec.expired,
        rec.submitted_at_unix,
        rec.updated_at_unix,
        opt_u64_json(rec.expires_at_unix),
        opt_u64_json(rec.decided_at_unix),
    ));
    push_json_str(&mut out, &rec.decision_note);
    out.push_str(&format!(",\"revision\":{},\"answers\":[", rec.revision));
    for (i, ans) in rec.answers.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"field_id\":");
        push_json_str(&mut out, &ans.field_id);
        out.push_str(",\"value\":");
        push_json_str(&mut out, &ans.value);
        out.push('}');
    }
    out.push_str("]}");
    out
}

pub fn encode_notification_json(n: &BrowserDecisionNotification) -> String {
    let mut out = String::with_capacity(200);
    out.push_str("{\"notification_id\":");
    push_json_str(&mut out, &n.notification_id);
    out.push_str(",\"application_id\":");
    push_json_str(&mut out, &n.application_id);
    out.push_str(",\"status\":");
    push_json_str(&mut out, n.status.as_str());
    out.push_str(",\"decision_note\":");
    push_json_str(&mut out, &n.decision_note);
    out.push_str(&format!(
        ",\"created_at_unix\":{},\"read_at_unix\":{}}}",
        n.created_at_unix,
        opt_u64_json(n.read_at_unix)
    ));
    out
}

pub fn encode_applicant_status_json(resp: &ApplicantStatusResponse) -> String {
    let mut out = String::with_capacity(512);
    out.push_str("{\"server_id\":");
    push_json_str(&mut out, &resp.server_id);
    out.push_str(",\"identity_id\":");
    push_json_str(&mut out, &resp.identity_id);
    out.push_str(&format!(
        ",\"whitelisted\":{},\"applications_enabled\":{},\"can_submit\":{},\"cooldown_remaining_secs\":{},\"active_application\":",
        resp.whitelisted,
        resp.applications_enabled,
        resp.can_submit,
        resp.cooldown_remaining_secs,
    ));
    match &resp.active_application {
        Some(rec) => out.push_str(&encode_application_record_json(rec)),
        None => out.push_str("null"),
    }
    out.push_str(",\"history\":[");
    for (i, rec) in resp.history.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&encode_application_record_json(rec));
    }
    out.push_str("],\"unread_notifications\":[");
    for (i, n) in resp.unread_notifications.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&encode_notification_json(n));
    }
    out.push_str("]}");
    out
}

fn opt_u64_json(v: Option<u64>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "null".to_owned(),
    }
}

pub fn parse_form_spec_json(text: &str) -> Result<ApplicationFormSpec, String> {
    let mut p = JsonReader::new(text);
    p.skip_ws();
    p.expect('{')?;
    let mut server_id = String::new();
    let mut server_name = String::new();
    let mut enabled = false;
    let mut intro_text = String::new();
    let mut cooldown_secs = 0u64;
    let mut expiry_secs = 0u64;
    let mut fields = Vec::new();
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "server_id" => server_id = p.read_string()?,
                "server_name" => server_name = p.read_string()?,
                "enabled" => enabled = p.read_bool()?,
                "intro_text" => intro_text = p.read_string()?,
                "cooldown_secs" => cooldown_secs = p.read_u64()?,
                "expiry_secs" => expiry_secs = p.read_u64()?,
                "fields" => fields = parse_form_fields_array(&mut p)?,
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    p.expect_eof()?;
    Ok(ApplicationFormSpec {
        server_id,
        server_name,
        enabled,
        intro_text,
        cooldown_secs,
        expiry_secs,
        fields,
    })
}

pub fn parse_signed_submit_json(text: &str) -> Result<SignedApplicationSubmit, String> {
    let mut p = JsonReader::new(text);
    p.skip_ws();
    p.expect('{')?;
    let mut server_id = String::new();
    let mut identity_id = String::new();
    let mut ed25519_pub_hex = String::new();
    let mut display_name = String::new();
    let mut answers = Vec::new();
    let mut timestamp_unix = 0u64;
    let mut nonce_hex = String::new();
    let mut signature_hex = String::new();
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "server_id" => server_id = p.read_string()?,
                "identity_id" => identity_id = p.read_string()?,
                "ed25519_pub_hex" => ed25519_pub_hex = p.read_string()?,
                "display_name" => display_name = p.read_string()?,
                "answers" => answers = parse_answers_array(&mut p)?,
                "timestamp_unix" => timestamp_unix = p.read_u64()?,
                "nonce_hex" => nonce_hex = p.read_string()?,
                "signature_hex" => signature_hex = p.read_string()?,
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    p.expect_eof()?;
    Ok(SignedApplicationSubmit {
        server_id,
        identity_id,
        ed25519_pub_hex,
        display_name,
        answers,
        timestamp_unix,
        nonce_hex,
        signature_hex,
    })
}

pub fn parse_signed_withdraw_json(text: &str) -> Result<SignedApplicationWithdraw, String> {
    let mut p = JsonReader::new(text);
    p.skip_ws();
    p.expect('{')?;
    let mut server_id = String::new();
    let mut identity_id = String::new();
    let mut ed25519_pub_hex = String::new();
    let mut application_id = String::new();
    let mut timestamp_unix = 0u64;
    let mut nonce_hex = String::new();
    let mut signature_hex = String::new();
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "server_id" => server_id = p.read_string()?,
                "identity_id" => identity_id = p.read_string()?,
                "ed25519_pub_hex" => ed25519_pub_hex = p.read_string()?,
                "application_id" => application_id = p.read_string()?,
                "timestamp_unix" => timestamp_unix = p.read_u64()?,
                "nonce_hex" => nonce_hex = p.read_string()?,
                "signature_hex" => signature_hex = p.read_string()?,
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    p.expect_eof()?;
    Ok(SignedApplicationWithdraw {
        server_id,
        identity_id,
        ed25519_pub_hex,
        application_id,
        timestamp_unix,
        nonce_hex,
        signature_hex,
    })
}

pub fn parse_signed_status_query_json(text: &str) -> Result<SignedApplicationStatusQuery, String> {
    let mut p = JsonReader::new(text);
    p.skip_ws();
    p.expect('{')?;
    let mut server_id = String::new();
    let mut identity_id = String::new();
    let mut ed25519_pub_hex = String::new();
    let mut timestamp_unix = 0u64;
    let mut nonce_hex = String::new();
    let mut signature_hex = String::new();
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "server_id" => server_id = p.read_string()?,
                "identity_id" => identity_id = p.read_string()?,
                "ed25519_pub_hex" => ed25519_pub_hex = p.read_string()?,
                "timestamp_unix" => timestamp_unix = p.read_u64()?,
                "nonce_hex" => nonce_hex = p.read_string()?,
                "signature_hex" => signature_hex = p.read_string()?,
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    p.expect_eof()?;
    Ok(SignedApplicationStatusQuery {
        server_id,
        identity_id,
        ed25519_pub_hex,
        timestamp_unix,
        nonce_hex,
        signature_hex,
    })
}

pub fn parse_signed_notification_ack_json(text: &str) -> Result<SignedNotificationAck, String> {
    let mut p = JsonReader::new(text);
    p.skip_ws();
    p.expect('{')?;
    let mut server_id = String::new();
    let mut identity_id = String::new();
    let mut ed25519_pub_hex = String::new();
    let mut notification_ids = Vec::new();
    let mut timestamp_unix = 0u64;
    let mut nonce_hex = String::new();
    let mut signature_hex = String::new();
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "server_id" => server_id = p.read_string()?,
                "identity_id" => identity_id = p.read_string()?,
                "ed25519_pub_hex" => ed25519_pub_hex = p.read_string()?,
                "notification_ids" => notification_ids = parse_string_array(&mut p)?,
                "timestamp_unix" => timestamp_unix = p.read_u64()?,
                "nonce_hex" => nonce_hex = p.read_string()?,
                "signature_hex" => signature_hex = p.read_string()?,
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    p.expect_eof()?;
    Ok(SignedNotificationAck {
        server_id,
        identity_id,
        ed25519_pub_hex,
        notification_ids,
        timestamp_unix,
        nonce_hex,
        signature_hex,
    })
}

pub fn parse_application_record_json(text: &str) -> Result<BrowserApplicationRecord, String> {
    let mut p = JsonReader::new(text);
    p.skip_ws();
    let rec = parse_application_record_obj(&mut p)?;
    p.expect_eof()?;
    Ok(rec)
}

pub fn parse_applicant_status_json(text: &str) -> Result<ApplicantStatusResponse, String> {
    let mut p = JsonReader::new(text);
    p.skip_ws();
    p.expect('{')?;
    let mut server_id = String::new();
    let mut identity_id = String::new();
    let mut whitelisted = false;
    let mut applications_enabled = false;
    let mut can_submit = false;
    let mut cooldown_remaining_secs = 0u64;
    let mut active_application = None;
    let mut history = Vec::new();
    let mut unread_notifications = Vec::new();
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "server_id" => server_id = p.read_string()?,
                "identity_id" => identity_id = p.read_string()?,
                "whitelisted" => whitelisted = p.read_bool()?,
                "applications_enabled" => applications_enabled = p.read_bool()?,
                "can_submit" => can_submit = p.read_bool()?,
                "cooldown_remaining_secs" => cooldown_remaining_secs = p.read_u64()?,
                "active_application" => {
                    if p.try_null() {
                        active_application = None;
                    } else {
                        active_application = Some(parse_application_record_obj(&mut p)?);
                    }
                }
                "history" => {
                    p.expect('[')?;
                    p.skip_ws();
                    if p.peek() != Some(']') {
                        loop {
                            p.skip_ws();
                            history.push(parse_application_record_obj(&mut p)?);
                            p.skip_ws();
                            if p.peek() == Some(',') {
                                p.next_char();
                            } else {
                                break;
                            }
                        }
                    }
                    p.expect(']')?;
                }
                "unread_notifications" => {
                    p.expect('[')?;
                    p.skip_ws();
                    if p.peek() != Some(']') {
                        loop {
                            p.skip_ws();
                            unread_notifications.push(parse_notification_obj(&mut p)?);
                            p.skip_ws();
                            if p.peek() == Some(',') {
                                p.next_char();
                            } else {
                                break;
                            }
                        }
                    }
                    p.expect(']')?;
                }
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    p.expect_eof()?;
    Ok(ApplicantStatusResponse {
        server_id,
        identity_id,
        whitelisted,
        applications_enabled,
        can_submit,
        cooldown_remaining_secs,
        active_application,
        history,
        unread_notifications,
    })
}

pub fn parse_form_fields_json_array(text: &str) -> Result<Vec<ApplicationFormField>, String> {
    let mut p = JsonReader::new(text);
    p.skip_ws();
    let fields = parse_form_fields_array(&mut p)?;
    p.expect_eof()?;
    Ok(fields)
}

fn parse_form_fields_array(p: &mut JsonReader<'_>) -> Result<Vec<ApplicationFormField>, String> {
    p.expect('[')?;
    let mut out = Vec::new();
    p.skip_ws();
    if p.peek() != Some(']') {
        loop {
            p.skip_ws();
            out.push(parse_form_field_obj(p)?);
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect(']')?;
    Ok(out)
}

fn parse_form_field_obj(p: &mut JsonReader<'_>) -> Result<ApplicationFormField, String> {
    p.expect('{')?;
    let mut id = String::new();
    let mut label = String::new();
    let mut field_type = FormFieldType::ShortText;
    let mut required = true;
    let mut max_len = 256usize;
    let mut options = Vec::new();
    let mut placeholder = String::new();
    let mut help_text = String::new();
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "id" => id = p.read_string()?,
                "label" => label = p.read_string()?,
                "field_type" => {
                    let raw = p.read_string()?;
                    field_type = FormFieldType::parse_str(&raw)
                        .ok_or_else(|| format!("unknown field_type '{raw}'"))?;
                }
                "required" => required = p.read_bool()?,
                "max_len" => max_len = p.read_u64()? as usize,
                "options" => options = parse_string_array(p)?,
                "placeholder" => placeholder = p.read_string()?,
                "help_text" => help_text = p.read_string()?,
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    Ok(ApplicationFormField {
        id,
        label,
        field_type,
        required,
        max_len,
        options,
        placeholder,
        help_text,
    })
}

fn parse_answers_array(p: &mut JsonReader<'_>) -> Result<Vec<ApplicationAnswer>, String> {
    p.expect('[')?;
    let mut out = Vec::new();
    p.skip_ws();
    if p.peek() != Some(']') {
        loop {
            p.skip_ws();
            p.expect('{')?;
            let mut field_id = String::new();
            let mut value = String::new();
            p.skip_ws();
            if p.peek() != Some('}') {
                loop {
                    p.skip_ws();
                    let key = p.read_string()?;
                    p.skip_ws();
                    p.expect(':')?;
                    p.skip_ws();
                    match key.as_str() {
                        "field_id" => field_id = p.read_string()?,
                        "value" => value = p.read_string()?,
                        _ => p.skip_value()?,
                    }
                    p.skip_ws();
                    if p.peek() == Some(',') {
                        p.next_char();
                    } else {
                        break;
                    }
                }
            }
            p.expect('}')?;
            out.push(ApplicationAnswer { field_id, value });
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect(']')?;
    Ok(out)
}

fn parse_application_record_obj(p: &mut JsonReader<'_>) -> Result<BrowserApplicationRecord, String> {
    p.expect('{')?;
    let mut application_id = String::new();
    let mut server_id = String::new();
    let mut identity_id = String::new();
    let mut display_name = String::new();
    let mut status = ApplicationStatus::Pending;
    let mut expired = false;
    let mut submitted_at_unix = 0u64;
    let mut updated_at_unix = 0u64;
    let mut expires_at_unix = None;
    let mut decided_at_unix = None;
    let mut decision_note = String::new();
    let mut revision = 0u64;
    let mut answers = Vec::new();
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "application_id" => application_id = p.read_string()?,
                "server_id" => server_id = p.read_string()?,
                "identity_id" => identity_id = p.read_string()?,
                "display_name" => display_name = p.read_string()?,
                "status" => {
                    let s = p.read_string()?;
                    status = ApplicationStatus::parse_str(&s)
                        .ok_or_else(|| format!("unknown status '{s}'"))?;
                }
                "expired" => expired = p.read_bool()?,
                "submitted_at_unix" => submitted_at_unix = p.read_u64()?,
                "updated_at_unix" => updated_at_unix = p.read_u64()?,
                "expires_at_unix" => expires_at_unix = p.read_opt_u64()?,
                "decided_at_unix" => decided_at_unix = p.read_opt_u64()?,
                "decision_note" => decision_note = p.read_string()?,
                "revision" => revision = p.read_u64()?,
                "answers" => answers = parse_answers_array(p)?,
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    Ok(BrowserApplicationRecord {
        application_id,
        server_id,
        identity_id,
        display_name,
        status,
        expired,
        submitted_at_unix,
        updated_at_unix,
        expires_at_unix,
        decided_at_unix,
        decision_note,
        revision,
        answers,
    })
}

fn parse_notification_obj(p: &mut JsonReader<'_>) -> Result<BrowserDecisionNotification, String> {
    p.expect('{')?;
    let mut notification_id = String::new();
    let mut application_id = String::new();
    let mut status = ApplicationStatus::Pending;
    let mut decision_note = String::new();
    let mut created_at_unix = 0u64;
    let mut read_at_unix = None;
    p.skip_ws();
    if p.peek() != Some('}') {
        loop {
            p.skip_ws();
            let key = p.read_string()?;
            p.skip_ws();
            p.expect(':')?;
            p.skip_ws();
            match key.as_str() {
                "notification_id" => notification_id = p.read_string()?,
                "application_id" => application_id = p.read_string()?,
                "status" => {
                    let s = p.read_string()?;
                    status = ApplicationStatus::parse_str(&s)
                        .ok_or_else(|| format!("unknown status '{s}'"))?;
                }
                "decision_note" => decision_note = p.read_string()?,
                "created_at_unix" => created_at_unix = p.read_u64()?,
                "read_at_unix" => read_at_unix = p.read_opt_u64()?,
                _ => p.skip_value()?,
            }
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect('}')?;
    Ok(BrowserDecisionNotification {
        notification_id,
        application_id,
        status,
        decision_note,
        created_at_unix,
        read_at_unix,
    })
}

fn parse_string_array(p: &mut JsonReader<'_>) -> Result<Vec<String>, String> {
    p.expect('[')?;
    let mut out = Vec::new();
    p.skip_ws();
    if p.peek() != Some(']') {
        loop {
            p.skip_ws();
            out.push(p.read_string()?);
            p.skip_ws();
            if p.peek() == Some(',') {
                p.next_char();
            } else {
                break;
            }
        }
    }
    p.expect(']')?;
    Ok(out)
}

/// Minimal zero-dependency recursive-descent JSON reader.
pub struct JsonReader<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> JsonReader<'a> {
    pub fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    pub fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_ascii_whitespace() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    pub fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    pub fn next_char(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    pub fn expect(&mut self, ch: char) -> Result<(), String> {
        match self.next_char() {
            Some(c) if c == ch => Ok(()),
            other => Err(format!("expected '{ch}', found {other:?} at byte {}", self.pos)),
        }
    }

    pub fn try_null(&mut self) -> bool {
        if self.src[self.pos..].starts_with("null") {
            self.pos += 4;
            true
        } else {
            false
        }
    }

    pub fn read_bool(&mut self) -> Result<bool, String> {
        if self.src[self.pos..].starts_with("true") {
            self.pos += 4;
            Ok(true)
        } else if self.src[self.pos..].starts_with("false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(format!("expected boolean at byte {}", self.pos))
        }
    }

    pub fn read_u64(&mut self) -> Result<u64, String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(format!("expected unsigned integer at byte {start}"));
        }
        self.src[start..self.pos]
            .parse::<u64>()
            .map_err(|_| format!("invalid u64 at byte {start}"))
    }

    pub fn read_opt_u64(&mut self) -> Result<Option<u64>, String> {
        if self.try_null() {
            Ok(None)
        } else {
            self.read_u64().map(Some)
        }
    }

    pub fn read_string(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut out = String::new();
        while let Some(c) = self.next_char() {
            match c {
                '"' => return Ok(out),
                '\\' => match self.next_char() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('b') => out.push('\u{0008}'),
                    Some('f') => out.push('\u{000C}'),
                    Some('u') => {
                        let hex = self
                            .src
                            .get(self.pos..self.pos + 4)
                            .ok_or("truncated \\u escape")?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| "invalid \\u hex escape")?;
                        self.pos += 4;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                    _ => return Err("invalid JSON string escape".to_owned()),
                },
                other => out.push(other),
            }
        }
        Err("unterminated JSON string".to_owned())
    }

    pub fn expect_eof(&mut self) -> Result<(), String> {
        self.skip_ws();
        if let Some(c) = self.peek() {
            Err(format!("unexpected trailing token '{c}' at byte {}", self.pos))
        } else {
            Ok(())
        }
    }

    pub fn skip_value(&mut self) -> Result<(), String> {
        self.skip_value_depth(0)
    }

    fn skip_value_depth(&mut self, depth: usize) -> Result<(), String> {
        if depth >= MAX_JSON_DEPTH {
            return Err(format!("JSON nesting depth exceeded limit ({MAX_JSON_DEPTH})"));
        }
        self.skip_ws();
        match self.peek() {
            Some('"') => {
                let _ = self.read_string()?;
                Ok(())
            }
            Some('{') => {
                self.next_char();
                self.skip_ws();
                if self.peek() != Some('}') {
                    loop {
                        self.skip_ws();
                        let _ = self.read_string()?;
                        self.skip_ws();
                        self.expect(':')?;
                        self.skip_value_depth(depth + 1)?;
                        self.skip_ws();
                        if self.peek() == Some(',') {
                            self.next_char();
                        } else {
                            break;
                        }
                    }
                }
                self.expect('}')
            }
            Some('[') => {
                self.next_char();
                self.skip_ws();
                if self.peek() != Some(']') {
                    loop {
                        self.skip_value_depth(depth + 1)?;
                        self.skip_ws();
                        if self.peek() == Some(',') {
                            self.next_char();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(']')
            }
            Some('t' | 'f') => {
                let _ = self.read_bool()?;
                Ok(())
            }
            Some('n') => {
                if self.try_null() {
                    Ok(())
                } else {
                    Err("invalid literal".to_owned())
                }
            }
            Some(c) if c == '-' || c.is_ascii_digit() => {
                while let Some(d) = self.peek() {
                    if d.is_ascii_digit() || matches!(d, '-' | '+' | '.' | 'e' | 'E') {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                Ok(())
            }
            other => Err(format!("unexpected JSON token {other:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn signed_submit_roundtrip_and_tamper_rejection() {
        let id = PlayerIdentity::from_secret_bytes([7u8; 32]);
        let req = SignedApplicationSubmit::sign(
            &id,
            "cta:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "Alex Rivera",
            vec![ApplicationAnswer {
                field_id: "concept".to_owned(),
                value: "Paramedic in Harbor City".to_owned(),
            }],
            1_700_000_000,
            [3u8; NONCE_BYTES],
        );

        let json = encode_signed_submit_json(&req);
        let parsed = parse_signed_submit_json(&json).expect("parse submit");
        assert_eq!(parsed, req);
        assert_eq!(
            parsed
                .verify("cta:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 1_700_000_010)
                .expect("valid sig"),
            *id.id()
        );

        // Cross-server replay must fail.
        assert!(
            parsed
                .verify("cta:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", 1_700_000_010)
                .is_err()
        );

        // Answer tampering must fail signature check.
        let mut tampered = parsed.clone();
        tampered.answers[0].value = "Tampered".to_owned();
        assert!(
            tampered
                .verify("cta:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 1_700_000_010)
                .is_err()
        );

        // Stale timestamp outside skew window must fail.
        assert!(
            parsed
                .verify(
                    "cta:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    1_700_000_000 + APP_SIGNATURE_MAX_SKEW_SECS + 5
                )
                .is_err()
        );
    }

    #[test]
    fn browser_client_fetches_form_and_submits_over_loopback_http() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let spec = ApplicationFormSpec {
            server_id: "cta:11111111111111111111111111111111".to_owned(),
            server_name: "Harbor RP".to_owned(),
            enabled: true,
            intro_text: "Tell us about your character.".to_owned(),
            cooldown_secs: 3600,
            expiry_secs: 86_400,
            fields: vec![ApplicationFormField {
                id: "concept".to_owned(),
                label: "Character Concept".to_owned(),
                field_type: FormFieldType::LongText,
                required: true,
                max_len: 500,
                options: Vec::new(),
                placeholder: "Who are you playing?".to_owned(),
                help_text: "At least two sentences.".to_owned(),
            }],
        };
        let spec_json = encode_form_spec_json(&spec);

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                spec_json.len(),
                spec_json
            );
            stream.write_all(resp.as_bytes()).expect("write resp");
        });

        let client = WhitelistBrowserClient::new(
            format!("http://{addr}"),
            Duration::from_secs(2),
        )
        .expect("client");
        let fetched = client.fetch_form().expect("fetch form");
        assert_eq!(fetched, spec);
        handle.join().expect("join server");
    }

    #[test]
    fn json_reader_rejects_deep_nesting_and_trailing_tokens() {
        let mut deeply_nested = String::from(r#"{"x":"#);
        for _ in 0..2048 {
            deeply_nested.push('[');
        }
        for _ in 0..2048 {
            deeply_nested.push(']');
        }
        deeply_nested.push('}');
        let err = parse_signed_submit_json(&deeply_nested).expect_err("deep nesting must fail");
        assert!(err.contains("depth"));

        let trailing = r#"{"server_id":"cta:11111111111111111111111111111111"} {"extra":true}"#;
        let err2 = parse_signed_submit_json(trailing).expect_err("trailing garbage must fail");
        assert!(err2.contains("trailing"));
    }
}

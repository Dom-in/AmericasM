//! Ed25519-signed `host-profiles.toml` multi-fork host catalog with compiled fallback.
//!
//! Allows AmericasM to recognize newly released PortWatch / host-runtime forks (custom exe
//! names, env prefixes, mod directories, or proxy/extra-env overrides) via a signed catalog file
//! without rebuilding `AmericasM-Setup.exe` or `americasm.asi`.
//!
//! Security guarantees:
//! - Strict Ed25519 signature verification over a domain-separated BLAKE3 transcript
//!   (`AMERICASM-HOST-PROFILES-V3\0 || len_le64 || raw_toml_bytes`) runs **before** any TOML
//!   parsing or trust decision.
//! - Any missing, oversized, malformed, wrong-key, or 1-byte-tampered catalog is rejected cleanly
//!   and falls back deterministically to the compiled [`crate::host::builtin_specs`] catalog.
//! - Unknown fork executables return `None` from catalog lookup so the caller falls back cleanly
//!   to content-based detection ([`crate::host::scan_host_program`]).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use americasm_proto::{PlayerIdentity, verify_ed25519_strict};
use thiserror::Error;

use crate::host::{HostSpec, builtin_specs, parse_profiles};

/// Signed host-fork catalog filename placed alongside the installer or in `%LOCALAPPDATA%\AmericasM`.
pub const HOST_PROFILES_FILENAME: &str = "host-profiles.toml";

/// Detached Ed25519 hex signature sidecar filename for [`HOST_PROFILES_FILENAME`].
pub const HOST_PROFILES_SIG_FILENAME: &str = "host-profiles.toml.sig";

/// Domain separator binding Ed25519 signatures strictly to `host-profiles.toml` catalogs.
pub const HOST_PROFILES_DOMAIN: &[u8] = b"AMERICASM-HOST-PROFILES-V3\0";

/// Maximum accepted `host-profiles.toml` size (`256 KiB`).
pub const MAX_HOST_PROFILES_BYTES: usize = 256 * 1024;

/// Maximum accepted signature sidecar size (`512` bytes of hex + whitespace).
pub const MAX_HOST_PROFILES_SIG_BYTES: usize = 512;

/// Errors produced when reading or verifying a signed `host-profiles.toml` catalog.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum HostProfileCatalogError {
    #[error("host-profiles catalog exceeds max size ({size} > {max} bytes)")]
    TooLarge { size: usize, max: usize },
    #[error("host-profiles catalog is not valid UTF-8")]
    InvalidUtf8,
    #[error("invalid Ed25519 signature hex encoding (expected 128 hex chars)")]
    InvalidSignatureHex,
    #[error("Ed25519 signature verification failed for host-profiles.toml")]
    SignatureInvalid,
    #[error("signed host-profiles.toml contained zero valid [[host]] entries")]
    EmptyCatalog,
    #[error("I/O error reading host-profiles catalog: {0}")]
    Io(String),
}

/// Computes the domain-separated 32-byte BLAKE3 transcript signed by Ed25519 for `toml_bytes`.
pub fn host_profiles_transcript(toml_bytes: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(HOST_PROFILES_DOMAIN);
    hasher.update(&(toml_bytes.len() as u64).to_le_bytes());
    hasher.update(toml_bytes);
    *hasher.finalize().as_bytes()
}

/// Signs `toml_bytes` with `signer`, returning the 128-char lowercase hex Ed25519 signature.
pub fn sign_host_profiles_toml(signer: &PlayerIdentity, toml_bytes: &[u8]) -> String {
    let transcript = host_profiles_transcript(toml_bytes);
    let sig = signer.sign(&transcript);
    encode_hex_64(&sig)
}

fn encode_hex_64(bytes: &[u8; 64]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(128);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn decode_hex_64(raw: &str) -> Result<[u8; 64], HostProfileCatalogError> {
    let clean = raw.trim();
    if clean.len() != 128 {
        return Err(HostProfileCatalogError::InvalidSignatureHex);
    }
    let mut out = [0u8; 64];
    let bytes = clean.as_bytes();
    for i in 0..64 {
        let hi = hex_nibble(bytes[i * 2]).ok_or(HostProfileCatalogError::InvalidSignatureHex)?;
        let lo = hex_nibble(bytes[i * 2 + 1]).ok_or(HostProfileCatalogError::InvalidSignatureHex)?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

#[inline]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Verifies the detached Ed25519 signature over `toml_bytes` against `expected_pubkey` and parses
/// the signed [`HostSpec`] entries.
pub fn verify_host_profiles_toml(
    toml_bytes: &[u8],
    sig_hex: &str,
    expected_pubkey: &[u8; 32],
) -> Result<Vec<HostSpec>, HostProfileCatalogError> {
    if toml_bytes.len() > MAX_HOST_PROFILES_BYTES {
        return Err(HostProfileCatalogError::TooLarge {
            size: toml_bytes.len(),
            max: MAX_HOST_PROFILES_BYTES,
        });
    }
    let sig = decode_hex_64(sig_hex)?;
    let transcript = host_profiles_transcript(toml_bytes);
    if !verify_ed25519_strict(expected_pubkey, &transcript, &sig) {
        return Err(HostProfileCatalogError::SignatureInvalid);
    }
    let text = std::str::from_utf8(toml_bytes).map_err(|_| HostProfileCatalogError::InvalidUtf8)?;
    let specs = parse_profiles(text);
    if specs.is_empty() {
        return Err(HostProfileCatalogError::EmptyCatalog);
    }
    Ok(specs)
}

/// Provenance of a loaded [`HostProfileCatalog`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CatalogLoadSource {
    /// Verified Ed25519-signed `host-profiles.toml` merged ahead of compiled fallback specs.
    SignedCatalog { signed_entries: usize },
    /// Signed catalog was absent or rejected; fell back cleanly to compiled [`builtin_specs`].
    CompiledFallback { reason: String },
}

/// Merged host-fork catalog combining verified signed profiles with compiled offline fallback.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostProfileCatalog {
    specs: Vec<HostSpec>,
}

fn read_bounded_regular_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("open failed: {e}"))?;
    let meta = file.metadata().map_err(|e| format!("stat failed: {e}"))?;
    if !meta.is_file() {
        return Err("not a regular file".to_owned());
    }
    let mut buf = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("read failed: {e}"))?;
    if buf.len() > max_bytes {
        return Err(format!("exceeds {max_bytes} bytes"));
    }
    Ok(buf)
}

impl HostProfileCatalog {
    /// Constructs a catalog containing only the compiled offline [`builtin_specs`].
    pub fn compiled_fallback() -> Self {
        Self {
            specs: builtin_specs(),
        }
    }

    /// Merges verified `signed_specs` ahead of compiled [`builtin_specs`], deduplicating by
    /// lowercase profile name so a signed fork update cleanly overrides an older built-in entry.
    pub fn with_signed_override(signed_specs: Vec<HostSpec>) -> Self {
        let mut merged = signed_specs;
        for builtin in builtin_specs() {
            let shadowed = merged
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(&builtin.name));
            if !shadowed {
                merged.push(builtin);
            }
        }
        Self { specs: merged }
    }

    /// Attempts to load and strictly verify `<dir>/host-profiles.toml` +
    /// `<dir>/host-profiles.toml.sig` against `expected_pubkey`.
    ///
    /// On any missing file, I/O error, tampered signature, or invalid catalog, cleanly falls back
    /// to [`Self::compiled_fallback`] and reports the exact fallback reason.
    pub fn load_verified_or_fallback(
        dir: &Path,
        expected_pubkey: &[u8; 32],
    ) -> (Self, CatalogLoadSource) {
        let toml_path = dir.join(HOST_PROFILES_FILENAME);
        let sig_path = dir.join(HOST_PROFILES_SIG_FILENAME);

        let toml_bytes = match read_bounded_regular_file(&toml_path, MAX_HOST_PROFILES_BYTES) {
            Ok(b) => b,
            Err(reason) => {
                return (
                    Self::compiled_fallback(),
                    CatalogLoadSource::CompiledFallback {
                        reason: format!("host-profiles.toml {reason}"),
                    },
                );
            }
        };
        let sig_bytes = match read_bounded_regular_file(&sig_path, MAX_HOST_PROFILES_SIG_BYTES) {
            Ok(b) => b,
            Err(reason) => {
                return (
                    Self::compiled_fallback(),
                    CatalogLoadSource::CompiledFallback {
                        reason: format!("host-profiles.toml.sig {reason}"),
                    },
                );
            }
        };
        let sig_text = match String::from_utf8(sig_bytes) {
            Ok(s) => s,
            Err(_) => {
                return (
                    Self::compiled_fallback(),
                    CatalogLoadSource::CompiledFallback {
                        reason: "host-profiles.toml.sig is not valid UTF-8".to_owned(),
                    },
                );
            }
        };

        match verify_host_profiles_toml(&toml_bytes, &sig_text, expected_pubkey) {
            Ok(signed) => {
                let count = signed.len();
                (
                    Self::with_signed_override(signed),
                    CatalogLoadSource::SignedCatalog {
                        signed_entries: count,
                    },
                )
            }
            Err(err) => (
                Self::compiled_fallback(),
                CatalogLoadSource::CompiledFallback {
                    reason: err.to_string(),
                },
            ),
        }
    }

    /// Returns all active [`HostSpec`] entries (signed overrides first, then compiled fallback).
    pub fn specs(&self) -> &[HostSpec] {
        &self.specs
    }

    /// Looks up the highest-priority [`HostSpec`] matching `exe_name` (case-insensitive).
    ///
    /// Returns `None` for an unknown fork so the caller can fall back to content scanning.
    pub fn resolve_for_exe(&self, exe_name: &str) -> Option<&HostSpec> {
        let needle = exe_name.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return None;
        }
        self.specs
            .iter()
            .find(|spec| spec.exe_names.iter().any(|e| e == &needle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_catalog_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "am_host_profiles_{label}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn valid_signed_catalog_verifies_and_supports_new_fork_zero_rebuild() {
        let dir = temp_catalog_dir("valid");
        let signer = PlayerIdentity::generate().expect("generate test key");
        let pubkey = signer.verifying_key_bytes();

        let toml = r#"
[[host]]
name = "portwatch-nova"
exe = "nova-host.exe"
env_prefix = "NOVA"
mods_dir = "{exe_dir}\\plugins"
mod_file = "americasm.asi"
extra_env = ["NOVA_MOUSE_RAW_THREAD=0"]
"#;
        let sig_hex = sign_host_profiles_toml(&signer, toml.as_bytes());
        fs::write(dir.join(HOST_PROFILES_FILENAME), toml).unwrap();
        fs::write(dir.join(HOST_PROFILES_SIG_FILENAME), &sig_hex).unwrap();

        let (catalog, source) = HostProfileCatalog::load_verified_or_fallback(&dir, &pubkey);
        assert_eq!(source, CatalogLoadSource::SignedCatalog { signed_entries: 1 });

        let nova = catalog
            .resolve_for_exe("NOVA-HOST.EXE")
            .expect("signed fork must resolve case-insensitively");
        assert_eq!(nova.name, "portwatch-nova");
        assert_eq!(nova.env_prefix, "NOVA");
        assert_eq!(nova.mods_dirs, vec![r"{exe_dir}\plugins"]);
        assert!(nova.isolation_known);

        // Compiled built-ins remain available alongside signed additions.
        assert!(catalog.resolve_for_exe("larp.exe").is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_catalog_and_wrong_key_are_rejected_with_compiled_fallback() {
        let dir = temp_catalog_dir("tampered");
        let trusted_signer = PlayerIdentity::generate().expect("generate trusted key");
        let attacker_signer = PlayerIdentity::generate().expect("generate attacker key");
        let trusted_pub = trusted_signer.verifying_key_bytes();

        let toml = r#"
[[host]]
name = "fork-x"
exe = "forkx.exe"
env_prefix = "FORKX"
"#;
        let valid_sig = sign_host_profiles_toml(&trusted_signer, toml.as_bytes());

        // 1. Tamper 1 byte in TOML -> strict Ed25519 rejection + clean compiled fallback!
        let tampered_toml = toml.replace("FORKX", "EVILX");
        assert_eq!(
            verify_host_profiles_toml(tampered_toml.as_bytes(), &valid_sig, &trusted_pub),
            Err(HostProfileCatalogError::SignatureInvalid)
        );
        fs::write(dir.join(HOST_PROFILES_FILENAME), &tampered_toml).unwrap();
        fs::write(dir.join(HOST_PROFILES_SIG_FILENAME), &valid_sig).unwrap();

        let (catalog, source) = HostProfileCatalog::load_verified_or_fallback(&dir, &trusted_pub);
        assert!(matches!(source, CatalogLoadSource::CompiledFallback { .. }));
        assert!(
            catalog.resolve_for_exe("forkx.exe").is_none(),
            "tampered fork entry must never enter active catalog"
        );
        assert!(
            catalog.resolve_for_exe("larp.exe").is_some(),
            "compiled fallback must stay functional"
        );

        // 2. Signed by wrong/untrusted Ed25519 key -> rejected!
        let wrong_key_sig = sign_host_profiles_toml(&attacker_signer, toml.as_bytes());
        assert_eq!(
            verify_host_profiles_toml(toml.as_bytes(), &wrong_key_sig, &trusted_pub),
            Err(HostProfileCatalogError::SignatureInvalid)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_fork_falls_back_cleanly_to_none_for_content_detection() {
        let dir = temp_catalog_dir("unknown");
        let signer = PlayerIdentity::generate().expect("generate test key");
        let pubkey = signer.verifying_key_bytes();

        // Missing catalog -> compiled fallback.
        let (catalog, source) = HostProfileCatalog::load_verified_or_fallback(&dir, &pubkey);
        assert!(matches!(source, CatalogLoadSource::CompiledFallback { .. }));
        assert!(catalog.resolve_for_exe("larp.exe").is_some());
        assert!(
            catalog.resolve_for_exe("brand_new_unlisted_fork.exe").is_none(),
            "unknown fork must return None so content scanner takes over cleanly"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}

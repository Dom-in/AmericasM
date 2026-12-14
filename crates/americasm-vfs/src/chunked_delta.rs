//! `L4b` `1 MiB` BLAKE3 Chunked Delta Sync for large streamable packs (`>= 4 MiB`).
//!
//! When a server updates a single texture or model inside a `64 MiB` `.ttpf` / asset pack,
//! full-file re-downloads waste bandwidth and delay joins. This module splits packs `>= 4 MiB`
//! into deterministic `1 MiB` BLAKE3 chunks, computes exact chunk-level diffs (supporting both
//! positional and content-addressed chunk reuse), and reconstructs updated packs atomically via
//! `.tmp` + full-file BLAKE3 verification before swapping into place.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::VfsError;
use crate::cache::is_symlink_or_reparse_point;

/// Fixed chunk size (`1 MiB`) used by the `L4b` chunked delta sync protocol.
pub const DELTA_CHUNK_SIZE_BYTES: usize = 1024 * 1024;

/// Minimum pack size (`4 MiB`) above which chunked delta sync is engaged.
pub const DELTA_MIN_FILE_SIZE_BYTES: u64 = 4 * 1024 * 1024;

/// Hard upper bound on chunks in an untrusted server delta manifest (`4096 × 1 MiB = 4 GiB`).
pub const MAX_DELTA_CHUNKS: usize = 4096;

/// Hard upper bound on total reconstructed pack size (`4 GiB`).
pub const MAX_DELTA_TOTAL_SIZE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

static DELTA_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Returns `true` when `file_size` qualifies for `1 MiB` chunked delta sync (`>= 4 MiB`).
#[inline]
pub const fn should_use_chunked_delta(file_size: u64) -> bool {
    file_size >= DELTA_MIN_FILE_SIZE_BYTES
}

/// One `1 MiB` (or trailing partial) chunk descriptor inside a [`ChunkedPackManifest`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkEntry {
    pub index: u32,
    pub offset: u64,
    pub len: u32,
    pub blake3_hex: String,
}

/// Deterministic `1 MiB` BLAKE3 chunk index for a streamable asset pack.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkedPackManifest {
    pub pack_name: String,
    pub total_size: u64,
    pub full_blake3_hex: String,
    pub chunk_size: u32,
    pub chunks: Vec<ChunkEntry>,
}

/// Delta download plan produced by [`plan_chunked_delta`].
#[derive(Clone, Debug, PartialEq)]
pub struct DeltaDiffPlan {
    pub target_full_blake3: String,
    pub target_total_size: u64,
    /// Target chunk indices that can be copied locally without network transfer.
    pub reused_chunks: Vec<u32>,
    /// Target chunks that must be fetched from the server.
    pub missing_chunks: Vec<ChunkEntry>,
    /// Exact bytes that must be transferred over the network.
    pub transfer_bytes: u64,
    /// Fraction of `target_total_size` transferred (`0.0..=1.0`).
    pub transfer_ratio: f64,
}

/// One fetched chunk payload supplied to [`apply_chunked_delta_atomic`].
#[derive(Clone, Debug)]
pub struct DeltaChunkPayload {
    pub index: u32,
    pub bytes: Vec<u8>,
}

/// Builds a deterministic `1 MiB` BLAKE3 chunk manifest by streaming `path` in one pass.
pub fn build_chunk_manifest(
    pack_name: impl Into<String>,
    path: &Path,
) -> Result<ChunkedPackManifest, VfsError> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || is_symlink_or_reparse_point(&meta) {
        return Err(VfsError::UnsafePath(path.display().to_string()));
    }
    let mut file = File::open(path)?;
    build_chunk_manifest_with_size(pack_name, &mut file, DELTA_CHUNK_SIZE_BYTES)
}

/// Streaming manifest builder with configurable chunk size (useful for fast unit tests).
pub fn build_chunk_manifest_with_size<R: Read>(
    pack_name: impl Into<String>,
    reader: &mut R,
    chunk_size: usize,
) -> Result<ChunkedPackManifest, VfsError> {
    let chunk_size = chunk_size.max(1);
    let mut full_hasher = blake3::Hasher::new();
    let mut chunks = Vec::new();
    let mut buf = vec![0u8; chunk_size];
    let mut offset = 0u64;
    let mut index = 0u32;

    loop {
        let filled = read_full_or_eof(reader, &mut buf)?;
        if filled == 0 {
            break;
        }
        let slice = &buf[..filled];
        full_hasher.update(slice);
        let chunk_hash = blake3::hash(slice).to_hex().to_string();
        chunks.push(ChunkEntry {
            index,
            offset,
            len: filled as u32,
            blake3_hex: chunk_hash,
        });
        offset = offset.saturating_add(filled as u64);
        index = index.saturating_add(1);
    }

    Ok(ChunkedPackManifest {
        pack_name: pack_name.into(),
        total_size: offset,
        full_blake3_hex: full_hasher.finalize().to_hex().to_string(),
        chunk_size: chunk_size as u32,
        chunks,
    })
}

fn read_full_or_eof<R: Read>(reader: &mut R, dst: &mut [u8]) -> Result<usize, VfsError> {
    let mut total = 0usize;
    while total < dst.len() {
        let n = reader.read(&mut dst[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

/// Computes the minimal chunk delta between an optional local pack manifest and the target
/// server manifest. Matches local chunks by BLAKE3 digest (supporting shifted or in-place reuse).
pub fn plan_chunked_delta(
    local_manifest: Option<&ChunkedPackManifest>,
    target_manifest: &ChunkedPackManifest,
) -> DeltaDiffPlan {
    let local_hashes: HashMap<&str, &ChunkEntry> = local_manifest
        .map(|m| {
            m.chunks
                .iter()
                .map(|c| (c.blake3_hex.as_str(), c))
                .collect()
        })
        .unwrap_or_default();

    let mut reused_chunks = Vec::new();
    let mut missing_chunks = Vec::new();
    let mut transfer_bytes = 0u64;

    for target_chunk in &target_manifest.chunks {
        if local_hashes.contains_key(target_chunk.blake3_hex.as_str()) {
            reused_chunks.push(target_chunk.index);
        } else {
            transfer_bytes = transfer_bytes.saturating_add(u64::from(target_chunk.len));
            missing_chunks.push(target_chunk.clone());
        }
    }

    let transfer_ratio = if target_manifest.total_size == 0 {
        0.0
    } else {
        (transfer_bytes as f64) / (target_manifest.total_size as f64)
    };

    DeltaDiffPlan {
        target_full_blake3: target_manifest.full_blake3_hex.clone(),
        target_total_size: target_manifest.total_size,
        reused_chunks,
        missing_chunks,
        transfer_bytes,
        transfer_ratio,
    }
}

/// Reconstructs `target_manifest` atomically into `dest_path` using reused chunks from
/// `local_base_path` plus newly fetched `fetched_chunks`, verifying every chunk's BLAKE3 AND the
/// final full-file BLAKE3 before atomically swapping the `.tmp` file into `dest_path`.
///
/// On any hash mismatch, truncation, or tamper, deletes the temporary file immediately and leaves
/// `dest_path` completely untouched.
pub fn apply_chunked_delta_atomic(
    local_base_path: Option<&Path>,
    local_manifest: Option<&ChunkedPackManifest>,
    target_manifest: &ChunkedPackManifest,
    fetched_chunks: &[DeltaChunkPayload],
    dest_path: &Path,
) -> Result<u64, VfsError> {
    // Strictly bound untrusted manifest fields BEFORE creating files or allocating scratch buffers.
    let manifest_chunk_size = target_manifest.chunk_size as usize;
    if manifest_chunk_size == 0 || manifest_chunk_size > DELTA_CHUNK_SIZE_BYTES {
        return Err(VfsError::IntegrityMismatch {
            expected: format!("chunk_size in 1..={DELTA_CHUNK_SIZE_BYTES}"),
            actual: format!("chunk_size {manifest_chunk_size}"),
        });
    }
    if target_manifest.chunks.len() > MAX_DELTA_CHUNKS {
        return Err(VfsError::IntegrityMismatch {
            expected: format!("chunks <= {MAX_DELTA_CHUNKS}"),
            actual: format!("chunks {}", target_manifest.chunks.len()),
        });
    }
    if target_manifest.total_size > MAX_DELTA_TOTAL_SIZE_BYTES {
        return Err(VfsError::ExceedsBudget {
            size: target_manifest.total_size,
            budget: MAX_DELTA_TOTAL_SIZE_BYTES,
        });
    }
    let mut declared_sum: u64 = 0;
    for c in &target_manifest.chunks {
        let len = c.len as usize;
        if len == 0 || len > manifest_chunk_size {
            return Err(VfsError::IntegrityMismatch {
                expected: format!("chunk {} len in 1..={manifest_chunk_size}", c.index),
                actual: format!("len {len}"),
            });
        }
        declared_sum = declared_sum.saturating_add(u64::from(c.len));
    }
    if declared_sum != target_manifest.total_size {
        return Err(VfsError::IntegrityMismatch {
            expected: format!("total_size {}", target_manifest.total_size),
            actual: format!("sum_of_chunks {declared_sum}"),
        });
    }

    if let Ok(meta) = fs::symlink_metadata(dest_path)
        && is_symlink_or_reparse_point(&meta)
    {
        return Err(VfsError::UnsafePath(dest_path.display().to_string()));
    }
    let Some(parent) = dest_path.parent() else {
        return Err(VfsError::UnsafePath(dest_path.display().to_string()));
    };
    if let Ok(meta) = fs::symlink_metadata(parent)
        && is_symlink_or_reparse_point(&meta)
    {
        return Err(VfsError::UnsafePath(parent.display().to_string()));
    }
    fs::create_dir_all(parent)?;

    let mut base_file = match local_base_path {
        Some(p) => {
            let meta = fs::symlink_metadata(p)?;
            if !meta.is_file() || is_symlink_or_reparse_point(&meta) {
                return Err(VfsError::UnsafePath(p.display().to_string()));
            }
            Some(File::open(p)?)
        }
        None => None,
    };

    let local_by_hash: HashMap<&str, &ChunkEntry> = local_manifest
        .map(|m| {
            m.chunks
                .iter()
                .map(|c| (c.blake3_hex.as_str(), c))
                .collect()
        })
        .unwrap_or_default();
    let fetched_by_index: HashMap<u32, &[u8]> = fetched_chunks
        .iter()
        .map(|c| (c.index, c.bytes.as_slice()))
        .collect();

    let seq = DELTA_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.delta.tmp.{}.{seq}",
        dest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("pack"),
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);

    let write_res: Result<u64, VfsError> = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        let mut full_hasher = blake3::Hasher::new();
        let mut written = 0u64;
        let mut scratch = Vec::new();

        for target_chunk in &target_manifest.chunks {
            let want_len = target_chunk.len as usize;
            let chunk_bytes: &[u8] = if let Some(&fetched) = fetched_by_index.get(&target_chunk.index)
            {
                if fetched.len() != want_len {
                    return Err(VfsError::IntegrityMismatch {
                        expected: format!("chunk {} len {want_len}", target_chunk.index),
                        actual: format!("len {}", fetched.len()),
                    });
                }
                let actual = blake3::hash(fetched).to_hex().to_string();
                if actual != target_chunk.blake3_hex {
                    return Err(VfsError::IntegrityMismatch {
                        expected: target_chunk.blake3_hex.clone(),
                        actual,
                    });
                }
                fetched
            } else if let (Some(base), Some(local_entry)) =
                (base_file.as_mut(), local_by_hash.get(target_chunk.blake3_hex.as_str()))
            {
                if local_entry.len != target_chunk.len {
                    return Err(VfsError::IntegrityMismatch {
                        expected: format!("local chunk len {want_len}"),
                        actual: format!("len {}", local_entry.len),
                    });
                }
                scratch.resize(want_len, 0);
                base.seek(SeekFrom::Start(local_entry.offset))?;
                let got = read_full_or_eof(base, &mut scratch)?;
                if got != want_len {
                    return Err(VfsError::IntegrityMismatch {
                        expected: format!("local chunk {} len {want_len}", local_entry.index),
                        actual: format!("eof at {got}"),
                    });
                }
                let actual = blake3::hash(&scratch).to_hex().to_string();
                if actual != target_chunk.blake3_hex {
                    return Err(VfsError::IntegrityMismatch {
                        expected: target_chunk.blake3_hex.clone(),
                        actual,
                    });
                }
                &scratch
            } else {
                return Err(VfsError::CacheMiss(target_chunk.blake3_hex.clone()));
            };

            out.write_all(chunk_bytes)?;
            full_hasher.update(chunk_bytes);
            written = written.saturating_add(chunk_bytes.len() as u64);
        }

        out.flush()?;
        if written != target_manifest.total_size {
            return Err(VfsError::IntegrityMismatch {
                expected: format!("total_size {}", target_manifest.total_size),
                actual: format!("total_size {written}"),
            });
        }
        let actual_full = full_hasher.finalize().to_hex().to_string();
        if actual_full != target_manifest.full_blake3_hex {
            return Err(VfsError::IntegrityMismatch {
                expected: target_manifest.full_blake3_hex.clone(),
                actual: actual_full,
            });
        }
        Ok(written)
    })();

    // Release handle on local_base_path if dest_path == local_base_path on Windows.
    drop(base_file);

    match write_res {
        Ok(written) => {
            // Atomic replace-existing rename (uses `SetFileInformationByHandle(ReplaceIfExists)` /
            // `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` on Windows) so a failed swap never destroys
            // an existing valid asset at `dest_path`.
            if let Err(err) = fs::rename(&tmp_path, dest_path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(VfsError::Io(err));
            }
            Ok(written)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_delta_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "am_chunked_delta_{label}_{}_{}",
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
    fn one_chunk_texture_edit_in_64mib_ttpf_transfers_under_2_percent_and_reconstructs_exact() {
        assert!(!should_use_chunked_delta(3 * 1024 * 1024));
        assert!(should_use_chunked_delta(4 * 1024 * 1024));

        let dir = temp_delta_dir("64mib");
        let base_path = dir.join("vehicles_v1.ttpf");
        let target_path = dir.join("vehicles_v2.ttpf");
        let output_path = dir.join("vehicles_reconstructed.ttpf");

        // Write a 64 MiB synthetic `.ttpf` base pack (64 x 1 MiB distinct chunks).
        let mut base_file = File::create(&base_path).unwrap();
        let mut target_file = File::create(&target_path).unwrap();
        let mut chunk_buf = vec![0u8; DELTA_CHUNK_SIZE_BYTES];
        let mut edited_chunk_bytes = Vec::new();
        for c in 0..64u8 {
            chunk_buf.fill(c.wrapping_mul(3).wrapping_add(1));
            chunk_buf[0] = c;
            base_file.write_all(&chunk_buf).unwrap();
            if c == 37 {
                // Simulate editing 4 KiB texture inside chunk #37 only!
                for b in &mut chunk_buf[4096..8192] {
                    *b ^= 0x5A;
                }
                edited_chunk_bytes = chunk_buf.clone();
            }
            target_file.write_all(&chunk_buf).unwrap();
        }
        drop(base_file);
        drop(target_file);

        let local_m = build_chunk_manifest("vehicles.ttpf", &base_path).expect("local manifest");
        let target_m = build_chunk_manifest("vehicles.ttpf", &target_path).expect("target manifest");
        assert_eq!(local_m.chunks.len(), 64);
        assert_eq!(target_m.total_size, 64 * 1024 * 1024);

        let plan = plan_chunked_delta(Some(&local_m), &target_m);
        assert_eq!(plan.reused_chunks.len(), 63);
        assert_eq!(plan.missing_chunks.len(), 1);
        assert_eq!(plan.missing_chunks[0].index, 37);
        assert_eq!(plan.transfer_bytes, DELTA_CHUNK_SIZE_BYTES as u64);
        assert!(
            plan.transfer_ratio < 0.02,
            "1-chunk edit in 64 MiB pack must transfer < 2% (got {:.4}%)",
            plan.transfer_ratio * 100.0
        );

        let written = apply_chunked_delta_atomic(
            Some(&base_path),
            Some(&local_m),
            &target_m,
            &[DeltaChunkPayload {
                index: 37,
                bytes: edited_chunk_bytes,
            }],
            &output_path,
        )
        .expect("reconstruct 64 MiB pack atomically");
        assert_eq!(written, target_m.total_size);

        let verified = build_chunk_manifest("vehicles.ttpf", &output_path).unwrap();
        assert_eq!(verified.full_blake3_hex, target_m.full_blake3_hex);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_delta_chunk_or_bad_full_hash_fails_closed_without_leaving_tmp() {
        let dir = temp_delta_dir("tamper");
        let base_path = dir.join("base.ttpf");
        let dest_path = dir.join("dest.ttpf");

        let chunk_sz = 4096usize;
        let base_bytes: Vec<u8> = (0..(chunk_sz * 4)).map(|i| (i % 251) as u8).collect();
        fs::write(&base_path, &base_bytes).unwrap();
        let mut target_bytes = base_bytes.clone();
        target_bytes[chunk_sz + 12] ^= 0xFF;

        let local_m = build_chunk_manifest_with_size("p.ttpf", &mut base_bytes.as_slice(), chunk_sz)
            .unwrap();
        let target_m =
            build_chunk_manifest_with_size("p.ttpf", &mut target_bytes.as_slice(), chunk_sz)
                .unwrap();

        // Corrupt 1 byte in fetched chunk #1 -> IntegrityMismatch!
        let mut tampered_chunk = target_bytes[chunk_sz..chunk_sz * 2].to_vec();
        tampered_chunk[0] ^= 0x01;
        let err = apply_chunked_delta_atomic(
            Some(&base_path),
            Some(&local_m),
            &target_m,
            &[DeltaChunkPayload {
                index: 1,
                bytes: tampered_chunk,
            }],
            &dest_path,
        );
        assert!(matches!(err, Err(VfsError::IntegrityMismatch { .. })));
        assert!(!dest_path.exists());

        // Zero `.tmp` leftovers in directory.
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            assert!(
                !entry.file_name().to_string_lossy().contains(".tmp"),
                "leaked delta tmp file"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malicious_unbounded_chunk_manifest_is_rejected_without_oom_and_atomic_replace_preserves_existing() {
        let dir = temp_delta_dir("bounds_and_atomic");
        let dest = dir.join("existing.ttpf");
        fs::write(&dest, b"existing-valid-asset").unwrap();

        // 1. Malicious 4 GiB chunk length (`u32::MAX`) rejected BEFORE allocating scratch buffer!
        let evil_chunk = ChunkedPackManifest {
            pack_name: "evil.ttpf".to_owned(),
            total_size: u64::from(u32::MAX),
            full_blake3_hex: "0".repeat(64),
            chunk_size: DELTA_CHUNK_SIZE_BYTES as u32,
            chunks: vec![ChunkEntry {
                index: 0,
                offset: 0,
                len: u32::MAX,
                blake3_hex: "0".repeat(64),
            }],
        };
        assert!(matches!(
            apply_chunked_delta_atomic(None, None, &evil_chunk, &[], &dest),
            Err(VfsError::IntegrityMismatch { .. })
        ));
        assert_eq!(fs::read(&dest).unwrap(), b"existing-valid-asset");

        // 2. Oversized `chunk_size` > `DELTA_CHUNK_SIZE_BYTES` rejected cleanly.
        let evil_cs = ChunkedPackManifest {
            pack_name: "evil2.ttpf".to_owned(),
            total_size: 16,
            full_blake3_hex: "0".repeat(64),
            chunk_size: (DELTA_CHUNK_SIZE_BYTES as u32) + 1,
            chunks: vec![],
        };
        assert!(matches!(
            apply_chunked_delta_atomic(None, None, &evil_cs, &[], &dest),
            Err(VfsError::IntegrityMismatch { .. })
        ));

        // 3. Atomic replace overwrites an existing valid file cleanly without pre-unlinking.
        let new_bytes = vec![0x42u8; 4096];
        let target_m =
            build_chunk_manifest_with_size("ok.ttpf", &mut new_bytes.as_slice(), 4096).unwrap();
        let written = apply_chunked_delta_atomic(
            None,
            None,
            &target_m,
            &[DeltaChunkPayload {
                index: 0,
                bytes: new_bytes.clone(),
            }],
            &dest,
        )
        .expect("atomic replace over existing file must succeed");
        assert_eq!(written, 4096);
        assert_eq!(fs::read(&dest).unwrap(), new_bytes);

        let _ = fs::remove_dir_all(&dir);
    }
}

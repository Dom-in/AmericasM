//! Cross-server BLAKE3-deduplicated LRU asset cache (`<data-mp>/resource-cache/`).
//!
//! Enforces two orthogonal storage bounds to eliminate single-server cache-thrashing DoS:
//! 1. **Per-server logical quota** (default [`DEFAULT_PER_SERVER_QUOTA_BYTES`] = **4 GiB**):
//!    when a single server pushes past its quota, **only that server's** least-recently-used
//!    entries are evicted — other servers' cached assets are never touched.
//! 2. **Global physical disk budget** (default [`DEFAULT_GLOBAL_CACHE_BUDGET_BYTES`] = **20 GiB**):
//!    identical assets shared across servers are deduplicated to a single physical BLAKE3 blob on
//!    disk and evicted globally by least-recently-used timestamp when total disk usage exceeds the
//!    global cap.
//!
//! Every `server_id`, `virtual_path`, and `expected_blake3` is strictly validated against path
//! traversal, drive letters, symlinks/NTFS reparse points, and forbidden shader/executable types.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::VfsError;
use crate::asset_validator::validate_asset_path;
use crate::cache::is_symlink_or_reparse_point;

/// Default per-server quota (**4 GiB**) preventing any single server from thrashing other
/// servers' cached content.
pub const DEFAULT_PER_SERVER_QUOTA_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Default global cross-server disk budget (**20 GiB**) across all deduplicated blobs.
pub const DEFAULT_GLOBAL_CACHE_BUDGET_BYTES: u64 = 20 * 1024 * 1024 * 1024;

/// Subdirectory under `<data-mp>` holding the cross-server BLAKE3 resource cache.
pub const RESOURCE_CACHE_SUBDIR: &str = "resource-cache";

/// Subdirectory inside `resource-cache/` holding 2-hex-char sharded immutable BLAKE3 blobs.
pub const CROSS_SERVER_BLOBS_SUBDIR: &str = "blobs";

/// Atomic index file recording cross-server blob references and LRU order.
pub const CROSS_SERVER_INDEX_FILENAME: &str = "lru-index-v3.tsv";

/// Hard upper bound (`16 MiB`) on persisted `lru-index-v3.tsv` loaded at startup.
pub const MAX_CROSS_SERVER_INDEX_BYTES: u64 = 16 * 1024 * 1024;

/// Fixed streaming read buffer (`64 KiB`) used to BLAKE3-verify cached blobs without loading
/// multi-gigabyte packs into RAM.
const STREAM_VERIFY_BUF_BYTES: usize = 64 * 1024;

static CROSS_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Configuration budgets for [`CrossServerLruCache`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct CrossServerCacheConfig {
    pub per_server_quota_bytes: u64,
    pub global_budget_bytes: u64,
}

impl Default for CrossServerCacheConfig {
    fn default() -> Self {
        Self {
            per_server_quota_bytes: DEFAULT_PER_SERVER_QUOTA_BYTES,
            global_budget_bytes: DEFAULT_GLOBAL_CACHE_BUDGET_BYTES,
        }
    }
}

/// Live telemetry counters for [`CrossServerLruCache`].
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct CrossServerCacheStats {
    pub total_disk_bytes: u64,
    pub unique_blob_count: usize,
    pub server_count: usize,
    pub dedup_hits: u64,
    pub per_server_evictions: u64,
    pub global_evictions: u64,
}

#[derive(Clone, Debug)]
struct PhysicalBlob {
    disk_path: PathBuf,
    size_bytes: u64,
    last_access_seq: u64,
    /// Set of `(server_id, virtual_path)` bindings referencing this physical blob.
    refs: BTreeSet<(String, String)>,
}

#[derive(Clone, Debug)]
struct ServerAssetRef {
    blake3: String,
    size_bytes: u64,
    last_access_seq: u64,
}

#[derive(Clone, Debug, Default)]
struct ServerBucket {
    accounted_bytes: u64,
    /// Normalized `virtual_path` -> asset reference.
    assets: BTreeMap<String, ServerAssetRef>,
}

/// Cross-server BLAKE3-deduplicated LRU asset cache with per-server quotas and global disk cap.
pub struct CrossServerLruCache {
    cache_root: PathBuf,
    blobs_root: PathBuf,
    config: CrossServerCacheConfig,
    next_seq: u64,
    total_disk_bytes: u64,
    blobs: BTreeMap<String, PhysicalBlob>,
    servers: BTreeMap<String, ServerBucket>,
    dedup_hits: u64,
    per_server_evictions: u64,
    global_evictions: u64,
}

impl CrossServerLruCache {
    /// Opens or initializes `<cache_root>` with the given per-server and global byte budgets.
    pub fn open(
        cache_root: impl Into<PathBuf>,
        config: CrossServerCacheConfig,
    ) -> Result<Self, VfsError> {
        let root = cache_root.into();
        if let Ok(meta) = fs::symlink_metadata(&root)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(root.display().to_string()));
        }
        let blobs_dir = root.join(CROSS_SERVER_BLOBS_SUBDIR);
        if let Ok(meta) = fs::symlink_metadata(&blobs_dir)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(blobs_dir.display().to_string()));
        }
        fs::create_dir_all(&blobs_dir)?;
        let canon_root = fs::canonicalize(&root)?;
        let canon_blobs = fs::canonicalize(&blobs_dir)?;
        if !canon_blobs.starts_with(&canon_root) {
            return Err(VfsError::UnsafePath(blobs_dir.display().to_string()));
        }
        let mut cache = Self {
            cache_root: canon_root,
            blobs_root: canon_blobs,
            config,
            next_seq: 1,
            total_disk_bytes: 0,
            blobs: BTreeMap::new(),
            servers: BTreeMap::new(),
            dedup_hits: 0,
            per_server_evictions: 0,
            global_evictions: 0,
        };
        cache.load_index_if_present()?;
        Ok(cache)
    }

    /// Opens `<data_mp>/resource-cache/` using the default 4 GiB per-server / 20 GiB global caps.
    pub fn open_default(data_mp: &Path) -> Result<Self, VfsError> {
        Self::open(
            data_mp.join(RESOURCE_CACHE_SUBDIR),
            CrossServerCacheConfig::default(),
        )
    }

    pub fn cache_root(&self) -> &Path {
        &self.cache_root
    }

    pub fn config(&self) -> CrossServerCacheConfig {
        self.config
    }

    pub fn stats(&self) -> CrossServerCacheStats {
        CrossServerCacheStats {
            total_disk_bytes: self.total_disk_bytes,
            unique_blob_count: self.blobs.len(),
            server_count: self.servers.len(),
            dedup_hits: self.dedup_hits,
            per_server_evictions: self.per_server_evictions,
            global_evictions: self.global_evictions,
        }
    }

    /// Accounted logical bytes currently held by `server_id` (bounded by `per_server_quota_bytes`).
    pub fn server_bytes(&self, server_id: &str) -> u64 {
        self.servers
            .get(server_id)
            .map_or(0, |b| b.accounted_bytes)
    }

    /// Number of cached asset entries currently held by `server_id`.
    pub fn server_asset_count(&self, server_id: &str) -> usize {
        self.servers.get(server_id).map_or(0, |b| b.assets.len())
    }

    /// Stores a BLAKE3-verified asset for `(server_id, virtual_path)`.
    ///
    /// - Deduplicates identical BLAKE3 blobs across servers (zero extra disk bytes on match).
    /// - Enforces `per_server_quota_bytes` by evicting **only** `server_id`'s oldest entries.
    /// - Enforces `global_budget_bytes` by evicting the globally oldest blobs across all servers.
    /// - Returns `(disk_path, was_dedup_hit)`.
    pub fn put_verified(
        &mut self,
        server_id: &str,
        virtual_path: &str,
        expected_blake3: &str,
        bytes: &[u8],
    ) -> Result<(PathBuf, bool), VfsError> {
        validate_server_id(server_id)?;
        let norm_vpath = validate_virtual_asset_path(virtual_path)?;
        validate_blake3_hex(expected_blake3)?;

        let size = bytes.len() as u64;
        if size > self.config.per_server_quota_bytes {
            return Err(VfsError::ExceedsBudget {
                size,
                budget: self.config.per_server_quota_bytes,
            });
        }
        if size > self.config.global_budget_bytes {
            return Err(VfsError::ExceedsBudget {
                size,
                budget: self.config.global_budget_bytes,
            });
        }

        let actual = blake3::hash(bytes).to_hex().to_string();
        if actual != expected_blake3 {
            return Err(VfsError::IntegrityMismatch {
                expected: expected_blake3.to_owned(),
                actual,
            });
        }

        // Remove any prior binding for `(server_id, norm_vpath)` first so updates account cleanly.
        self.remove_server_asset_internal(server_id, &norm_vpath);

        // Enforce this server's isolated quota before adding the new logical reference.
        self.evict_server_to_fit(server_id, size);

        // Check if the physical blob already exists and is intact on disk (cross-server dedup!).
        let mut dedup_hit = false;
        let disk_path = if let Some(existing) = self.blobs.get(expected_blake3) {
            let intact = verify_blob_intact(&existing.disk_path, expected_blake3);
            if intact {
                dedup_hit = true;
                existing.disk_path.clone()
            } else {
                // Corrupted/missing physical file: clean up stale metadata and rewrite below.
                self.purge_physical_blob(expected_blake3);
                self.evict_global_to_fit(size);
                self.write_blob_atomic(expected_blake3, bytes)?
            }
        } else {
            self.evict_global_to_fit(size);
            self.write_blob_atomic(expected_blake3, bytes)?
        };

        let seq = self.alloc_seq();
        if dedup_hit {
            self.dedup_hits = self.dedup_hits.saturating_add(1);
            if let Some(blob) = self.blobs.get_mut(expected_blake3) {
                blob.last_access_seq = seq;
                blob.refs.insert((server_id.to_owned(), norm_vpath.clone()));
            }
        } else {
            let mut refs = BTreeSet::new();
            refs.insert((server_id.to_owned(), norm_vpath.clone()));
            self.blobs.insert(
                expected_blake3.to_owned(),
                PhysicalBlob {
                    disk_path: disk_path.clone(),
                    size_bytes: size,
                    last_access_seq: seq,
                    refs,
                },
            );
            self.total_disk_bytes = self.total_disk_bytes.saturating_add(size);
        }

        let bucket = self.servers.entry(server_id.to_owned()).or_default();
        bucket.accounted_bytes = bucket.accounted_bytes.saturating_add(size);
        bucket.assets.insert(
            norm_vpath,
            ServerAssetRef {
                blake3: expected_blake3.to_owned(),
                size_bytes: size,
                last_access_seq: seq,
            },
        );

        Ok((disk_path, dedup_hit))
    }

    /// Looks up `(server_id, virtual_path)` and touches both its per-server and global LRU order.
    pub fn get(&mut self, server_id: &str, virtual_path: &str) -> Result<PathBuf, VfsError> {
        validate_server_id(server_id)?;
        let norm_vpath = validate_virtual_asset_path(virtual_path)?;
        let hash = {
            let Some(bucket) = self.servers.get(server_id) else {
                return Err(VfsError::NotMounted(norm_vpath));
            };
            let Some(entry) = bucket.assets.get(&norm_vpath) else {
                return Err(VfsError::NotMounted(norm_vpath));
            };
            entry.blake3.clone()
        };
        let path = {
            let Some(blob) = self.blobs.get(&hash) else {
                return Err(VfsError::CacheMiss(hash));
            };
            if !verify_blob_intact(&blob.disk_path, &hash) {
                return Err(VfsError::CacheMiss(hash));
            }
            blob.disk_path.clone()
        };
        let seq = self.alloc_seq();
        if let Some(bucket) = self.servers.get_mut(server_id)
            && let Some(entry) = bucket.assets.get_mut(&norm_vpath)
        {
            entry.last_access_seq = seq;
        }
        if let Some(blob) = self.blobs.get_mut(&hash) {
            blob.last_access_seq = seq;
        }
        Ok(path)
    }

    /// Removes a single `(server_id, virtual_path)` reference, deleting the physical blob only
    /// when no other server references it.
    pub fn remove_server_asset(
        &mut self,
        server_id: &str,
        virtual_path: &str,
    ) -> Result<bool, VfsError> {
        validate_server_id(server_id)?;
        let norm_vpath = validate_virtual_asset_path(virtual_path)?;
        Ok(self.remove_server_asset_internal(server_id, &norm_vpath))
    }

    /// Persists the current cross-server index atomically to `<cache_root>/lru-index-v3.tsv`.
    pub fn save_index(&self) -> Result<(), VfsError> {
        let mut lines = String::new();
        for (server_id, bucket) in &self.servers {
            for (vpath, entry) in &bucket.assets {
                lines.push_str(&format!(
                    "{server_id}\t{vpath}\t{}\t{}\t{}\n",
                    entry.blake3, entry.size_bytes, entry.last_access_seq
                ));
            }
        }
        let target = self.cache_root.join(CROSS_SERVER_INDEX_FILENAME);
        if let Ok(meta) = fs::symlink_metadata(&target)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(target.display().to_string()));
        }
        let seq = CROSS_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .cache_root
            .join(format!("{CROSS_SERVER_INDEX_FILENAME}.tmp.{}.{seq}", std::process::id()));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .and_then(|mut f| {
                f.write_all(lines.as_bytes())?;
                f.flush()
            })?;
        if let Err(err) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(VfsError::Io(err));
        }
        Ok(())
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        seq
    }

    fn blob_path_for(&self, hash: &str) -> PathBuf {
        self.blobs_root.join(&hash[..2]).join(hash)
    }

    fn write_blob_atomic(&self, hash: &str, bytes: &[u8]) -> Result<PathBuf, VfsError> {
        let shard_dir = self.blobs_root.join(&hash[..2]);
        // Pre-create / pre-write symlink & reparse checks so junctions can never redirect writes.
        if let Ok(meta) = fs::symlink_metadata(&self.blobs_root)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(self.blobs_root.display().to_string()));
        }
        if let Ok(meta) = fs::symlink_metadata(&shard_dir)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(shard_dir.display().to_string()));
        }
        fs::create_dir_all(&shard_dir)?;
        let canon_shard = fs::canonicalize(&shard_dir)?;
        if !canon_shard.starts_with(&self.blobs_root) {
            return Err(VfsError::UnsafePath(shard_dir.display().to_string()));
        }
        let target = canon_shard.join(hash);
        if let Ok(meta) = fs::symlink_metadata(&target)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(target.display().to_string()));
        }
        let seq = CROSS_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = canon_shard.join(format!("{hash}.tmp.{}.{seq}", std::process::id()));
        let write_res = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .and_then(|mut f| {
                f.write_all(bytes)?;
                f.flush()
            });
        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(VfsError::Io(err));
        }
        if let Err(err) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(VfsError::Io(err));
        }
        let canon = fs::canonicalize(&target)?;
        if !canon.starts_with(&self.blobs_root) {
            let _ = fs::remove_file(&target);
            return Err(VfsError::UnsafePath(target.display().to_string()));
        }
        Ok(canon)
    }

    fn remove_server_asset_internal(&mut self, server_id: &str, norm_vpath: &str) -> bool {
        let removed = if let Some(bucket) = self.servers.get_mut(server_id) {
            if let Some(entry) = bucket.assets.remove(norm_vpath) {
                bucket.accounted_bytes = bucket.accounted_bytes.saturating_sub(entry.size_bytes);
                Some(entry)
            } else {
                None
            }
        } else {
            None
        };
        let Some(entry) = removed else {
            return false;
        };
        if self
            .servers
            .get(server_id)
            .is_some_and(|b| b.assets.is_empty())
        {
            self.servers.remove(server_id);
        }
        let drop_blob = if let Some(blob) = self.blobs.get_mut(&entry.blake3) {
            blob.refs
                .remove(&(server_id.to_owned(), norm_vpath.to_owned()));
            blob.refs.is_empty()
        } else {
            false
        };
        if drop_blob {
            self.unlink_and_remove_blob(&entry.blake3);
        }
        true
    }

    fn evict_server_to_fit(&mut self, server_id: &str, incoming_bytes: u64) {
        while self
            .server_bytes(server_id)
            .saturating_add(incoming_bytes)
            > self.config.per_server_quota_bytes
        {
            let victim_vpath = self.servers.get(server_id).and_then(|bucket| {
                bucket
                    .assets
                    .iter()
                    .min_by_key(|(vp, r)| (r.last_access_seq, *vp))
                    .map(|(vp, _)| vp.clone())
            });
            let Some(vpath) = victim_vpath else {
                break;
            };
            if self.remove_server_asset_internal(server_id, &vpath) {
                self.per_server_evictions = self.per_server_evictions.saturating_add(1);
            } else {
                break;
            }
        }
    }

    fn evict_global_to_fit(&mut self, incoming_disk_bytes: u64) {
        while self.total_disk_bytes.saturating_add(incoming_disk_bytes)
            > self.config.global_budget_bytes
        {
            let victim_hash = self
                .blobs
                .iter()
                .min_by_key(|(h, b)| (b.last_access_seq, *h))
                .map(|(h, _)| h.clone());
            let Some(hash) = victim_hash else {
                break;
            };
            self.purge_physical_blob(&hash);
            self.global_evictions = self.global_evictions.saturating_add(1);
        }
    }

    fn purge_physical_blob(&mut self, hash: &str) {
        let Some(blob) = self.blobs.remove(hash) else {
            return;
        };
        self.total_disk_bytes = self.total_disk_bytes.saturating_sub(blob.size_bytes);
        let _ = fs::remove_file(&blob.disk_path);
        for (srv, vpath) in blob.refs {
            if let Some(bucket) = self.servers.get_mut(&srv)
                && let Some(entry) = bucket.assets.remove(&vpath)
            {
                bucket.accounted_bytes = bucket.accounted_bytes.saturating_sub(entry.size_bytes);
            }
            if self.servers.get(&srv).is_some_and(|b| b.assets.is_empty()) {
                self.servers.remove(&srv);
            }
        }
    }

    fn unlink_and_remove_blob(&mut self, hash: &str) {
        if let Some(blob) = self.blobs.remove(hash) {
            self.total_disk_bytes = self.total_disk_bytes.saturating_sub(blob.size_bytes);
            let _ = fs::remove_file(&blob.disk_path);
        }
    }

    fn load_index_if_present(&mut self) -> Result<(), VfsError> {
        let index_path = self.cache_root.join(CROSS_SERVER_INDEX_FILENAME);
        let Ok(index_meta) = fs::symlink_metadata(&index_path) else {
            return Ok(());
        };
        if !index_meta.is_file()
            || is_symlink_or_reparse_point(&index_meta)
            || index_meta.len() > MAX_CROSS_SERVER_INDEX_BYTES
        {
            return Ok(());
        }
        let Ok(content) = fs::read_to_string(&index_path) else {
            return Ok(());
        };
        let mut max_seq = 0u64;
        for line in content.lines() {
            let mut cols = line.split('\t');
            let (Some(srv), Some(vpath), Some(hash), Some(size_s), Some(seq_s)) = (
                cols.next(),
                cols.next(),
                cols.next(),
                cols.next(),
                cols.next(),
            ) else {
                continue;
            };
            if validate_server_id(srv).is_err()
                || validate_blake3_hex(hash).is_err()
            {
                continue;
            }
            let Ok(norm_vpath) = validate_virtual_asset_path(vpath) else {
                continue;
            };
            let (Ok(size), Ok(seq)) = (size_s.parse::<u64>(), seq_s.parse::<u64>()) else {
                continue;
            };
            let disk_path = self.blob_path_for(hash);
            let Ok(meta) = fs::symlink_metadata(&disk_path) else {
                continue;
            };
            if !meta.is_file() || is_symlink_or_reparse_point(&meta) || meta.len() != size {
                continue;
            }
            let Ok(canon) = fs::canonicalize(&disk_path) else {
                continue;
            };
            if !canon.starts_with(&self.blobs_root) {
                continue;
            }
            max_seq = max_seq.max(seq);

            // Handle duplicate `(srv, norm_vpath)` index lines cleanly: release the prior blob's
            // reference and adjust `accounted_bytes` before binding the replacement.
            let prev_ref = self
                .servers
                .get_mut(srv)
                .and_then(|bucket| {
                    let prev = bucket.assets.remove(&norm_vpath)?;
                    bucket.accounted_bytes = bucket.accounted_bytes.saturating_sub(prev.size_bytes);
                    Some(prev)
                });
            if let Some(prev) = prev_ref {
                let drop_old = if let Some(old_blob) = self.blobs.get_mut(&prev.blake3) {
                    old_blob.refs.remove(&(srv.to_owned(), norm_vpath.clone()));
                    old_blob.refs.is_empty() && prev.blake3 != hash
                } else {
                    false
                };
                if drop_old && let Some(removed) = self.blobs.remove(&prev.blake3) {
                    self.total_disk_bytes = self.total_disk_bytes.saturating_sub(removed.size_bytes);
                }
            }

            let inserted_new_blob = !self.blobs.contains_key(hash);
            let blob = self
                .blobs
                .entry(hash.to_owned())
                .or_insert_with(|| PhysicalBlob {
                    disk_path: canon,
                    size_bytes: size,
                    last_access_seq: seq,
                    refs: BTreeSet::new(),
                });
            blob.last_access_seq = blob.last_access_seq.max(seq);
            blob.refs.insert((srv.to_owned(), norm_vpath.clone()));
            if inserted_new_blob {
                self.total_disk_bytes = self.total_disk_bytes.saturating_add(size);
            }
            let bucket = self.servers.entry(srv.to_owned()).or_default();
            bucket.assets.insert(
                norm_vpath,
                ServerAssetRef {
                    blake3: hash.to_owned(),
                    size_bytes: size,
                    last_access_seq: seq,
                },
            );
            bucket.accounted_bytes = bucket.accounted_bytes.saturating_add(size);
        }
        self.next_seq = max_seq.saturating_add(1).max(1);
        Ok(())
    }
}

fn verify_blob_intact(disk_path: &Path, expected_hash: &str) -> bool {
    let Ok(meta) = fs::symlink_metadata(disk_path) else {
        return false;
    };
    if !meta.is_file() || is_symlink_or_reparse_point(&meta) {
        return false;
    }
    let Ok(mut file) = File::open(disk_path) else {
        return false;
    };
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; STREAM_VERIFY_BUF_BYTES];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
            }
            Err(_) => return false,
        }
    }
    hasher.finalize().to_hex().as_str() == expected_hash
}

fn validate_server_id(server_id: &str) -> Result<(), VfsError> {
    if server_id.is_empty()
        || server_id.len() > 64
        || server_id.contains("..")
        || !server_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(VfsError::UnsafePath(server_id.to_owned()));
    }
    Ok(())
}

fn validate_virtual_asset_path(vpath: &str) -> Result<String, VfsError> {
    if vpath.is_empty()
        || vpath.len() > 240
        || vpath.contains('\0')
        || vpath.contains('\\')
        || vpath.contains(':')
        || vpath.starts_with('/')
        || vpath.contains("..")
    {
        return Err(VfsError::UnsafePath(vpath.to_owned()));
    }
    // Enforce forbidden shader/executable filtering from `asset_validator` as well!
    validate_asset_path(vpath).map_err(|_| VfsError::ForbiddenShaderAsset(vpath.to_owned()))?;
    Ok(vpath.to_ascii_lowercase())
}

fn validate_blake3_hex(hash: &str) -> Result<(), VfsError> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(VfsError::InvalidHash(hash.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cache_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "am_cross_srv_cache_{label}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hash_of(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex().to_string()
    }

    #[test]
    fn dedup_across_two_servers_stores_one_physical_blob_and_preserves_on_single_remove() {
        let root = temp_cache_dir("dedup");
        let mut cache = CrossServerLruCache::open(&root, CrossServerCacheConfig::default())
            .expect("open cache");
        assert_eq!(cache.config().per_server_quota_bytes, 4 * 1024 * 1024 * 1024);
        assert_eq!(cache.config().global_budget_bytes, 20 * 1024 * 1024 * 1024);

        let shared = vec![0xABu8; 4096];
        let h = hash_of(&shared);

        let (p1, dedup1) = cache
            .put_verified("server-alpha", "stream/cars/shared.zft", &h, &shared)
            .expect("put server-alpha");
        assert!(!dedup1);
        assert_eq!(cache.stats().unique_blob_count, 1);
        assert_eq!(cache.stats().total_disk_bytes, 4096);

        let (p2, dedup2) = cache
            .put_verified("server-beta", "stream/vehicles/shared_copy.zft", &h, &shared)
            .expect("put server-beta");
        assert!(dedup2, "identical BLAKE3 across servers must deduplicate");
        assert_eq!(p1, p2);
        assert_eq!(cache.stats().unique_blob_count, 1);
        assert_eq!(cache.stats().total_disk_bytes, 4096);
        assert_eq!(cache.stats().dedup_hits, 1);
        assert_eq!(cache.server_bytes("server-alpha"), 4096);
        assert_eq!(cache.server_bytes("server-beta"), 4096);

        // Removing from server-alpha must NOT delete the physical blob while server-beta holds it.
        assert!(
            cache
                .remove_server_asset("server-alpha", "stream/cars/shared.zft")
                .unwrap()
        );
        assert!(p2.exists());
        assert_eq!(cache.stats().unique_blob_count, 1);
        assert_eq!(
            cache
                .get("server-beta", "stream/vehicles/shared_copy.zft")
                .unwrap(),
            p2
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn per_server_quota_eviction_isolates_attacker_from_victim_server() {
        let root = temp_cache_dir("quota");
        let mut cache = CrossServerLruCache::open(
            &root,
            CrossServerCacheConfig {
                per_server_quota_bytes: 2048,
                global_budget_bytes: 16_384,
            },
        )
        .expect("open cache");

        // Victim server stores 1500 bytes.
        let victim_data = vec![0x11u8; 1500];
        let victim_hash = hash_of(&victim_data);
        let (victim_path, _) = cache
            .put_verified("server-victim", "stream/victim.zdr", &victim_hash, &victim_data)
            .unwrap();

        // Attacker floods 3 distinct 1024-byte assets (> 2048 B per-server quota).
        for i in 0..3u8 {
            let payload = vec![0x80 + i; 1024];
            let h = hash_of(&payload);
            cache
                .put_verified(
                    "server-attacker",
                    &format!("stream/flood_{i}.zdr"),
                    &h,
                    &payload,
                )
                .unwrap();
        }

        // Attacker stayed strictly <= 2048 B and evicted its own oldest blob (`flood_0`).
        assert!(cache.server_bytes("server-attacker") <= 2048);
        assert!(cache.stats().per_server_evictions >= 1);
        assert!(cache.get("server-attacker", "stream/flood_0.zdr").is_err());
        assert!(cache.get("server-attacker", "stream/flood_2.zdr").is_ok());

        // Victim server's asset is 100% untouched!
        assert_eq!(
            cache.get("server-victim", "stream/victim.zdr").unwrap(),
            victim_path
        );
        assert!(victim_path.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn global_lru_eviction_and_index_reload_work_cleanly() {
        let root = temp_cache_dir("global_lru");
        let cfg = CrossServerCacheConfig {
            per_server_quota_bytes: 4096,
            global_budget_bytes: 3072,
        };
        let mut cache = CrossServerLruCache::open(&root, cfg).unwrap();

        let b1 = vec![1u8; 1024];
        let b2 = vec![2u8; 1024];
        let b3 = vec![3u8; 1024];
        let b4 = vec![4u8; 1024];
        let (h1, h2, h3, h4) = (hash_of(&b1), hash_of(&b2), hash_of(&b3), hash_of(&b4));

        cache.put_verified("srv-1", "stream/a.ztd", &h1, &b1).unwrap();
        cache.put_verified("srv-2", "stream/b.ztd", &h2, &b2).unwrap();
        cache.put_verified("srv-3", "stream/c.ztd", &h3, &b3).unwrap();
        // Touch `srv-1/a.ztd` so `srv-2/b.ztd` becomes the globally oldest LRU blob!
        cache.get("srv-1", "stream/a.ztd").unwrap();

        // Inserting a 4th 1024 B blob exceeds 3072 B global budget -> evicts `srv-2/b.ztd`!
        cache.put_verified("srv-4", "stream/d.ztd", &h4, &b4).unwrap();
        assert!(cache.stats().total_disk_bytes <= 3072);
        assert_eq!(cache.stats().global_evictions, 1);
        assert!(cache.get("srv-2", "stream/b.ztd").is_err());
        assert!(cache.get("srv-1", "stream/a.ztd").is_ok());
        assert!(cache.get("srv-4", "stream/d.ztd").is_ok());

        // Persist index and reopen from disk cleanly.
        cache.save_index().unwrap();
        let mut reloaded = CrossServerLruCache::open(&root, cfg).unwrap();
        assert_eq!(reloaded.stats().unique_blob_count, 3);
        assert_eq!(reloaded.stats().total_disk_bytes, 3072);
        assert!(reloaded.get("srv-1", "stream/a.ztd").is_ok());
        assert!(reloaded.get("srv-4", "stream/d.ztd").is_ok());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn path_traversal_forbidden_extensions_and_hash_mismatch_are_rejected() {
        let root = temp_cache_dir("security");
        let mut cache = CrossServerLruCache::open(&root, CrossServerCacheConfig::default())
            .expect("open cache");
        let payload = b"clean-asset";
        let good_hash = hash_of(payload);

        // Traversal & drive-letter injection in server_id or virtual_path rejected.
        assert!(matches!(
            cache.put_verified("../escape", "stream/a.zft", &good_hash, payload),
            Err(VfsError::UnsafePath(_))
        ));
        assert!(matches!(
            cache.put_verified("srv-1", "../secret.zft", &good_hash, payload),
            Err(VfsError::UnsafePath(_))
        ));
        assert!(matches!(
            cache.put_verified("srv-1", "C:/Windows/win.zft", &good_hash, payload),
            Err(VfsError::UnsafePath(_))
        ));
        assert!(matches!(
            cache.put_verified("srv-1", r"stream\evil.zft", &good_hash, payload),
            Err(VfsError::UnsafePath(_))
        ));

        // Forbidden shader/executable asset rejected to protect PSO cache.
        assert!(matches!(
            cache.put_verified("srv-1", "stream/bad.hlsl", &good_hash, payload),
            Err(VfsError::ForbiddenShaderAsset(_))
        ));
        assert!(matches!(
            cache.put_verified("srv-1", "stream/bad.dll", &good_hash, payload),
            Err(VfsError::ForbiddenShaderAsset(_))
        ));

        // Invalid hash & tampered bytes rejected.
        assert!(matches!(
            cache.put_verified("srv-1", "stream/a.zft", "not-a-hash", payload),
            Err(VfsError::InvalidHash(_))
        ));
        assert!(matches!(
            cache.put_verified("srv-1", "stream/a.zft", &"00".repeat(32), payload),
            Err(VfsError::IntegrityMismatch { .. })
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn streaming_verify_and_duplicate_index_lines_maintain_exact_accounting() {
        let root = temp_cache_dir("stream_and_dup_idx");
        let cfg = CrossServerCacheConfig::default();
        let mut cache = CrossServerLruCache::open(&root, cfg).unwrap();

        // Multi-chunk (> 128 KiB) blob exercises streaming 64 KiB BLAKE3 verification.
        let big_a: Vec<u8> = (0..(150 * 1024)).map(|i| (i % 251) as u8).collect();
        let big_b: Vec<u8> = (0..(80 * 1024)).map(|i| ((i * 7) % 251) as u8).collect();
        let ha = hash_of(&big_a);
        let hb = hash_of(&big_b);

        let (pa, _) = cache.put_verified("srv-a", "stream/car.zft", &ha, &big_a).unwrap();
        assert!(verify_blob_intact(&pa, &ha));
        let (_pb, _) = cache.put_verified("srv-a", "stream/other.zft", &hb, &big_b).unwrap();

        // Manually write an index with duplicate `(srv-a, stream/car.zft)` lines (old -> new).
        let idx_path = root.join(CROSS_SERVER_INDEX_FILENAME);
        let dup_tsv = format!(
            "srv-a\tstream/car.zft\t{ha}\t{}\t1\nsrv-a\tstream/car.zft\t{hb}\t{}\t2\n",
            big_a.len(),
            big_b.len(),
        );
        fs::write(&idx_path, dup_tsv).unwrap();

        let mut reloaded = CrossServerLruCache::open(&root, cfg).unwrap();
        assert_eq!(reloaded.server_bytes("srv-a"), big_b.len() as u64);
        assert_eq!(reloaded.stats().unique_blob_count, 1);
        assert_eq!(reloaded.stats().total_disk_bytes, big_b.len() as u64);
        assert!(reloaded.get("srv-a", "stream/car.zft").is_ok());

        let _ = fs::remove_dir_all(&root);
    }
}

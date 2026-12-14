//! PSO-safe custom content VFS overlay (`#![forbid(unsafe_code)]`):
//! - Maps virtual `stream/` paths -> BLAKE3-verified local cache files in
//!   `data-mp\resource-cache\<blake3>` (NEVER writes to `<game_install_dir>` and NEVER touches
//!   LARP's shader/PSO cache!).
//! - Strictly rejects custom shader/executable extensions (`.fxc`, `.cso`, `.dxil`, `.hlsl`,
//!   `.pso`, `.spv`, `.exe`, `.dll`) and path traversal (`..`, absolute/drive/symlink escapes).
//! - Fast immutable-snapshot `MountTable` with 64-bit FNV-1a path hashing (zero NTFS miss syscalls).
//! - Stateless `open_bulk` / bounded `read_bulk` + non-blocking `AsyncBulkQueue` worker pool.
//! - High / Standard configurable LRU cache budgets.

#![forbid(unsafe_code)]

pub mod asset_validator;
pub mod cache;
pub mod chunked_delta;
pub mod cross_server_cache;
pub mod folder_dlc;
pub mod mount;
pub mod reader;
pub mod stream_cache;

use americasm_proto::ServerProfile;
use thiserror::Error;

pub use asset_validator::{
    AssetBudgetConfig, AssetValidationError, AudioHeaderInfo, DEFAULT_MAX_STREAM_VRAM_MB,
    DdsFormat, DdsHeaderInfo, ETPF_MAGIC, FORBIDDEN_ASSET_EXTENSIONS, MAX_DIFFUSE_TEXTURE_DIM,
    MAX_NORMAL_TEXTURE_DIM, MAX_RSC8_GFX_BYTES, MAX_RSC8_SYS_BYTES, MAX_TTPF_CHUNKS,
    MAX_TTPF_TEXTURES_PER_POOL, RDS5_MAGIC, RSC8_FLAG_UNENCRYPTED, RSC8_MAGIC,
    ResourceVramBudgetTracker, Rsc8HeaderInfo, Rsc8ResourceKind, TextureUsage, TtpfHeaderInfo,
    ValidatedAssetReport, estimate_dds_vram_bytes, reject_forbidden_magic, validate_asset_path,
    validate_dds_header, validate_ogg_header, validate_rsc8_header, validate_stream_asset,
    validate_ttpf_header, validate_wav_header,
};

pub use cache::{
    HIGH_VFS_BUDGET_BYTES, ResourceCacheStore, STANDARD_VFS_BUDGET_BYTES,
    default_vfs_budget_for_profile,
};
pub use cross_server_cache::{
    CROSS_SERVER_BLOBS_SUBDIR, CROSS_SERVER_INDEX_FILENAME, CrossServerCacheConfig,
    CrossServerCacheStats, CrossServerLruCache, DEFAULT_GLOBAL_CACHE_BUDGET_BYTES,
    DEFAULT_PER_SERVER_QUOTA_BYTES, RESOURCE_CACHE_SUBDIR,
};
pub use chunked_delta::{
    ChunkEntry, ChunkedPackManifest, DELTA_CHUNK_SIZE_BYTES, DELTA_MIN_FILE_SIZE_BYTES,
    DeltaChunkPayload, DeltaDiffPlan, apply_chunked_delta_atomic, build_chunk_manifest,
    build_chunk_manifest_with_size, plan_chunked_delta, should_use_chunked_delta,
};
pub use folder_dlc::{
    DLC_PACKS_SUBDIR, DlcDataFileEntry, DlcDataFileType, DlcPackSpec, MAX_DLC_NAME_LEN,
    StagedDlcManifest, validate_dlc_name, validate_dlc_rel_path, validate_manifest_xml, xml_escape,
};
pub use mount::{
    AssetCategory, MountEntry, MountTable, MountTableSnapshot, StreamingManifest,
    StreamingManifestEntry, fnv1a_path,
};
pub use reader::{
    AsyncBulkQueue, BulkHandle, BulkReadToken, MAX_ASYNC_BULK_QUEUE_DEPTH, MAX_READ_BULK_BYTES,
    read_bulk,
};
pub use stream_cache::{
    DEFAULT_STREAM_CACHE_MAX_BYTES, STREAM_CACHE_SUBDIR, StreamCacheStats, StreamLruCache,
    default_stream_cache_dir,
};

/// Errors produced by VFS mounting, caching, asset classification, or bulk reads.
#[derive(Debug, Error)]
pub enum VfsError {
    #[error("unsafe VFS path rejected (traversal / absolute / unconfined): '{0}'")]
    UnsafePath(String),
    #[error("forbidden shader or executable asset rejected to protect PSO cache: '{0}'")]
    ForbiddenShaderAsset(String),
    #[error("unsupported custom asset extension: '{0}'")]
    UnsupportedExtension(String),
    #[error("invalid 64-char lowercase hex BLAKE3 hash: '{0}'")]
    InvalidHash(String),
    #[error("BLAKE3 integrity mismatch (expected {expected}, got {actual})")]
    IntegrityMismatch { expected: String, actual: String },
    #[error("VFS path hash collision between '{existing}' and '{incoming}' (hash 0x{hash:016x})")]
    HashCollision {
        existing: String,
        incoming: String,
        hash: u64,
    },
    #[error("cached asset not found for hash '{0}'")]
    CacheMiss(String),
    #[error("virtual asset not mounted: '{0}'")]
    NotMounted(String),
    #[error("asset size ({size} bytes) exceeds VFS cache budget ({budget} bytes)")]
    ExceedsBudget { size: u64, budget: u64 },
    #[error("ReadBulk request ({requested} bytes) exceeds max ({max} bytes)")]
    ReadTooLarge { requested: usize, max: usize },
    #[error("AsyncBulkQueue is full ({max} pending jobs)")]
    QueueFull { max: usize },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Convenience helper returning the recommended VFS LRU budget for a console tier profile.
pub const fn vfs_budget_bytes(profile: ServerProfile) -> u64 {
    default_vfs_budget_for_profile(profile)
}

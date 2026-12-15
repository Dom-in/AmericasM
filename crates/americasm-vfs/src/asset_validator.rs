//! Track V3.3 — VFS v2 Safe Asset Header & VRAM Budget Validator (`#![forbid(unsafe_code)]`).
//!
//! Validates streamable custom assets **before** VFS mount:
//! - Hardened immutable blocklist for shaders and executables (`.pso`, `.cso`, `.dxil`, `.spv`,
//!   `.fxc`, `.hlsl`, `.exe`, `.dll`, `.asi`, `.sys`, etc.)
//! - Rejects NTFS alternate data streams (`::` / `:`), trailing dots/spaces, and `..` path traversal
//! - Detects and rejects smuggled MZ/PE (`4D 5A`), DXBC/DXIL (`44 58 42 43`), SPIR-V, ELF, and
//!   Mach-O binaries even when renamed to `.dds`, `.wav`, or `.ogg`
//! - Validates DDS texture headers (dimensions, mip chain, BCn/uncompressed format, caps diffuse
//!   <= 4096x4096 and normal maps <= 2048x2048) and estimates VRAM footprint against configurable
//!   per-resource `max_stream_vram_mb`
//! - Validates OGG (`OggS`) and WAV (`RIFF....WAVE`) audio container headers cleanly.

use std::collections::HashMap;

use thiserror::Error;

/// Maximum diffuse/albedo texture dimension (`4096x4096`).
pub const MAX_DIFFUSE_TEXTURE_DIM: u32 = 4096;

/// Maximum normal map texture dimension (`2048x2048`).
pub const MAX_NORMAL_TEXTURE_DIM: u32 = 2048;

/// Default per-resource streaming VRAM budget (`256 MiB`).
pub const DEFAULT_MAX_STREAM_VRAM_MB: u64 = 256;

/// Immutable blocklist of forbidden shader and executable extensions.
pub const FORBIDDEN_ASSET_EXTENSIONS: &[&str] = &[
    "pso", "cso", "dxil", "spv", "fxc", "hlsl", "glsl", "sps", "shaders", "exe", "dll", "asi",
    "sys", "bat", "cmd", "ps1", "com", "scr", "msi", "so", "dylib", "sh", "vbs", "hta", "lnk",
];

/// Maximum DX10 array layers (x6 for cubemaps) and volume depth accepted (D3D limit is 2048).
const MAX_DDS_LAYERS: u32 = 2048;
const DDS_MAGIC: &[u8; 4] = b"DDS ";
const DXBC_MAGIC: &[u8; 4] = b"DXBC";
const OGG_MAGIC: &[u8; 4] = b"OggS";
const RIFF_MAGIC: &[u8; 4] = b"RIFF";
const WAVE_MAGIC: &[u8; 4] = b"WAVE";
const SPIRV_MAGIC_LE: [u8; 4] = [0x03, 0x02, 0x23, 0x07];
const SPIRV_MAGIC_BE: [u8; 4] = [0x07, 0x23, 0x02, 0x03];

/// RAGE9 RSC8 loose-file magic (`"RSC8"`).
pub const RSC8_MAGIC: &[u8; 4] = b"RSC8";
/// RAGE9 RSC8 unencrypted loose-asset flag byte (`+5`).
pub const RSC8_FLAG_UNENCRYPTED: u8 = 0x1F;
/// Conservative upper bound on a single RSC8 system segment (`256 MiB`).
pub const MAX_RSC8_SYS_BYTES: u64 = 256 * 1024 * 1024;
/// Conservative upper bound on a single RSC8 graphics segment (`512 MiB`).
pub const MAX_RSC8_GFX_BYTES: u64 = 512 * 1024 * 1024;

/// RAGE9 `.ttpf` outer container magic (`"RDS5"`).
pub const RDS5_MAGIC: &[u8; 4] = b"RDS5";
/// RAGE9 `.ttpf` inner texture index magic (`"ETPF"`).
pub const ETPF_MAGIC: &[u8; 4] = b"ETPF";
/// Expected top byte of the 64-bit `RDS5` virtual-space word (`0x16`).
const RDS5_VSPACE_TOP_BYTE: u8 = 0x16;
/// Maximum textures allowed in a single `.ttpf` pool (`sub_143BDD340`).
pub const MAX_TTPF_TEXTURES_PER_POOL: usize = 65_535;
/// Maximum chunk table entries accepted in an `RDS5` `.ttpf` container.
pub const MAX_TTPF_CHUNKS: usize = 65_536;
/// Hard virtual-space sanity ceiling for a single `.ttpf` container (`4 GiB`).
const MAX_TTPF_VIRTUAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Errors returned when a streamable asset fails pre-mount validation.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum AssetValidationError {
    #[error("unsafe asset path rejected: '{0}'")]
    UnsafePath(String),
    #[error("forbidden shader or executable extension rejected: '{0}'")]
    ForbiddenExtension(String),
    #[error("smuggled executable or shader magic bytes detected ({magic}) in '{path}'")]
    ForbiddenMagicBytes { path: String, magic: &'static str },
    #[error("invalid or truncated DDS texture header in '{path}': {reason}")]
    InvalidDdsHeader { path: String, reason: String },
    #[error(
        "DDS texture '{path}' dimensions {width}x{height} exceed {kind} cap ({max_dim}x{max_dim})"
    )]
    TextureDimensionsExceeded {
        path: String,
        kind: &'static str,
        width: u32,
        height: u32,
        max_dim: u32,
    },
    #[error(
        "resource '{resource}' VRAM footprint ({projected_bytes} bytes) exceeds budget ({budget_bytes} bytes)"
    )]
    VramBudgetExceeded {
        resource: String,
        projected_bytes: u64,
        budget_bytes: u64,
    },
    #[error("invalid or truncated OGG audio header in '{path}': {reason}")]
    InvalidOggHeader { path: String, reason: String },
    #[error("invalid or truncated WAV audio header in '{path}': {reason}")]
    InvalidWavHeader { path: String, reason: String },
    #[error("invalid or truncated RSC8 resource header in '{path}': {reason}")]
    InvalidRsc8Header { path: String, reason: String },
    #[error("invalid or truncated TTPF texture pool header in '{path}': {reason}")]
    InvalidTtpfHeader { path: String, reason: String },
}

/// Texture semantic usage class for dimension cap enforcement.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TextureUsage {
    Diffuse,
    Normal,
}

impl TextureUsage {
    /// Infers whether a texture path is a normal map from standard naming conventions.
    pub fn infer_from_path(path: &str) -> Self {
        let lower = path.to_ascii_lowercase();
        let file = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);
        let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
        if stem.ends_with("_n")
            || stem.ends_with("_nrm")
            || stem.ends_with("_normal")
            || stem.ends_with("_normals")
            || stem.ends_with("_bump")
            || stem.contains("normalmap")
        {
            Self::Normal
        } else {
            Self::Diffuse
        }
    }
}

/// Classified DDS pixel/block compression format for VRAM footprint estimation.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum DdsFormat {
    Bc1,
    Bc2,
    Bc3,
    Bc4,
    Bc5,
    Bc6H,
    Bc7,
    Uncompressed { bytes_per_pixel: u32 },
}

impl DdsFormat {
    /// Returns `Some(block_bytes)` for 4x4 block-compressed formats, or `None` for uncompressed.
    pub const fn bc_block_bytes(self) -> Option<u64> {
        match self {
            Self::Bc1 | Self::Bc4 => Some(8),
            Self::Bc2 | Self::Bc3 | Self::Bc5 | Self::Bc6H | Self::Bc7 => Some(16),
            Self::Uncompressed { .. } => None,
        }
    }
}

/// Validated DDS texture metadata and estimated GPU VRAM footprint.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct DdsHeaderInfo {
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    pub format: DdsFormat,
    pub usage: TextureUsage,
    pub estimated_vram_bytes: u64,
}

/// Validated audio header metadata for OGG and WAV assets.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum AudioHeaderInfo {
    Ogg {
        stream_version: u8,
        header_type: u8,
        page_segments: u8,
    },
    Wav {
        audio_format: u16,
        channels: u16,
        sample_rate_hz: u32,
        bits_per_sample: u16,
        data_bytes: u32,
    },
}

/// Configurable validation caps and per-resource VRAM budget.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct AssetBudgetConfig {
    pub max_stream_vram_mb: u64,
    pub max_diffuse_dim: u32,
    pub max_normal_dim: u32,
}

impl Default for AssetBudgetConfig {
    fn default() -> Self {
        Self {
            max_stream_vram_mb: DEFAULT_MAX_STREAM_VRAM_MB,
            max_diffuse_dim: MAX_DIFFUSE_TEXTURE_DIM,
            max_normal_dim: MAX_NORMAL_TEXTURE_DIM,
        }
    }
}

impl AssetBudgetConfig {
    pub const fn max_vram_bytes(&self) -> u64 {
        self.max_stream_vram_mb.saturating_mul(1024 * 1024)
    }
}

/// Known RAGE9 RSC8 resource types classified by `.z*` extension.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Rsc8ResourceKind {
    Drawable,
    Fragment,
    DrawableDictionary,
    TextureDictionary,
    StaticBounds,
    MapTypes,
    MapData,
    Other,
}

impl Rsc8ResourceKind {
    /// Classifies a RAGE9 `.z*` file extension into an [`Rsc8ResourceKind`].
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "zdr" => Some(Self::Drawable),
            "zft" => Some(Self::Fragment),
            "zdd" => Some(Self::DrawableDictionary),
            "ztd" => Some(Self::TextureDictionary),
            "zbn" => Some(Self::StaticBounds),
            "ztyp" => Some(Self::MapTypes),
            "zmap" => Some(Self::MapData),
            "zvr" | "zmt" | "zld" | "znv" | "zcd" | "zpt" => Some(Self::Other),
            _ => None,
        }
    }

    /// Expected RAGE9 RSC8 store version byte for strict resource types (`None` = any non-zero).
    pub const fn expected_version(self) -> Option<u8> {
        match self {
            Self::Drawable | Self::DrawableDictionary => Some(177),
            Self::Fragment => Some(98),
            Self::TextureDictionary => Some(3),
            Self::StaticBounds => Some(47),
            Self::MapTypes | Self::MapData | Self::Other => None,
        }
    }
}

/// Validated RAGE9 RSC8 (`.zdr`/`.ztd`/`.zbn`/`.zmap`/`.ztyp`/etc.) header metadata & VRAM estimate.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Rsc8HeaderInfo {
    pub kind: Rsc8ResourceKind,
    pub version: u8,
    pub flags: u8,
    pub sys_size_bytes: u64,
    pub gfx_size_bytes: u64,
    pub sys_chunk_count: u8,
    pub gfx_chunk_count: u8,
    pub zlib_compressed: bool,
    pub estimated_vram_bytes: u64,
}

/// Validated RAGE9 `.ttpf` (`RDS5` + `ETPF`) texture pool header metadata & conservative VRAM estimate.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct TtpfHeaderInfo {
    pub chunk_count: u32,
    pub texture_count: u32,
    pub virtual_size_bytes: u64,
    pub max_texture_width: u32,
    pub max_texture_height: u32,
    pub estimated_vram_bytes: u64,
}

/// Summary returned after an asset passes pre-mount validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedAssetReport {
    pub normalized_path: String,
    pub estimated_vram_bytes: u64,
    pub dds: Option<DdsHeaderInfo>,
    pub audio: Option<AudioHeaderInfo>,
    pub rsc8: Option<Rsc8HeaderInfo>,
    pub ttpf: Option<TtpfHeaderInfo>,
}

/// Validates a virtual asset path against traversal (`..`), NTFS alternate data streams (`::` / `:`),
/// trailing dots/spaces, control characters, and the immutable shader/executable blocklist.
pub fn validate_asset_path(raw_path: &str) -> Result<String, AssetValidationError> {
    if raw_path.is_empty() {
        return Err(AssetValidationError::UnsafePath(raw_path.to_owned()));
    }
    if raw_path.contains("::") || raw_path.contains(':') {
        return Err(AssetValidationError::UnsafePath(raw_path.to_owned()));
    }
    if raw_path.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(AssetValidationError::UnsafePath(raw_path.to_owned()));
    }
    if raw_path.starts_with('/') || raw_path.starts_with('\\') {
        return Err(AssetValidationError::UnsafePath(raw_path.to_owned()));
    }

    let mut normalized_segments = Vec::new();
    for seg in raw_path.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(AssetValidationError::UnsafePath(raw_path.to_owned()));
        }
        // Windows NTFS strips trailing dots and spaces, enabling extension bypasses like `evil.dll.`
        if seg.ends_with('.') || seg.ends_with(' ') || seg.starts_with(' ') {
            return Err(AssetValidationError::UnsafePath(raw_path.to_owned()));
        }
        normalized_segments.push(seg);
    }

    let normalized = normalized_segments.join("/");
    let filename = normalized_segments.last().copied().unwrap_or("");
    if let Some((_, ext_raw)) = filename.rsplit_once('.') {
        let ext = ext_raw.to_ascii_lowercase();
        if FORBIDDEN_ASSET_EXTENSIONS.contains(&ext.as_str()) {
            return Err(AssetValidationError::ForbiddenExtension(normalized));
        }
    }
    Ok(normalized)
}

/// Size of the fixed DXBC container header: magic, 16-byte checksum, version, total size,
/// chunk count.
const DXBC_HEADER_LEN: usize = 32;

/// True when `bytes[idx..]` starts a structurally plausible DXBC container: version 1, a total
/// size that fits in the buffer and covers the header plus its chunk offset table, and at least
/// one chunk. A bare `DXBC` byte run inside pixel or audio data does not qualify.
fn is_embedded_dxbc_container(bytes: &[u8], idx: usize) -> bool {
    let Some(header) = idx
        .checked_add(DXBC_HEADER_LEN)
        .and_then(|end| bytes.get(idx..end))
    else {
        return false;
    };
    if &header[0..4] != DXBC_MAGIC {
        return false;
    }
    let read_u32 = |off: usize| {
        u32::from_le_bytes([
            header[off],
            header[off + 1],
            header[off + 2],
            header[off + 3],
        ]) as usize
    };
    let version = read_u32(20);
    let total_size = read_u32(24);
    let chunk_count = read_u32(28);
    version == 1
        && chunk_count >= 1
        && chunk_count
            .checked_mul(4)
            .and_then(|table| table.checked_add(DXBC_HEADER_LEN))
            .is_some_and(|min| total_size >= min)
        && idx
            .checked_add(total_size)
            .is_some_and(|end| end <= bytes.len())
}

/// Inspects raw asset bytes and rejects smuggled PE/MZ executables, DXBC/DXIL shader containers,
/// SPIR-V shaders, ELF, or Mach-O binaries even when renamed to benign extensions (e.g. `.dds`).
pub fn reject_forbidden_magic(path: &str, bytes: &[u8]) -> Result<(), AssetValidationError> {
    if bytes.len() >= 2 && bytes[0] == 0x4D && bytes[1] == 0x5A {
        return Err(AssetValidationError::ForbiddenMagicBytes {
            path: path.to_owned(),
            magic: "MZ/PE",
        });
    }
    if bytes.len() >= 4 {
        let head = &bytes[0..4];
        if head == DXBC_MAGIC {
            return Err(AssetValidationError::ForbiddenMagicBytes {
                path: path.to_owned(),
                magic: "DXBC/DXIL",
            });
        }
        if head == SPIRV_MAGIC_LE || head == SPIRV_MAGIC_BE {
            return Err(AssetValidationError::ForbiddenMagicBytes {
                path: path.to_owned(),
                magic: "SPIR-V",
            });
        }
        if head == b"\x7FELF" {
            return Err(AssetValidationError::ForbiddenMagicBytes {
                path: path.to_owned(),
                magic: "ELF",
            });
        }
        if matches!(
            head,
            [0xFE, 0xED, 0xFA, 0xCE]
                | [0xFE, 0xED, 0xFA, 0xCF]
                | [0xCE, 0xFA, 0xED, 0xFE]
                | [0xCF, 0xFA, 0xED, 0xFE]
                | [0xCA, 0xFE, 0xBA, 0xBE]
        ) {
            return Err(AssetValidationError::ForbiddenMagicBytes {
                path: path.to_owned(),
                magic: "Mach-O",
            });
        }
    }

    // Also scan the whole file for embedded DXBC shader containers or PE images smuggled past a
    // fake prefix. Callers bound `bytes` (`MAX_ASSET_BYTES`), so the cost is bounded too.
    let window = bytes;
    if window
        .windows(4)
        .enumerate()
        .any(|(idx, w)| w == DXBC_MAGIC && is_embedded_dxbc_container(window, idx))
    {
        return Err(AssetValidationError::ForbiddenMagicBytes {
            path: path.to_owned(),
            magic: "DXBC/DXIL",
        });
    }
    // Embedded MZ with valid PE\0\0 header pointer at `offset + e_lfanew`
    for (idx, w) in window.windows(2).enumerate() {
        if w == [0x4D, 0x5A] && idx + 64 <= window.len() {
            let pe_off = u32::from_le_bytes([
                window[idx + 60],
                window[idx + 61],
                window[idx + 62],
                window[idx + 63],
            ]) as usize;
            if let Some(abs_pe) = idx.checked_add(pe_off)
                && abs_pe + 4 <= window.len()
                && &window[abs_pe..abs_pe + 4] == b"PE\0\0"
            {
                return Err(AssetValidationError::ForbiddenMagicBytes {
                    path: path.to_owned(),
                    magic: "MZ/PE",
                });
            }
        }
    }
    Ok(())
}

/// Validates a DDS texture header, enforces diffuse (<= 4096) & normal (<= 2048) dimension caps,
/// rejects zero/overflow dimensions and invalid mip chains, and estimates GPU VRAM footprint.
pub fn validate_dds_header(
    path: &str,
    bytes: &[u8],
    usage_override: Option<TextureUsage>,
    config: &AssetBudgetConfig,
) -> Result<DdsHeaderInfo, AssetValidationError> {
    reject_forbidden_magic(path, bytes)?;

    if bytes.len() < 128 {
        return Err(AssetValidationError::InvalidDdsHeader {
            path: path.to_owned(),
            reason: format!("buffer too small ({} bytes, need >= 128)", bytes.len()),
        });
    }
    if &bytes[0..4] != DDS_MAGIC {
        return Err(AssetValidationError::InvalidDdsHeader {
            path: path.to_owned(),
            reason: "missing 'DDS ' magic".to_owned(),
        });
    }

    let dw_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if dw_size != 124 {
        return Err(AssetValidationError::InvalidDdsHeader {
            path: path.to_owned(),
            reason: format!("invalid DDS_HEADER.dwSize {dw_size} (expected 124)"),
        });
    }

    let height = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let width = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let raw_mips = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
    let mip_count = if raw_mips == 0 { 1 } else { raw_mips };

    if width == 0 || height == 0 {
        return Err(AssetValidationError::InvalidDdsHeader {
            path: path.to_owned(),
            reason: format!("zero texture dimensions ({width}x{height})"),
        });
    }

    let ddspf_size = u32::from_le_bytes([bytes[76], bytes[77], bytes[78], bytes[79]]);
    if ddspf_size != 32 {
        return Err(AssetValidationError::InvalidDdsHeader {
            path: path.to_owned(),
            reason: format!("invalid DDS_PIXELFORMAT.dwSize {ddspf_size} (expected 32)"),
        });
    }

    let pf_flags = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]);
    let fourcc = &bytes[84..88];
    let rgb_bit_count = u32::from_le_bytes([bytes[88], bytes[89], bytes[90], bytes[91]]);

    const DDPF_FOURCC: u32 = 0x4;
    let format = if (pf_flags & DDPF_FOURCC) != 0 {
        match fourcc {
            b"DXT1" => DdsFormat::Bc1,
            b"DXT2" | b"DXT3" => DdsFormat::Bc2,
            b"DXT4" | b"DXT5" => DdsFormat::Bc3,
            b"ATI1" | b"BC4U" | b"BC4S" => DdsFormat::Bc4,
            b"ATI2" | b"BC5U" | b"BC5S" => DdsFormat::Bc5,
            b"DX10" => {
                if bytes.len() < 148 {
                    return Err(AssetValidationError::InvalidDdsHeader {
                        path: path.to_owned(),
                        reason: "DX10 extended header truncated (need >= 148 bytes)".to_owned(),
                    });
                }
                let dxgi_fmt = u32::from_le_bytes([bytes[128], bytes[129], bytes[130], bytes[131]]);
                parse_dxgi_format(dxgi_fmt).ok_or_else(|| {
                    AssetValidationError::InvalidDdsHeader {
                        path: path.to_owned(),
                        reason: format!("unsupported DXGI_FORMAT {dxgi_fmt}"),
                    }
                })?
            }
            _ => {
                return Err(AssetValidationError::InvalidDdsHeader {
                    path: path.to_owned(),
                    reason: format!("unsupported DDS FourCC {:?}", fourcc),
                });
            }
        }
    } else {
        if !matches!(rgb_bit_count, 8 | 16 | 24 | 32 | 64 | 128) {
            return Err(AssetValidationError::InvalidDdsHeader {
                path: path.to_owned(),
                reason: format!("invalid uncompressed RGBBitCount {rgb_bit_count}"),
            });
        }
        DdsFormat::Uncompressed {
            bytes_per_pixel: rgb_bit_count / 8,
        }
    };

    let inferred_usage = if format == DdsFormat::Bc5 {
        TextureUsage::Normal
    } else {
        TextureUsage::infer_from_path(path)
    };
    let usage = usage_override.unwrap_or(inferred_usage);
    let (max_dim, kind_label) = match usage {
        TextureUsage::Diffuse => (config.max_diffuse_dim, "diffuse"),
        TextureUsage::Normal => (config.max_normal_dim, "normal"),
    };
    if width > max_dim || height > max_dim {
        return Err(AssetValidationError::TextureDimensionsExceeded {
            path: path.to_owned(),
            kind: kind_label,
            width,
            height,
            max_dim,
        });
    }

    let max_dim_actual = width.max(height);
    let max_possible_mips = 32 - max_dim_actual.leading_zeros();
    if mip_count > max_possible_mips {
        return Err(AssetValidationError::InvalidDdsHeader {
            path: path.to_owned(),
            reason: format!(
                "mip_count {mip_count} exceeds maximum {max_possible_mips} for {width}x{height}"
            ),
        });
    }

    // Layers (DX10 arraySize, cubemap faces) and volume depth multiply the footprint.
    let bad = |reason: String| AssetValidationError::InvalidDdsHeader {
        path: path.to_owned(),
        reason,
    };
    let le32 = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    const DDSCAPS2_CUBEMAP: u32 = 0x200;
    const DDSCAPS2_VOLUME: u32 = 0x20_0000;
    let (mut cube, mut volume) = (
        le32(112) & DDSCAPS2_CUBEMAP != 0,
        le32(112) & DDSCAPS2_VOLUME != 0,
    );
    let (mut array_size, mut data_offset) = (1u32, 128u64);
    if (pf_flags & DDPF_FOURCC) != 0 && fourcc == b"DX10" {
        data_offset = 148;
        array_size = le32(140);
        cube |= le32(136) & 0x4 != 0; // D3D11_RESOURCE_MISC_TEXTURECUBE
        match le32(132) {
            2 | 3 => {}
            4 => volume = true,
            dim => return Err(bad(format!("unsupported DX10 resourceDimension {dim}"))),
        }
    }
    let depth = if volume { le32(24) } else { 1 };
    let layers = array_size.saturating_mul(if cube { 6 } else { 1 });
    if array_size == 0 || layers > MAX_DDS_LAYERS {
        return Err(bad(format!(
            "DDS array/cubemap layer count {layers} outside 1..={MAX_DDS_LAYERS}"
        )));
    }
    if volume && (depth == 0 || depth > MAX_DDS_LAYERS || layers > 1) {
        return Err(bad(format!(
            "invalid DDS volume depth {depth} / layers {layers}"
        )));
    }
    let estimated_vram_bytes = estimate_dds_vram_bytes_3d(width, height, depth, mip_count, format)
        .and_then(|per_layer| per_layer.checked_mul(u64::from(layers)))
        .ok_or_else(|| bad("VRAM footprint calculation overflow".to_owned()))?;
    // The file must actually carry the payload its header claims.
    if data_offset
        .checked_add(estimated_vram_bytes)
        .is_none_or(|need| (bytes.len() as u64) < need)
    {
        return Err(bad(format!(
            "payload shorter than header claims ({} bytes, need {} + {estimated_vram_bytes})",
            bytes.len(),
            data_offset
        )));
    }

    Ok(DdsHeaderInfo {
        width,
        height,
        mip_count,
        format,
        usage,
        estimated_vram_bytes,
    })
}

fn parse_dxgi_format(dxgi: u32) -> Option<DdsFormat> {
    match dxgi {
        // BC1 (UNORM / UNORM_SRGB / TYPELESS)
        70..=72 => Some(DdsFormat::Bc1),
        // BC2
        73..=75 => Some(DdsFormat::Bc2),
        // BC3
        76..=78 => Some(DdsFormat::Bc3),
        // BC4
        79..=81 => Some(DdsFormat::Bc4),
        // BC5
        82..=84 => Some(DdsFormat::Bc5),
        // BC6H
        94..=96 => Some(DdsFormat::Bc6H),
        // BC7
        97..=99 => Some(DdsFormat::Bc7),
        // R8G8B8A8 / B8G8R8A8 (4 B/px)
        27..=32 | 87..=91 => Some(DdsFormat::Uncompressed { bytes_per_pixel: 4 }),
        // R16G16B16A16 (8 B/px)
        9..=14 => Some(DdsFormat::Uncompressed { bytes_per_pixel: 8 }),
        // R32G32B32A32 (16 B/px)
        1..=4 => Some(DdsFormat::Uncompressed {
            bytes_per_pixel: 16,
        }),
        // R8 (1 B/px)
        60..=65 => Some(DdsFormat::Uncompressed { bytes_per_pixel: 1 }),
        // R16_FLOAT / R16_UNORM (2 B/px)
        53..=56 => Some(DdsFormat::Uncompressed { bytes_per_pixel: 2 }),
        _ => None,
    }
}

#[inline]
fn read_le_u32(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_le_u64(bytes: &[u8], off: usize) -> Option<u64> {
    let slice = bytes.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[inline]
fn align_up_usize(val: usize, align: usize) -> Option<usize> {
    let mask = align.checked_sub(1)?;
    val.checked_add(mask).map(|v| v & !mask)
}

#[inline]
fn align_up_u64(val: u64, align: u64) -> Option<u64> {
    let mask = align.checked_sub(1)?;
    val.checked_add(mask).map(|v| v & !mask)
}

/// Validates a RAGE9 `RSC8` loose resource header (`.zdr`, `.ztd`, `.zbn`, `.zmap`, `.ztyp`, etc.):
/// - Checks forbidden magic smuggling (`MZ`/`DXBC`/`SPIR-V`/`ELF`/`Mach-O`)
/// - Validates 16-byte `RSC8` magic, non-zero version + extension version table, unencrypted flags
///   (`0x1F`), reserved header bytes, and `d0`/`d1` version nibble consistency
/// - Rejects zero-size, truncated, oversized, or decompression-bomb segment claims
/// - Computes conservative GPU VRAM footprint (`gfx_size_bytes`) against `config`.
pub fn validate_rsc8_header(
    path: &str,
    bytes: &[u8],
    config: &AssetBudgetConfig,
) -> Result<Rsc8HeaderInfo, AssetValidationError> {
    reject_forbidden_magic(path, bytes)?;
    let bad = |reason: String| AssetValidationError::InvalidRsc8Header {
        path: path.to_owned(),
        reason,
    };

    if bytes.len() < 16 {
        return Err(bad(format!(
            "buffer too small ({} bytes, need >= 16)",
            bytes.len()
        )));
    }
    if &bytes[0..4] != RSC8_MAGIC {
        return Err(bad("missing 'RSC8' magic".to_owned()));
    }

    let version = bytes[4];
    let flags = bytes[5];
    if version == 0 {
        return Err(bad("RSC8 version byte is 0".to_owned()));
    }
    if flags != RSC8_FLAG_UNENCRYPTED {
        return Err(bad(format!(
            "unsupported RSC8 resource flags 0x{flags:02x} (expected unencrypted 0x{RSC8_FLAG_UNENCRYPTED:02x})"
        )));
    }
    if bytes[6] != 0 || bytes[7] != 0 {
        return Err(bad(format!(
            "non-zero reserved RSC8 header bytes [{:#04x}, {:#04x}]",
            bytes[6], bytes[7]
        )));
    }

    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let kind = Rsc8ResourceKind::from_extension(&ext).unwrap_or(Rsc8ResourceKind::Other);
    if let Some(expected_ver) = kind.expected_version()
        && version != expected_ver
    {
        return Err(bad(format!(
            "RSC8 version {version} does not match expected version {expected_ver} for '.{ext}'"
        )));
    }

    let d0 = read_le_u32(bytes, 8).ok_or_else(|| bad("truncated d0 descriptor".to_owned()))?;
    let d1 = read_le_u32(bytes, 12).ok_or_else(|| bad("truncated d1 descriptor".to_owned()))?;
    if (d0 & 0x8000_0000) != 0 {
        return Err(bad(
            "reserved bit 31 set in RSC8 system descriptor d0".to_owned(),
        ));
    }
    let check_ver = (((d0 & 0xF) << 4) | (d1 & 0xF)) as u8;
    if check_ver != version {
        return Err(bad(format!(
            "version nibble mismatch (header byte +4={version}, d0/d1 nibbles={check_ver})"
        )));
    }

    let sys_big = u64::from(d0 & 0x7FFF_0000);
    let sys_tail = u64::from(d0 & 0xFFF0);
    let gfx_big = u64::from(d1 & 0xFFFF_0000);
    let gfx_tail = u64::from(d1 & 0xFFF0);
    let sys_size_bytes = sys_big
        .checked_add(sys_tail)
        .ok_or_else(|| bad("system segment size overflow".to_owned()))?;
    let gfx_size_bytes = gfx_big
        .checked_add(gfx_tail)
        .ok_or_else(|| bad("graphics segment size overflow".to_owned()))?;

    if sys_size_bytes == 0 && gfx_size_bytes == 0 {
        return Err(bad("both system and graphics segment sizes are 0".to_owned()));
    }
    if sys_size_bytes > MAX_RSC8_SYS_BYTES {
        return Err(bad(format!(
            "system segment size {sys_size_bytes} exceeds cap ({MAX_RSC8_SYS_BYTES})"
        )));
    }
    if gfx_size_bytes > MAX_RSC8_GFX_BYTES {
        return Err(bad(format!(
            "graphics segment size {gfx_size_bytes} exceeds cap ({MAX_RSC8_GFX_BYTES})"
        )));
    }

    let sys_chunk_count = u8::from(sys_big > 0) + u8::from(sys_tail > 0);
    let gfx_chunk_count = u8::from(gfx_big > 0) + u8::from(gfx_tail > 0);
    let total_chunks = usize::from(sys_chunk_count) + usize::from(gfx_chunk_count);
    let payload_len = bytes.len() - 16;
    if payload_len == 0 {
        return Err(bad("missing RSC8 payload after 16-byte header".to_owned()));
    }

    let uncompressed_total = sys_size_bytes
        .checked_add(gfx_size_bytes)
        .ok_or_else(|| bad("combined RSC8 segment size overflow".to_owned()))?;

    let looks_zlib = bytes.len() >= 18
        && bytes[16] == 0x78
        && (((u16::from(bytes[16]) << 8) | u16::from(bytes[17])) % 31 == 0);
    let matches_uncompressed = 16u64
        .checked_add(uncompressed_total)
        .is_some_and(|need| (bytes.len() as u64) >= need);

    let zlib_compressed = if looks_zlib && !matches_uncompressed {
        // Every non-empty zlib stream has at least a 2-byte header + 4-byte Adler32 trailer.
        let min_zlib_payload = total_chunks.saturating_mul(6);
        if payload_len < min_zlib_payload {
            return Err(bad(format!(
                "truncated zlib-compressed RSC8 payload ({payload_len} bytes, need >= {min_zlib_payload} for {total_chunks} chunks)"
            )));
        }
        // Guard against extreme decompression-bomb header claims from tiny buffers.
        let max_inflated = (payload_len as u64)
            .saturating_mul(1024)
            .max(256 * 1024);
        if uncompressed_total > max_inflated {
            return Err(bad(format!(
                "implausible RSC8 compressed expansion ({payload_len} B payload claiming {uncompressed_total} B)"
            )));
        }
        true
    } else if !matches_uncompressed {
        return Err(bad(format!(
            "truncated uncompressed RSC8 payload ({} bytes, need >= {})",
            bytes.len(),
            16u64.saturating_add(uncompressed_total)
        )));
    } else {
        false
    };

    // Graphics segment maps directly into GPU VRAM (vertex/index buffers, embedded textures).
    let estimated_vram_bytes = gfx_size_bytes;
    let _ = config;

    Ok(Rsc8HeaderInfo {
        kind,
        version,
        flags,
        sys_size_bytes,
        gfx_size_bytes,
        sys_chunk_count,
        gfx_chunk_count,
        zlib_compressed,
        estimated_vram_bytes,
    })
}

/// Validates a RAGE9 `.ttpf` (`RDS5` + `ETPF`) texture pool container header:
/// - Rejects smuggled executable/shader magic bytes
/// - Parses and bounds-checks the `RDS5` container header, virtual-space tag (`0x16`), and
///   monotonic chunk table (codecs `0..=8`, physical ranges within buffer)
/// - Parses the `ETPF` index header (magic, version/flags byte-5 bit 1, texture count `<= 65,535`),
///   validates every 16-byte texture record (dimensions against `max_diffuse_dim`/`max_normal_dim`,
///   mip count, DXGI format, depth, virtual page bounds), and verifies strictly ascending sorted
///   64-bit asset keys
/// - Computes a conservative VRAM footprint estimate (4 KiB page-aligned texture mip sum vs pool
///   virtual data size).
pub fn validate_ttpf_header(
    path: &str,
    bytes: &[u8],
    config: &AssetBudgetConfig,
) -> Result<TtpfHeaderInfo, AssetValidationError> {
    reject_forbidden_magic(path, bytes)?;
    let bad = |reason: String| AssetValidationError::InvalidTtpfHeader {
        path: path.to_owned(),
        reason,
    };

    if bytes.len() < 32 {
        return Err(bad(format!(
            "buffer too small ({} bytes, need >= 32)",
            bytes.len()
        )));
    }
    if &bytes[0..4] != RDS5_MAGIC {
        return Err(bad("missing 'RDS5' magic".to_owned()));
    }

    let entry_count =
        read_le_u32(bytes, 4).ok_or_else(|| bad("truncated RDS5 entry_count".to_owned()))? as usize;
    if !(2..=MAX_TTPF_CHUNKS).contains(&entry_count) {
        return Err(bad(format!(
            "RDS5 entry_count {entry_count} outside 2..={MAX_TTPF_CHUNKS}"
        )));
    }

    let vspace_q =
        read_le_u64(bytes, 8).ok_or_else(|| bad("truncated RDS5 virtual_size".to_owned()))?;
    let top_byte = (vspace_q >> 56) as u8;
    if top_byte != RDS5_VSPACE_TOP_BYTE {
        return Err(bad(format!(
            "unexpected RDS5 virtual-space top byte 0x{top_byte:02x} (expected 0x{RDS5_VSPACE_TOP_BYTE:02x})"
        )));
    }
    let virtual_size = vspace_q & ((1u64 << 56) - 1);
    if virtual_size == 0 || virtual_size > MAX_TTPF_VIRTUAL_BYTES {
        return Err(bad(format!(
            "RDS5 virtual_size {virtual_size} outside 1..={MAX_TTPF_VIRTUAL_BYTES}"
        )));
    }

    let table_bytes = entry_count
        .checked_mul(8)
        .ok_or_else(|| bad("RDS5 chunk table size overflow".to_owned()))?;
    let table_end = 16usize
        .checked_add(table_bytes)
        .ok_or_else(|| bad("RDS5 chunk table end overflow".to_owned()))?;
    if table_end > bytes.len() {
        return Err(bad(format!(
            "truncated RDS5 chunk table ({} bytes, need >= {table_end})",
            bytes.len()
        )));
    }

    let mut prev_phys: u64 = 0;
    let mut prev_virt: u64 = 0;
    let mut prev_pad: u64 = 0;
    let mut first_data_virt: u64 = 0;
    for i in 0..entry_count {
        let off = 16 + i * 8;
        let word = read_le_u64(bytes, off).ok_or_else(|| bad("truncated RDS5 entry".to_owned()))?;
        let phys_offset = (word & 0x03FF_FFFF) * 256;
        let codec = ((word >> 26) & 0xF) as u8;
        let virt_offset = ((word >> 30) & 0x003F_FFFF) * 4096;
        let padding = (word >> 52) & 0xFFF;
        if codec > 8 {
            return Err(bad(format!(
                "unsupported RDS5 chunk[{i}] codec {codec} (expected 0..=8)"
            )));
        }
        if i == 1 {
            first_data_virt = virt_offset;
        }
        if i > 0 {
            if virt_offset < prev_virt || phys_offset < prev_phys {
                return Err(bad(format!(
                    "RDS5 chunk[{i}] offsets not monotonic (prev phys={prev_phys:#x}/virt={prev_virt:#x}, curr phys={phys_offset:#x}/virt={virt_offset:#x})"
                )));
            }
            let min_next_phys = prev_phys
                .checked_add(prev_pad)
                .ok_or_else(|| bad("RDS5 chunk physical padding overflow".to_owned()))?;
            if phys_offset < min_next_phys || phys_offset > bytes.len() as u64 {
                return Err(bad(format!(
                    "RDS5 chunk[{}] physical range [{prev_phys:#x}..{phys_offset:#x}] (pad {prev_pad}) out of bounds (file len={})",
                    i - 1,
                    bytes.len()
                )));
            }
        }
        if virt_offset > virtual_size {
            return Err(bad(format!(
                "RDS5 chunk[{i}] virtual offset {virt_offset:#x} exceeds virtual_size {virtual_size:#x}"
            )));
        }
        prev_phys = phys_offset;
        prev_virt = virt_offset;
        prev_pad = padding;
    }

    let raw_etpf_off = (entry_count - 1)
        .checked_mul(8)
        .and_then(|v| v.checked_add(0x18))
        .ok_or_else(|| bad("ETPF offset overflow".to_owned()))?;
    let etpf_offset =
        align_up_usize(raw_etpf_off, 0x100).ok_or_else(|| bad("ETPF align overflow".to_owned()))?;
    let etpf_hdr_end = etpf_offset
        .checked_add(16)
        .ok_or_else(|| bad("ETPF header end overflow".to_owned()))?;
    if etpf_hdr_end > bytes.len() {
        return Err(bad(format!(
            "ETPF header offset {etpf_offset:#x} out of bounds (file len={})",
            bytes.len()
        )));
    }
    if &bytes[etpf_offset..etpf_offset + 4] != ETPF_MAGIC {
        return Err(bad(format!(
            "missing 'ETPF' magic at offset {etpf_offset:#x}"
        )));
    }

    let etpf_flags = read_le_u32(bytes, etpf_offset + 4)
        .ok_or_else(|| bad("truncated ETPF flags".to_owned()))?;
    if ((etpf_flags >> 8) & 0x2) == 0 {
        return Err(bad(format!(
            "ETPF byte-5 flag bit 1 not set (flags={etpf_flags:#x})"
        )));
    }
    let tex_count = read_le_u32(bytes, etpf_offset + 8)
        .ok_or_else(|| bad("truncated ETPF texture count".to_owned()))? as usize;
    if tex_count > MAX_TTPF_TEXTURES_PER_POOL {
        return Err(bad(format!(
            "ETPF texture count {tex_count} exceeds engine limit ({MAX_TTPF_TEXTURES_PER_POOL})"
        )));
    }

    let records_bytes = tex_count
        .checked_mul(16)
        .ok_or_else(|| bad("ETPF records size overflow".to_owned()))?;
    let keys_bytes = tex_count
        .checked_mul(8)
        .ok_or_else(|| bad("ETPF keys size overflow".to_owned()))?;
    let records_start = etpf_hdr_end;
    let keys_start = records_start
        .checked_add(records_bytes)
        .ok_or_else(|| bad("ETPF keys start overflow".to_owned()))?;
    let keys_end = keys_start
        .checked_add(keys_bytes)
        .ok_or_else(|| bad("ETPF keys end overflow".to_owned()))?;
    if keys_end > bytes.len() {
        return Err(bad(format!(
            "ETPF records/keys truncated (need >= {keys_end} bytes, got {})",
            bytes.len()
        )));
    }

    let mut max_w = 0u32;
    let mut max_h = 0u32;
    let mut tex_vram_sum = 0u64;

    for i in 0..tex_count {
        let off = records_start + i * 16;
        let a = read_le_u32(bytes, off).ok_or_else(|| bad("truncated ETPF record".to_owned()))?;
        let b =
            read_le_u32(bytes, off + 4).ok_or_else(|| bad("truncated ETPF record".to_owned()))?;
        let c =
            read_le_u32(bytes, off + 8).ok_or_else(|| bad("truncated ETPF record".to_owned()))?;

        let width = (a & 0x3FFF) + 1;
        let height = ((a >> 14) & 0x3FFF) + 1;
        let mips_packed = (a >> 28) & 0xF;
        let non_tail = b & 0x7;
        let total_mips = mips_packed + non_tail;
        let dxgi_code = (b >> 3) & 0x7F;
        let depth = ((b >> 10) & 0x7FF) + 1;
        let virt_page = c & 0x001F_FFFF;
        let virt_off = u64::from(virt_page) * 4096;

        let Some(fmt) = parse_dxgi_format(dxgi_code) else {
            return Err(bad(format!(
                "ETPF texture[{i}] has unsupported DXGI format {dxgi_code}"
            )));
        };

        let (max_dim, kind_label) = if fmt == DdsFormat::Bc5 {
            (config.max_normal_dim, "normal")
        } else {
            (config.max_diffuse_dim, "diffuse")
        };
        if width > max_dim || height > max_dim {
            return Err(AssetValidationError::TextureDimensionsExceeded {
                path: path.to_owned(),
                kind: kind_label,
                width,
                height,
                max_dim,
            });
        }

        let max_possible_mips = 32 - width.max(height).leading_zeros();
        if total_mips == 0 || total_mips > max_possible_mips {
            return Err(bad(format!(
                "ETPF texture[{i}] mip count {total_mips} outside 1..={max_possible_mips} for {width}x{height}"
            )));
        }
        if depth == 0 || depth > MAX_DDS_LAYERS {
            return Err(bad(format!(
                "ETPF texture[{i}] depth {depth} outside 1..={MAX_DDS_LAYERS}"
            )));
        }
        if virt_off >= virtual_size {
            return Err(bad(format!(
                "ETPF texture[{i}] virtual offset {virt_off:#x} out of pool bounds ({virtual_size:#x})"
            )));
        }

        let surface_bytes = estimate_dds_vram_bytes_3d(width, height, depth, total_mips, fmt)
            .and_then(|v| align_up_u64(v, 4096))
            .ok_or_else(|| bad(format!("ETPF texture[{i}] VRAM estimate overflow")))?;
        tex_vram_sum = tex_vram_sum
            .checked_add(surface_bytes)
            .ok_or_else(|| bad("ETPF cumulative VRAM estimate overflow".to_owned()))?;
        max_w = max_w.max(width);
        max_h = max_h.max(height);
    }

    // Verify strictly ascending unique 64-bit asset keys (required by RAGE9 binary search).
    let mut prev_key = 0u64;
    for i in 0..tex_count {
        let off = keys_start + i * 8;
        let key = read_le_u64(bytes, off).ok_or_else(|| bad("truncated ETPF key".to_owned()))?;
        if i > 0 && key <= prev_key {
            return Err(bad(format!(
                "ETPF asset keys not strictly ascending at index {i} (prev={prev_key:#x}, curr={key:#x})"
            )));
        }
        prev_key = key;
    }

    let data_virtual_bytes = if entry_count > 2 {
        virtual_size.saturating_sub(first_data_virt)
    } else {
        0
    };
    let estimated_vram_bytes = tex_vram_sum.max(data_virtual_bytes);

    Ok(TtpfHeaderInfo {
        chunk_count: entry_count as u32,
        texture_count: tex_count as u32,
        virtual_size_bytes: virtual_size,
        max_texture_width: max_w,
        max_texture_height: max_h,
        estimated_vram_bytes,
    })
}

/// Estimates VRAM bytes of one layer of a (possibly volume) DDS texture across its mip chain;
/// each mip's depth halves like its width/height. Overflow-checked.
fn estimate_dds_vram_bytes_3d(
    width: u32,
    height: u32,
    depth: u32,
    mip_count: u32,
    format: DdsFormat,
) -> Option<u64> {
    let mut total: u64 = 0;
    for i in 0..mip_count.max(1).min(32) {
        let slice = estimate_dds_vram_bytes((width >> i).max(1), (height >> i).max(1), 1, format)?;
        total = total.checked_add(slice.checked_mul(u64::from((depth >> i).max(1)))?)?;
    }
    Some(total)
}

/// Estimates total GPU VRAM footprint in bytes for a 2D DDS texture across its mip chain.
pub fn estimate_dds_vram_bytes(
    width: u32,
    height: u32,
    mip_count: u32,
    format: DdsFormat,
) -> Option<u64> {
    let mut total: u64 = 0;
    let mut w = u64::from(width);
    let mut h = u64::from(height);
    // A u32 dimension has at most 32 mip levels; never loop on an attacker-sized count.
    for _ in 0..mip_count.clamp(1, 32) {
        let level_bytes = match format.bc_block_bytes() {
            Some(block_bytes) => {
                let bw = w.div_ceil(4).max(1);
                let bh = h.div_ceil(4).max(1);
                bw.checked_mul(bh)?.checked_mul(block_bytes)?
            }
            None => {
                let DdsFormat::Uncompressed { bytes_per_pixel } = format else {
                    return None;
                };
                w.checked_mul(h)?.checked_mul(u64::from(bytes_per_pixel))?
            }
        };
        total = total.checked_add(level_bytes)?;
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    Some(total)
}

/// Validates an OGG (`OggS`) container page header.
pub fn validate_ogg_header(
    path: &str,
    bytes: &[u8],
) -> Result<AudioHeaderInfo, AssetValidationError> {
    reject_forbidden_magic(path, bytes)?;
    if bytes.len() < 27 {
        return Err(AssetValidationError::InvalidOggHeader {
            path: path.to_owned(),
            reason: format!("buffer too small ({} bytes, need >= 27)", bytes.len()),
        });
    }
    if &bytes[0..4] != OGG_MAGIC {
        return Err(AssetValidationError::InvalidOggHeader {
            path: path.to_owned(),
            reason: "missing 'OggS' magic".to_owned(),
        });
    }
    let stream_version = bytes[4];
    if stream_version != 0 {
        return Err(AssetValidationError::InvalidOggHeader {
            path: path.to_owned(),
            reason: format!("unsupported OGG stream_structure_version {stream_version}"),
        });
    }
    let header_type = bytes[5];
    let page_segments = bytes[26];
    let min_len = 27usize + usize::from(page_segments);
    if bytes.len() < min_len {
        return Err(AssetValidationError::InvalidOggHeader {
            path: path.to_owned(),
            reason: format!(
                "truncated OGG segment table (got {} bytes, need >= {min_len})",
                bytes.len()
            ),
        });
    }
    Ok(AudioHeaderInfo::Ogg {
        stream_version,
        header_type,
        page_segments,
    })
}

/// Validates a WAV (`RIFF....WAVE`) container header including `fmt ` and `data` chunks.
pub fn validate_wav_header(
    path: &str,
    bytes: &[u8],
) -> Result<AudioHeaderInfo, AssetValidationError> {
    reject_forbidden_magic(path, bytes)?;
    if bytes.len() < 44 {
        return Err(AssetValidationError::InvalidWavHeader {
            path: path.to_owned(),
            reason: format!("buffer too small ({} bytes, need >= 44)", bytes.len()),
        });
    }
    if &bytes[0..4] != RIFF_MAGIC || &bytes[8..12] != WAVE_MAGIC {
        return Err(AssetValidationError::InvalidWavHeader {
            path: path.to_owned(),
            reason: "missing 'RIFF....WAVE' header".to_owned(),
        });
    }

    let mut offset = 12usize;
    let mut fmt_parsed: Option<(u16, u16, u32, u16)> = None;
    let mut data_bytes: Option<u32> = None;
    let mut chunks_seen = 0usize;

    while offset + 8 <= bytes.len() && chunks_seen < 64 {
        chunks_seen += 1;
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]);
        let payload_start = offset + 8;
        let payload_end = payload_start.saturating_add(chunk_size as usize);

        if chunk_id == b"fmt " {
            if chunk_size < 16 || payload_start + 16 > bytes.len() {
                return Err(AssetValidationError::InvalidWavHeader {
                    path: path.to_owned(),
                    reason: "truncated 'fmt ' chunk".to_owned(),
                });
            }
            let audio_format = u16::from_le_bytes([bytes[payload_start], bytes[payload_start + 1]]);
            let channels = u16::from_le_bytes([bytes[payload_start + 2], bytes[payload_start + 3]]);
            let sample_rate_hz = u32::from_le_bytes([
                bytes[payload_start + 4],
                bytes[payload_start + 5],
                bytes[payload_start + 6],
                bytes[payload_start + 7],
            ]);
            let bits_per_sample =
                u16::from_le_bytes([bytes[payload_start + 14], bytes[payload_start + 15]]);

            if !matches!(audio_format, 1 | 3 | 17 | 0xFFFE) {
                return Err(AssetValidationError::InvalidWavHeader {
                    path: path.to_owned(),
                    reason: format!("unsupported WAV audio format tag {audio_format}"),
                });
            }
            if channels == 0 || channels > 8 {
                return Err(AssetValidationError::InvalidWavHeader {
                    path: path.to_owned(),
                    reason: format!("invalid WAV channel count {channels}"),
                });
            }
            if !(8_000..=192_000).contains(&sample_rate_hz) {
                return Err(AssetValidationError::InvalidWavHeader {
                    path: path.to_owned(),
                    reason: format!("out-of-range WAV sample rate {sample_rate_hz} Hz"),
                });
            }
            if !matches!(bits_per_sample, 4 | 8 | 16 | 24 | 32) {
                return Err(AssetValidationError::InvalidWavHeader {
                    path: path.to_owned(),
                    reason: format!("unsupported WAV bits_per_sample {bits_per_sample}"),
                });
            }
            fmt_parsed = Some((audio_format, channels, sample_rate_hz, bits_per_sample));
        } else if chunk_id == b"data" {
            data_bytes = Some(chunk_size);
        }

        if fmt_parsed.is_some() && data_bytes.is_some() {
            break;
        }
        // RIFF chunks are word-aligned (padded to even byte boundary)
        let padded = (chunk_size as usize).saturating_add((chunk_size as usize) & 1);
        offset = match payload_start.checked_add(padded) {
            Some(next) if next > offset => next,
            _ => break,
        };
        let _ = payload_end;
    }

    let Some((audio_format, channels, sample_rate_hz, bits_per_sample)) = fmt_parsed else {
        return Err(AssetValidationError::InvalidWavHeader {
            path: path.to_owned(),
            reason: "missing 'fmt ' chunk".to_owned(),
        });
    };
    let Some(data_bytes) = data_bytes else {
        return Err(AssetValidationError::InvalidWavHeader {
            path: path.to_owned(),
            reason: "missing 'data' chunk".to_owned(),
        });
    };

    Ok(AudioHeaderInfo::Wav {
        audio_format,
        channels,
        sample_rate_hz,
        bits_per_sample,
        data_bytes,
    })
}

/// Validates a single streamable asset binary before VFS mount against path safety, forbidden
/// magic smuggling, container header integrity (DDS/OGG/WAV), and single-asset VRAM budget.
pub fn validate_stream_asset(
    resource: &str,
    virtual_path: &str,
    bytes: &[u8],
    config: &AssetBudgetConfig,
) -> Result<ValidatedAssetReport, AssetValidationError> {
    let normalized = validate_asset_path(virtual_path)?;
    reject_forbidden_magic(&normalized, bytes)?;

    let ext = normalized
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    let (dds, audio, rsc8, ttpf, estimated_vram_bytes) = match ext.as_str() {
        "dds" => {
            let info = validate_dds_header(&normalized, bytes, None, config)?;
            (Some(info), None, None, None, info.estimated_vram_bytes)
        }
        "ogg" => {
            let info = validate_ogg_header(&normalized, bytes)?;
            (None, Some(info), None, None, 0)
        }
        "wav" => {
            let info = validate_wav_header(&normalized, bytes)?;
            (None, Some(info), None, None, 0)
        }
        "ttpf" => {
            let info = validate_ttpf_header(&normalized, bytes, config)?;
            (None, None, None, Some(info), info.estimated_vram_bytes)
        }
        "zdr" | "ztd" | "zbn" | "zmap" | "ztyp" | "zft" | "zdd" | "zvr" | "zmt" | "zld" | "znv"
        | "zcd" | "zpt" => {
            let info = validate_rsc8_header(&normalized, bytes, config)?;
            (None, None, Some(info), None, info.estimated_vram_bytes)
        }
        _ => (None, None, None, None, 0),
    };

    let budget_bytes = config.max_vram_bytes();
    if estimated_vram_bytes > budget_bytes {
        return Err(AssetValidationError::VramBudgetExceeded {
            resource: resource.to_owned(),
            projected_bytes: estimated_vram_bytes,
            budget_bytes,
        });
    }

    Ok(ValidatedAssetReport {
        normalized_path: normalized,
        estimated_vram_bytes,
        dds,
        audio,
        rsc8,
        ttpf,
    })
}

/// Tracks cumulative streaming VRAM usage per resource against `AssetBudgetConfig::max_stream_vram_mb`.
#[derive(Clone, Debug, Default)]
pub struct ResourceVramBudgetTracker {
    config: AssetBudgetConfig,
    used_by_resource: HashMap<String, u64>,
}

impl ResourceVramBudgetTracker {
    pub fn new(config: AssetBudgetConfig) -> Self {
        Self {
            config,
            used_by_resource: HashMap::new(),
        }
    }

    /// Validates an asset and reserves its estimated VRAM footprint against `resource`'s budget.
    pub fn validate_and_reserve(
        &mut self,
        resource: &str,
        virtual_path: &str,
        bytes: &[u8],
    ) -> Result<ValidatedAssetReport, AssetValidationError> {
        let report = validate_stream_asset(resource, virtual_path, bytes, &self.config)?;
        let current = self.used_by_resource.get(resource).copied().unwrap_or(0);
        let projected = current.saturating_add(report.estimated_vram_bytes);
        let budget = self.config.max_vram_bytes();
        if projected > budget {
            return Err(AssetValidationError::VramBudgetExceeded {
                resource: resource.to_owned(),
                projected_bytes: projected,
                budget_bytes: budget,
            });
        }
        self.used_by_resource.insert(resource.to_owned(), projected);
        Ok(report)
    }

    /// Returns total reserved VRAM bytes for `resource`.
    pub fn used_vram_bytes(&self, resource: &str) -> u64 {
        self.used_by_resource.get(resource).copied().unwrap_or(0)
    }

    /// Releases all tracked VRAM for an unmounted resource.
    pub fn release_resource(&mut self, resource: &str) {
        self.used_by_resource.remove(resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_macho_magics_and_additional_executable_extensions() {
        let cfg = AssetBudgetConfig::default();
        for ext in ["so", "dylib", "sh", "vbs", "hta", "lnk"] {
            let path = format!("stream/evil.{ext}");
            let err = validate_stream_asset("res", &path, b"dummy", &cfg).unwrap_err();
            assert!(
                matches!(err, AssetValidationError::ForbiddenExtension(_)),
                "expected ForbiddenExtension for .{ext}, got {err:?}"
            );
        }

        for magic in [
            [0xFE, 0xED, 0xFA, 0xCE],
            [0xFE, 0xED, 0xFA, 0xCF],
            [0xCE, 0xFA, 0xED, 0xFE],
            [0xCF, 0xFA, 0xED, 0xFE],
            [0xCA, 0xFE, 0xBA, 0xBE],
        ] {
            let mut buf = Vec::from(magic);
            buf.extend_from_slice(&[0u8; 128]);
            let err = validate_stream_asset("res", "stream/tex.dds", &buf, &cfg).unwrap_err();
            assert_eq!(
                err,
                AssetValidationError::ForbiddenMagicBytes {
                    path: "stream/tex.dds".to_owned(),
                    magic: "Mach-O",
                }
            );
        }
    }
}

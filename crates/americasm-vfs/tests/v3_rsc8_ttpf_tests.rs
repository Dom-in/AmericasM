//! AmericasM V3.0 — RAGE9 RSC8 (`.zdr`/`.ztd`/`.zbn`/`.zmap`/`.ztyp`) and `.ttpf` (`RDS5`+`ETPF`)
//! binary header parser, VRAM footprint budget enforcement, and fuzz-style malformed buffer tests.

#![forbid(unsafe_code)]

use americasm_vfs::{
    AssetBudgetConfig, AssetValidationError, ETPF_MAGIC, RDS5_MAGIC, RSC8_FLAG_UNENCRYPTED,
    RSC8_MAGIC, ResourceVramBudgetTracker, Rsc8ResourceKind, validate_rsc8_header,
    validate_stream_asset, validate_ttpf_header,
};

/// Builds a valid uncompressed loose RAGE9 `RSC8` buffer (`[16B hdr][sys][gfx]`).
fn build_valid_rsc8_uncompressed(version: u8, sys_size: usize, gfx_size: usize) -> Vec<u8> {
    assert_eq!(sys_size % 16, 0);
    assert_eq!(gfx_size % 16, 0);
    let sys_big = (sys_size & 0x7FFF_0000) as u32;
    let sys_tail = (sys_size & 0xFFF0) as u32;
    let gfx_big = (gfx_size & 0xFFFF_0000) as u32;
    let gfx_tail = (gfx_size & 0xFFF0) as u32;
    let d0 = sys_big | sys_tail | u32::from((version >> 4) & 0xF);
    let d1 = gfx_big | gfx_tail | u32::from(version & 0xF);

    let mut out = Vec::with_capacity(16 + sys_size + gfx_size);
    out.extend_from_slice(RSC8_MAGIC);
    let ver_word = (u32::from(RSC8_FLAG_UNENCRYPTED) << 8) | u32::from(version);
    out.extend_from_slice(&ver_word.to_le_bytes());
    out.extend_from_slice(&d0.to_le_bytes());
    out.extend_from_slice(&d1.to_le_bytes());
    out.resize(16 + sys_size + gfx_size, 0x22);
    out
}

/// Builds a valid zlib-framed RAGE9 `RSC8` header with a realistic payload stub.
fn build_valid_rsc8_zlib(version: u8, sys_size: usize, gfx_size: usize, payload_len: usize) -> Vec<u8> {
    let mut buf = build_valid_rsc8_uncompressed(version, sys_size, gfx_size);
    buf.truncate(16);
    // Valid RFC 1950 zlib header: 0x78 0x9C (0x789C % 31 == 0)
    buf.push(0x78);
    buf.push(0x9C);
    buf.resize(16 + payload_len.max(16), 0x33);
    buf
}

fn encode_rds5_chunk(phys_offset: u64, codec: u8, virt_offset: u64, padding: u16) -> u64 {
    (phys_offset / 256)
        | (u64::from(codec & 0xF) << 26)
        | ((virt_offset / 4096) << 30)
        | (u64::from(padding & 0xFFF) << 52)
}

fn encode_etpf_record(
    width: u32,
    height: u32,
    mips_packed: u8,
    non_tail: u8,
    dxgi: u8,
    depth: u16,
    virt_page: u32,
) -> [u8; 16] {
    let a = (width - 1) | ((height - 1) << 14) | (u32::from(mips_packed & 0xF) << 28);
    let b = u32::from(non_tail & 0x7)
        | (u32::from(dxgi & 0x7F) << 3)
        | (u32::from((depth - 1) & 0x7FF) << 10)
        | (1u32 << 21) // dimension = 2D
        | (1u32 << 23); // tile mode
    let c = virt_page & 0x001F_FFFF;
    let d = 0u32;
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a.to_le_bytes());
    out[4..8].copy_from_slice(&b.to_le_bytes());
    out[8..12].copy_from_slice(&c.to_le_bytes());
    out[12..16].copy_from_slice(&d.to_le_bytes());
    out
}

/// Builds a structurally valid RAGE9 `.ttpf` (`RDS5` + `ETPF`) texture pool buffer.
fn build_valid_ttpf(textures: &[(u64, u32, u32, u8, u8)]) -> Vec<u8> {
    // 3 entries: [0] ETPF index chunk, [1] texture data chunk, [2] sentinel
    let entry_count = 3usize;
    let etpf_offset = 0x100usize; // align_up(0x18 + 2*8, 0x100) = 0x100
    let etpf_len = 16 + textures.len() * 16 + textures.len() * 8;
    let data_phys = (etpf_offset + etpf_len).next_multiple_of(256);
    let data_chunk_phys_len = 4096usize;
    let total_file_len = data_phys + data_chunk_phys_len;

    let index_virt_bytes = 4096u64;
    let data_virt_bytes = 64 * 1024u64;
    let virtual_size = index_virt_bytes + data_virt_bytes;

    let mut buf = vec![0u8; total_file_len];
    buf[0..4].copy_from_slice(RDS5_MAGIC);
    buf[4..8].copy_from_slice(&(entry_count as u32).to_le_bytes());
    let vspace_q = virtual_size | (0x16u64 << 56);
    buf[8..16].copy_from_slice(&vspace_q.to_le_bytes());

    let c0 = encode_rds5_chunk(etpf_offset as u64, 0, 0, 0);
    let c1 = encode_rds5_chunk(data_phys as u64, 8, index_virt_bytes, 0);
    let c2 = encode_rds5_chunk(total_file_len as u64, 0, virtual_size, 0);
    buf[16..24].copy_from_slice(&c0.to_le_bytes());
    buf[24..32].copy_from_slice(&c1.to_le_bytes());
    buf[32..40].copy_from_slice(&c2.to_le_bytes());

    // Inner ETPF header at 0x100
    buf[etpf_offset..etpf_offset + 4].copy_from_slice(ETPF_MAGIC);
    buf[etpf_offset + 4..etpf_offset + 8].copy_from_slice(&0x027Au32.to_le_bytes());
    buf[etpf_offset + 8..etpf_offset + 12].copy_from_slice(&(textures.len() as u32).to_le_bytes());
    buf[etpf_offset + 12..etpf_offset + 16].copy_from_slice(&0u32.to_le_bytes());

    let records_start = etpf_offset + 16;
    let keys_start = records_start + textures.len() * 16;
    for (idx, &(key, w, h, mips, dxgi)) in textures.iter().enumerate() {
        let rec = encode_etpf_record(w, h, mips, 0, dxgi, 1, 1); // virt_page 1 -> 4096
        buf[records_start + idx * 16..records_start + (idx + 1) * 16].copy_from_slice(&rec);
        buf[keys_start + idx * 8..keys_start + (idx + 1) * 8].copy_from_slice(&key.to_le_bytes());
    }

    buf
}

#[test]
fn validates_all_rage9_rsc8_resource_types_and_tracks_vram_budget() {
    let cfg = AssetBudgetConfig {
        max_stream_vram_mb: 16,
        ..AssetBudgetConfig::default()
    };
    let mut tracker = ResourceVramBudgetTracker::new(cfg);

    // 1. Valid `.zdr` (Drawable, v177), uncompressed, 64 KiB sys + 4 MiB gfx.
    let zdr = build_valid_rsc8_uncompressed(177, 65_536, 4 * 1024 * 1024);
    let rep_zdr = tracker
        .validate_and_reserve("props-pack", "stream/props/sign.zdr", &zdr)
        .expect("valid .zdr");
    let info_zdr = rep_zdr.rsc8.expect("rsc8 info");
    assert_eq!(info_zdr.kind, Rsc8ResourceKind::Drawable);
    assert_eq!(info_zdr.version, 177);
    assert_eq!(info_zdr.sys_size_bytes, 65_536);
    assert_eq!(info_zdr.gfx_size_bytes, 4 * 1024 * 1024);
    assert!(!info_zdr.zlib_compressed);
    assert_eq!(rep_zdr.estimated_vram_bytes, 4 * 1024 * 1024);

    // 2. Valid `.ztd` (TextureDictionary, v3), zlib-compressed, 4 KiB sys + 8 MiB gfx.
    let ztd = build_valid_rsc8_zlib(3, 4_096, 8 * 1024 * 1024, 65_536);
    let rep_ztd = tracker
        .validate_and_reserve("props-pack", "stream/props/sign.ztd", &ztd)
        .expect("valid .ztd");
    let info_ztd = rep_ztd.rsc8.expect("rsc8 info");
    assert_eq!(info_ztd.kind, Rsc8ResourceKind::TextureDictionary);
    assert!(info_ztd.zlib_compressed);
    assert_eq!(rep_ztd.estimated_vram_bytes, 8 * 1024 * 1024);
    assert_eq!(tracker.used_vram_bytes("props-pack"), 12 * 1024 * 1024);

    // 3. Valid `.zbn` (v47), `.ztyp` (0x7A), `.zmap` (any nonzero) with 0 gfx segment.
    let zbn = build_valid_rsc8_uncompressed(47, 16_384, 0);
    let ztyp = build_valid_rsc8_uncompressed(0x7A, 8_192, 0);
    let zmap = build_valid_rsc8_uncompressed(19, 12_288, 0);
    assert_eq!(
        tracker
            .validate_and_reserve("props-pack", "stream/props/sign.zbn", &zbn)
            .unwrap()
            .rsc8
            .unwrap()
            .kind,
        Rsc8ResourceKind::StaticBounds
    );
    assert_eq!(
        tracker
            .validate_and_reserve("props-pack", "stream/props/sign.ztyp", &ztyp)
            .unwrap()
            .rsc8
            .unwrap()
            .kind,
        Rsc8ResourceKind::MapTypes
    );
    assert_eq!(
        tracker
            .validate_and_reserve("props-pack", "stream/props/block.zmap", &zmap)
            .unwrap()
            .rsc8
            .unwrap()
            .kind,
        Rsc8ResourceKind::MapData
    );

    // 4. Another 8 MiB `.ztd` pushes cumulative VRAM from 12 MiB -> 20 MiB > 16 MiB budget -> rejected!
    let err = tracker
        .validate_and_reserve("props-pack", "stream/props/sign2.ztd", &ztd)
        .unwrap_err();
    assert!(matches!(err, AssetValidationError::VramBudgetExceeded { .. }));
}

#[test]
fn rejects_malformed_rsc8_versions_flags_nibbles_truncation_and_smuggled_magic() {
    let cfg = AssetBudgetConfig::default();

    // Wrong version for `.zdr` (expected 177, gave 3)
    let bad_ver = build_valid_rsc8_uncompressed(3, 4_096, 4_096);
    assert!(matches!(
        validate_stream_asset("mod", "stream/bad.zdr", &bad_ver, &cfg),
        Err(AssetValidationError::InvalidRsc8Header { .. })
    ));

    // Wrong flags byte (encrypted / non-0x1F)
    let mut bad_flags = build_valid_rsc8_uncompressed(177, 4_096, 0);
    bad_flags[5] = 0x00;
    assert!(matches!(
        validate_rsc8_header("stream/enc.zdr", &bad_flags, &cfg),
        Err(AssetValidationError::InvalidRsc8Header { .. })
    ));

    // Nibble mismatch between byte +4 and d0/d1 low nibbles
    let mut bad_nibble = build_valid_rsc8_uncompressed(177, 4_096, 0);
    bad_nibble[8] ^= 0x01;
    assert!(matches!(
        validate_rsc8_header("stream/nib.zdr", &bad_nibble, &cfg),
        Err(AssetValidationError::InvalidRsc8Header { .. })
    ));

    // Truncated uncompressed payload
    let mut truncated = build_valid_rsc8_uncompressed(177, 65_536, 65_536);
    truncated.truncate(200);
    assert!(matches!(
        validate_rsc8_header("stream/trunc.zdr", &truncated, &cfg),
        Err(AssetValidationError::InvalidRsc8Header { .. })
    ));

    // Zlib decompression bomb claim (24-byte payload claiming 200 MiB gfx)
    let bomb = build_valid_rsc8_zlib(3, 4_096, 200 * 1024 * 1024, 24);
    assert!(matches!(
        validate_rsc8_header("stream/bomb.ztd", &bomb, &cfg),
        Err(AssetValidationError::InvalidRsc8Header { .. })
    ));

    // Smuggled PE executable renamed to `.zdr`
    let mut fake_pe = vec![0u8; 256];
    fake_pe[0..2].copy_from_slice(b"MZ");
    assert!(matches!(
        validate_stream_asset("mod", "stream/evil.zdr", &fake_pe, &cfg),
        Err(AssetValidationError::ForbiddenMagicBytes { magic: "MZ/PE", .. })
    ));
}

#[test]
fn validates_ttpf_texture_pool_dimensions_vram_and_rejects_malformed_claims() {
    let cfg = AssetBudgetConfig {
        max_stream_vram_mb: 8,
        ..AssetBudgetConfig::default()
    };
    let mut tracker = ResourceVramBudgetTracker::new(cfg);

    // 1. Valid `.ttpf` with two textures: 1024x1024 BC7 (DXGI 98 = 1 MiB) + 1024x1024 BC5 normal (DXGI 83 = 1 MiB).
    let valid = build_valid_ttpf(&[
        (0x1111_2222_3333_4444, 1024, 1024, 1, 98),
        (0x5555_6666_7777_8888, 1024, 1024, 1, 83),
    ]);
    let report = tracker
        .validate_and_reserve("car-pack", "stream/cars/livery.ttpf", &valid)
        .expect("valid .ttpf");
    let info = report.ttpf.expect("ttpf info");
    assert_eq!(info.texture_count, 2);
    assert_eq!(info.max_texture_width, 1024);
    assert_eq!(info.max_texture_height, 1024);
    assert_eq!(report.estimated_vram_bytes, 2 * 1024 * 1024);

    // 2. Oversized 8192x8192 diffuse claim -> TextureDimensionsExceeded!
    let huge_diff = build_valid_ttpf(&[(0x100, 8192, 8192, 1, 98)]);
    assert!(matches!(
        validate_ttpf_header("stream/cars/huge.ttpf", &huge_diff, &cfg),
        Err(AssetValidationError::TextureDimensionsExceeded {
            kind: "diffuse",
            width: 8192,
            height: 8192,
            max_dim: 4096,
            ..
        })
    ));

    // 3. Oversized 4096x4096 BC5 normal map claim -> TextureDimensionsExceeded (cap 2048)!
    let huge_nrm = build_valid_ttpf(&[(0x100, 4096, 4096, 1, 83)]);
    assert!(matches!(
        validate_ttpf_header("stream/cars/nrm.ttpf", &huge_nrm, &cfg),
        Err(AssetValidationError::TextureDimensionsExceeded {
            kind: "normal",
            max_dim: 2048,
            ..
        })
    ));

    // 4. Unsorted / duplicate 64-bit asset keys -> InvalidTtpfHeader!
    let unsorted = build_valid_ttpf(&[
        (0x9999, 512, 512, 1, 71),
        (0x1111, 512, 512, 1, 71),
    ]);
    assert!(matches!(
        validate_ttpf_header("stream/cars/unsorted.ttpf", &unsorted, &cfg),
        Err(AssetValidationError::InvalidTtpfHeader { .. })
    ));

    // 5. Pool exceeding cumulative 8 MiB VRAM budget (4096x4096 BC7 = 16 MiB) -> VramBudgetExceeded!
    let over_budget = build_valid_ttpf(&[(0xABCD, 4096, 4096, 1, 98)]);
    assert!(matches!(
        tracker.validate_and_reserve("car-pack", "stream/cars/heavy.ttpf", &over_budget),
        Err(AssetValidationError::VramBudgetExceeded { .. })
    ));
}

#[test]
fn fuzz_style_malformed_rsc8_and_ttpf_buffers_never_panic() {
    let cfg = AssetBudgetConfig::default();

    // Deterministic PRNG generating 1,000 mutated / truncated / extreme-field buffers.
    let mut seed: u64 = 0xDEAD_BEEF_CAFE_BABE;
    let mut next_u8 = || -> u8 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 56) as u8
    };

    let base_rsc8 = build_valid_rsc8_uncompressed(177, 4_096, 4_096);
    let base_ttpf = build_valid_ttpf(&[(0x1000, 512, 512, 1, 98)]);

    // Prefix truncations of every length up to header/table boundaries.
    for len in 0..=base_rsc8.len().min(64) {
        let _ = validate_rsc8_header("stream/fuzz.zdr", &base_rsc8[..len], &cfg);
    }
    for len in 0..=base_ttpf.len().min(320) {
        let _ = validate_ttpf_header("stream/fuzz.ttpf", &base_ttpf[..len], &cfg);
    }

    // Random mutations + all-0xFF / all-0x00 adversarial buffers.
    for case in 0..500 {
        let mut r_buf = base_rsc8.clone();
        let mut t_buf = base_ttpf.clone();
        for _ in 0..4 {
            let ri = (next_u8() as usize) % r_buf.len();
            r_buf[ri] ^= next_u8();
            let ti = (next_u8() as usize) % t_buf.len().min(320);
            t_buf[ti] ^= next_u8();
        }
        if case % 5 == 0 {
            r_buf.truncate((next_u8() as usize) % r_buf.len());
            t_buf.truncate((next_u8() as usize) % t_buf.len());
        }
        let _ = validate_stream_asset("fuzz", "stream/fuzz.zdr", &r_buf, &cfg);
        let _ = validate_stream_asset("fuzz", "stream/fuzz.ttpf", &t_buf, &cfg);
    }

    let ff = vec![0xFFu8; 512];
    let zz = vec![0x00u8; 512];
    assert!(validate_rsc8_header("stream/ff.zdr", &ff, &cfg).is_err());
    assert!(validate_rsc8_header("stream/zz.zdr", &zz, &cfg).is_err());
    assert!(validate_ttpf_header("stream/ff.ttpf", &ff, &cfg).is_err());
    assert!(validate_ttpf_header("stream/zz.ttpf", &zz, &cfg).is_err());
}

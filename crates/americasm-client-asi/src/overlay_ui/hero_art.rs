//! High-color cached hero artwork decoder and scrimmed surface cache for the in-game
//! Startup Browser, Server Inspector Drawer, and Cinematic Loading Screen.
//!
//! Decodes the shared `hero.jpg` artwork ONCE via Windows GDI+ (`gdiplus.dll`, zero extra
//! crate dependencies; bilinear `causeway.pal8` fallback on non-Windows/headless), then
//! bilinearly scales and bakes smooth dark readability scrims into per-size RGBA8 buffers
//! so steady and animated frames blit with a single scanline memcpy and 0 ms scaling cost.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use super::OverlayCanvas;

/// Embedded high-color hero artwork shared with the Desktop Launcher (1859x846 JPEG).
const HERO_JPG: &[u8] = include_bytes!("../../../../apps/americasm-installer/assets/launcher/hero.jpg");

/// Fallback indexed cover used only when GDI+ decoding is unavailable (e.g. Linux CI).
const FALLBACK_PAL8_W: usize = 880;
const FALLBACK_PAL8_H: usize = 400;
const FALLBACK_PAL8_AREA: usize = FALLBACK_PAL8_W * FALLBACK_PAL8_H;
const FALLBACK_PAL8: &[u8; FALLBACK_PAL8_AREA + 1024] =
    include_bytes!("../../../../assets/causeway.pal8");

/// Decoded full-resolution source hero image (RGBX8 opaque pixels).
pub(crate) struct HeroSource {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

static HERO_SOURCE: OnceLock<HeroSource> = OnceLock::new();

/// Returns the process-global decoded hero image (decoded once on first call).
pub(crate) fn hero_source() -> &'static HeroSource {
    HERO_SOURCE.get_or_init(|| {
        #[cfg(windows)]
        if let Some(src) = decode_jpeg_gdiplus(HERO_JPG) {
            return src;
        }
        decode_fallback_pal8()
    })
}

fn decode_fallback_pal8() -> HeroSource {
    let mut rgba = vec![0u8; FALLBACK_PAL8_AREA * 4];
    for (idx, dst) in rgba.chunks_exact_mut(4).enumerate() {
        let pal_off = FALLBACK_PAL8_AREA + usize::from(FALLBACK_PAL8[idx]) * 4;
        dst[0] = FALLBACK_PAL8[pal_off + 2];
        dst[1] = FALLBACK_PAL8[pal_off + 1];
        dst[2] = FALLBACK_PAL8[pal_off];
        dst[3] = 255;
    }
    HeroSource {
        width: FALLBACK_PAL8_W as u32,
        height: FALLBACK_PAL8_H as u32,
        rgba,
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn decode_jpeg_gdiplus(bytes: &[u8]) -> Option<HeroSource> {
    use core::ffi::c_void;
    use std::ptr::{null, null_mut};
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::core::Interface;
    use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };

    #[repr(C)]
    struct GdiplusStartupInput {
        gdiplus_version: u32,
        debug_event_callback: *const c_void,
        suppress_background_thread: i32,
        suppress_external_codecs: i32,
    }

    #[repr(C)]
    struct GpRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }

    #[repr(C)]
    struct BitmapData {
        width: u32,
        height: u32,
        stride: i32,
        pixel_format: i32,
        scan0: *mut u8,
        reserved: usize,
    }

    type FnStartup = unsafe extern "system" fn(
        *mut usize,
        *const GdiplusStartupInput,
        *mut c_void,
    ) -> i32;
    type FnCreateFromStream = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
    type FnGetDim = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
    type FnLockBits = unsafe extern "system" fn(
        *mut c_void,
        *const GpRect,
        u32,
        i32,
        *mut BitmapData,
    ) -> i32;
    type FnUnlockBits = unsafe extern "system" fn(*mut c_void, *mut BitmapData) -> i32;
    type FnDisposeImage = unsafe extern "system" fn(*mut c_void) -> i32;

    struct GdiPlusApi {
        _token: usize,
        create_from_stream: FnCreateFromStream,
        get_width: FnGetDim,
        get_height: FnGetDim,
        lock_bits: FnLockBits,
        unlock_bits: FnUnlockBits,
        dispose_image: FnDisposeImage,
    }

    static GDIPLUS: OnceLock<Option<GdiPlusApi>> = OnceLock::new();
    let api = GDIPLUS
        .get_or_init(|| unsafe {
            let hmod = LoadLibraryA(c"gdiplus.dll".as_ptr().cast());
            if hmod.is_null() {
                return None;
            }
            let startup: FnStartup =
                std::mem::transmute(GetProcAddress(hmod, c"GdiplusStartup".as_ptr().cast())?);
            let create_from_stream: FnCreateFromStream = std::mem::transmute(GetProcAddress(
                hmod,
                c"GdipCreateBitmapFromStream".as_ptr().cast(),
            )?);
            let get_width: FnGetDim =
                std::mem::transmute(GetProcAddress(hmod, c"GdipGetImageWidth".as_ptr().cast())?);
            let get_height: FnGetDim =
                std::mem::transmute(GetProcAddress(hmod, c"GdipGetImageHeight".as_ptr().cast())?);
            let lock_bits: FnLockBits =
                std::mem::transmute(GetProcAddress(hmod, c"GdipBitmapLockBits".as_ptr().cast())?);
            let unlock_bits: FnUnlockBits = std::mem::transmute(GetProcAddress(
                hmod,
                c"GdipBitmapUnlockBits".as_ptr().cast(),
            )?);
            let dispose_image: FnDisposeImage =
                std::mem::transmute(GetProcAddress(hmod, c"GdipDisposeImage".as_ptr().cast())?);

            let input = GdiplusStartupInput {
                gdiplus_version: 1,
                debug_event_callback: null(),
                suppress_background_thread: 0,
                suppress_external_codecs: 0,
            };
            let mut token: usize = 0;
            if startup(&raw mut token, &raw const input, null_mut()) != 0 {
                return None;
            }
            Some(GdiPlusApi {
                _token: token,
                create_from_stream,
                get_width,
                get_height,
                lock_bits,
                unlock_bits,
                dispose_image,
            })
        })
        .as_ref()?;

    if bytes.is_empty() {
        return None;
    }

    unsafe {
        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if hmem.is_null() {
            return None;
        }
        let locked = GlobalLock(hmem);
        if locked.is_null() {
            let _ = GlobalFree(hmem);
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), locked.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(hmem);

        let stream = match CreateStreamOnHGlobal(
            windows::Win32::Foundation::HGLOBAL(hmem),
            true,
        ) {
            Ok(s) => s,
            Err(_) => {
                let _ = GlobalFree(hmem);
                return None;
            }
        };

        let mut bitmap: *mut c_void = null_mut();
        if (api.create_from_stream)(stream.as_raw(), &raw mut bitmap) != 0 || bitmap.is_null() {
            return None;
        }

        let mut w: u32 = 0;
        let mut h: u32 = 0;
        let dim_ok = (api.get_width)(bitmap, &raw mut w) == 0
            && (api.get_height)(bitmap, &raw mut h) == 0
            && w > 0
            && h > 0
            && w <= 8192
            && h <= 8192;
        if !dim_ok {
            (api.dispose_image)(bitmap);
            return None;
        }

        const IMAGE_LOCK_MODE_READ: u32 = 1;
        const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
        let rect = GpRect {
            x: 0,
            y: 0,
            width: w as i32,
            height: h as i32,
        };
        let mut data = BitmapData {
            width: 0,
            height: 0,
            stride: 0,
            pixel_format: 0,
            scan0: null_mut(),
            reserved: 0,
        };
        if (api.lock_bits)(
            bitmap,
            &raw const rect,
            IMAGE_LOCK_MODE_READ,
            PIXEL_FORMAT_32BPP_ARGB,
            &raw mut data,
        ) != 0
            || data.scan0.is_null()
        {
            (api.dispose_image)(bitmap);
            return None;
        }

        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        let abs_stride = data.stride.unsigned_abs() as usize;
        for row in 0..h as usize {
            let src_ptr = if data.stride >= 0 {
                data.scan0.add(row * abs_stride)
            } else {
                data.scan0.sub(row * abs_stride)
            };
            let src_row = std::slice::from_raw_parts(src_ptr, (w as usize) * 4);
            let dst_row = &mut rgba[row * (w as usize) * 4..(row + 1) * (w as usize) * 4];
            for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                // GDI+ 32bppARGB in little-endian memory is [B, G, R, A].
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }

        let _ = (api.unlock_bits)(bitmap, &raw mut data);
        let _ = (api.dispose_image)(bitmap);
        Some(HeroSource {
            width: w,
            height: h,
            rgba,
        })
    }
}

/// Cache key for pre-scaled, pre-scrimmed RGBA8 hero surfaces.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum HeroSurfaceKind {
    /// Home view rounded cinematic hero card (`radius` baked against `outer_bg`).
    HomeBanner {
        w: u32,
        h: u32,
        radius: u32,
        outer_bg: [u8; 4],
    },
    /// Full-viewport cinematic loading backdrop (top-left `(0,0)` guaranteed == `bg_rgba`).
    LoadingBackdrop {
        w: u32,
        h: u32,
        bg_rgba: [u8; 4],
        accent_rgba: [u8; 4],
    },
    /// Compact banner header inside the Server Inspector slide-over drawer (top corners rounded).
    DrawerBanner {
        w: u32,
        h: u32,
        radius: u32,
        tint_rgba: [u8; 4],
        bottom_bg: [u8; 4],
        outer_bg: [u8; 4],
    },
}

struct CachedSurface {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

const MAX_CACHED_SURFACES: usize = 8;

static SURFACE_CACHE: OnceLock<Mutex<HashMap<HeroSurfaceKind, CachedSurface>>> = OnceLock::new();

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// Computes cover-fit source sampling rectangle `(sx0, sy0, sw, sh)` around `(focal_x, focal_y)`.
fn cover_crop(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    focal_x: f32,
    focal_y: f32,
) -> (f32, f32, f32, f32) {
    let sw = src_w as f32;
    let sh = src_h as f32;
    let dw = dst_w.max(1) as f32;
    let dh = dst_h.max(1) as f32;
    let scale = (dw / sw).max(dh / sh);
    let crop_w = (dw / scale).min(sw);
    let crop_h = (dh / scale).min(sh);
    let sx0 = ((sw - crop_w) * focal_x).clamp(0.0, (sw - crop_w).max(0.0));
    let sy0 = ((sh - crop_h) * focal_y).clamp(0.0, (sh - crop_h).max(0.0));
    (sx0, sy0, crop_w, crop_h)
}

/// Samples `src` at fractional coordinates `(fx, fy)` using bilinear interpolation.
#[inline]
fn sample_bilinear(src: &HeroSource, fx: f32, fy: f32) -> [u8; 3] {
    let max_x = (src.width - 1) as f32;
    let max_y = (src.height - 1) as f32;
    let x = fx.clamp(0.0, max_x);
    let y = fy.clamp(0.0, max_y);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(src.width as usize - 1);
    let y1 = (y0 + 1).min(src.height as usize - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    let stride = src.width as usize * 4;
    let i00 = y0 * stride + x0 * 4;
    let i10 = y0 * stride + x1 * 4;
    let i01 = y1 * stride + x0 * 4;
    let i11 = y1 * stride + x1 * 4;

    let p = &src.rgba;
    let r = f32::from(p[i00]) * w00
        + f32::from(p[i10]) * w10
        + f32::from(p[i01]) * w01
        + f32::from(p[i11]) * w11;
    let g = f32::from(p[i00 + 1]) * w00
        + f32::from(p[i10 + 1]) * w10
        + f32::from(p[i01 + 1]) * w01
        + f32::from(p[i11 + 1]) * w11;
    let b = f32::from(p[i00 + 2]) * w00
        + f32::from(p[i10 + 2]) * w10
        + f32::from(p[i01 + 2]) * w01
        + f32::from(p[i11 + 2]) * w11;
    [r.round() as u8, g.round() as u8, b.round() as u8]
}

fn build_surface(kind: HeroSurfaceKind) -> CachedSurface {
    let src = hero_source();
    match kind {
        HeroSurfaceKind::HomeBanner {
            w,
            h,
            radius,
            outer_bg,
        } => {
            let w = w.max(1);
            let h = h.max(1);
            let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
            let (sx0, sy0, crop_w, crop_h) = cover_crop(src.width, src.height, w, h, 0.62, 0.56);
            let inv_w = 1.0 / (w as f32);
            let inv_h = 1.0 / (h as f32);
            let scrim_dark = [0x11u8, 0x16u8, 0x1Eu8];
            let scrim_bottom = [0x15u8, 0x1Au8, 0x22u8];
            let border_col = [0x2Eu8, 0x3Au8, 0x4Bu8];
            let brand_green = [0x5Bu8, 0x8Eu8, 0x1Cu8];

            let r_f = (radius as f32).min(w as f32 * 0.5).min(h as f32 * 0.5);
            let hx = w as f32 * 0.5;
            let hy = h as f32 * 0.5;

            // Precompute horizontal sampling coordinates and left scrim weight.
            let cols: Vec<(f32, f32)> = (0..w as usize)
                .map(|x| {
                    let u = (x as f32 + 0.5) * inv_w;
                    // Left 54% smoothly darkens so title & CTA are crisp; right shows vibrant causeway.
                    let left_scrim = (1.0 - smoothstep(0.06, 0.72, u)) * 0.88 + 0.10;
                    (sx0 + u * crop_w, left_scrim)
                })
                .collect();

            for y in 0..h as usize {
                let v = (y as f32 + 0.5) * inv_h;
                let fy = sy0 + v * crop_h;
                let bottom_scrim = smoothstep(0.56, 1.0, v) * 0.76;
                let top_scrim = (1.0 - smoothstep(0.0, 0.22, v)) * 0.34;
                let row_off = y * (w as usize) * 4;
                let qy = (y as f32 + 0.5 - hy).abs() - hy + r_f;
                let is_top_highlight = y == 1;
                let is_bottom_accent = y + 3 >= h as usize;

                for (x, &(fx, left_scrim)) in cols.iter().enumerate() {
                    let rgb = sample_bilinear(src, fx, fy);
                    // Apply multi-stop dark readability scrim.
                    let k_left = left_scrim.max(top_scrim);
                    let mut r = lerp_u8(rgb[0], scrim_dark[0], k_left);
                    let mut g = lerp_u8(rgb[1], scrim_dark[1], k_left);
                    let mut b = lerp_u8(rgb[2], scrim_dark[2], k_left);
                    if bottom_scrim > 0.001 {
                        r = lerp_u8(r, scrim_bottom[0], bottom_scrim);
                        g = lerp_u8(g, scrim_bottom[1], bottom_scrim);
                        b = lerp_u8(b, scrim_bottom[2], bottom_scrim);
                    }
                    // Subtle top inner light edge + crisp bottom brand green accent strip.
                    if is_top_highlight {
                        r = lerp_u8(r, 255, 0.08);
                        g = lerp_u8(g, 255, 0.08);
                        b = lerp_u8(b, 255, 0.08);
                    } else if is_bottom_accent {
                        let u = (x as f32 + 0.5) * inv_w;
                        let accent_k = (1.0 - smoothstep(0.25, 0.92, u)) * 0.85;
                        r = lerp_u8(r, brand_green[0], accent_k);
                        g = lerp_u8(g, brand_green[1], accent_k);
                        b = lerp_u8(b, brand_green[2], accent_k);
                    }

                    // Rounded corner clip + 1px border baked directly against outer_bg.
                    if qy > 0.0 || x < radius as usize || x + (radius as usize) >= w as usize || y == 0 || y + 1 == h as usize || x == 0 || x + 1 == w as usize {
                        let qx = (x as f32 + 0.5 - hx).abs() - hx + r_f;
                        let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r_f;
                        let outer = (0.5 - d).clamp(0.0, 1.0);
                        let inner = (0.5 - (d + 1.0)).clamp(0.0, 1.0);
                        let ring = (outer - inner).max(0.0);
                        if ring > 0.001 {
                            r = lerp_u8(r, border_col[0], ring);
                            g = lerp_u8(g, border_col[1], ring);
                            b = lerp_u8(b, border_col[2], ring);
                        }
                        if outer < 0.999 {
                            r = lerp_u8(outer_bg[0], r, outer);
                            g = lerp_u8(outer_bg[1], g, outer);
                            b = lerp_u8(outer_bg[2], b, outer);
                        }
                    }

                    let off = row_off + x * 4;
                    rgba[off] = r;
                    rgba[off + 1] = g;
                    rgba[off + 2] = b;
                    rgba[off + 3] = 255;
                }
            }
            CachedSurface { w, h, rgba }
        }
        HeroSurfaceKind::LoadingBackdrop {
            w,
            h,
            bg_rgba,
            accent_rgba,
        } => {
            let w = w.max(1);
            let h = h.max(1);
            let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
            let (sx0, sy0, crop_w, crop_h) = cover_crop(src.width, src.height, w, h, 0.54, 0.46);
            let inv_w = 1.0 / (w as f32);
            let inv_h = 1.0 / (h as f32);

            let cols: Vec<(f32, f32)> = (0..w as usize)
                .map(|x| {
                    let u = (x as f32 + 0.5) * inv_w;
                    let side_vig = ((u - 0.5).abs() * 2.0).powf(2.2) * 0.42;
                    (sx0 + u * crop_w, side_vig)
                })
                .collect();

            for y in 0..h as usize {
                let v = (y as f32 + 0.5) * inv_h;
                let fy = sy0 + v * crop_h;
                // Smooth top scrim (100% bg_rgba at top-most row so custom theme bg_rgba matches at (0,0)),
                // vibrant middle showcase, and deep cinematic bottom scrim for the 2-column loading bar.
                let top_scrim = if y == 0 {
                    1.0
                } else {
                    (1.0 - smoothstep(0.0, 0.18, v)) * 0.72
                };
                let bottom_scrim = smoothstep(0.42, 0.92, v) * 0.92;
                let row_off = y * (w as usize) * 4;

                for (x, &(fx, side_vig)) in cols.iter().enumerate() {
                    let rgb = sample_bilinear(src, fx, fy);
                    let dark_k = (0.24 + side_vig).max(top_scrim).max(bottom_scrim).min(1.0);
                    let mut r = lerp_u8(rgb[0], bg_rgba[0], dark_k);
                    let mut g = lerp_u8(rgb[1], bg_rgba[1], dark_k);
                    let mut b = lerp_u8(rgb[2], bg_rgba[2], dark_k);

                    // Subtle accent wash along the bottom-left seam (skipped at y == 0).
                    if y > 0 && v > 0.62 {
                        let u = (x as f32 + 0.5) * inv_w;
                        let wash = smoothstep(0.62, 1.0, v) * (1.0 - smoothstep(0.0, 0.55, u)) * 0.08;
                        r = lerp_u8(r, accent_rgba[0], wash);
                        g = lerp_u8(g, accent_rgba[1], wash);
                        b = lerp_u8(b, accent_rgba[2], wash);
                    }

                    let off = row_off + x * 4;
                    rgba[off] = r;
                    rgba[off + 1] = g;
                    rgba[off + 2] = b;
                    rgba[off + 3] = 255;
                }
            }
            CachedSurface { w, h, rgba }
        }
        HeroSurfaceKind::DrawerBanner {
            w,
            h,
            radius,
            tint_rgba,
            bottom_bg,
            outer_bg,
        } => {
            let w = w.max(1);
            let h = h.max(1);
            let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
            let (sx0, sy0, crop_w, crop_h) = cover_crop(src.width, src.height, w, h, 0.62, 0.52);
            let inv_w = 1.0 / (w as f32);
            let inv_h = 1.0 / (h as f32);
            let border_col = [0x2Eu8, 0x3Au8, 0x4Bu8];
            let r_f = (radius as f32).min(w as f32 * 0.5).min(h as f32 * 0.5);
            let hx = w as f32 * 0.5;

            let cols: Vec<f32> = (0..w as usize)
                .map(|x| sx0 + ((x as f32 + 0.5) * inv_w) * crop_w)
                .collect();

            for y in 0..h as usize {
                let v = (y as f32 + 0.5) * inv_h;
                let fy = sy0 + v * crop_h;
                let melt = smoothstep(0.28, 1.0, v) * 0.94 + 0.06;
                let row_off = y * (w as usize) * 4;
                let in_top_cap = y < (radius as usize) + 2;
                let is_top_hl = y == 1;

                for (x, &fx) in cols.iter().enumerate() {
                    let rgb = sample_bilinear(src, fx, fy);
                    let tr = lerp_u8(rgb[0], tint_rgba[0], 0.28);
                    let tg = lerp_u8(rgb[1], tint_rgba[1], 0.28);
                    let tb = lerp_u8(rgb[2], tint_rgba[2], 0.28);
                    let mut r = lerp_u8(tr, bottom_bg[0], melt);
                    let mut g = lerp_u8(tg, bottom_bg[1], melt);
                    let mut b = lerp_u8(tb, bottom_bg[2], melt);

                    if is_top_hl {
                        r = lerp_u8(r, 255, 0.08);
                        g = lerp_u8(g, 255, 0.08);
                        b = lerp_u8(b, 255, 0.08);
                    }

                    // Top rounded corners + crisp 1px top/left/right border matching drawer frame.
                    if in_top_cap {
                        let qx = (x as f32 + 0.5 - hx).abs() - hx + r_f;
                        let qy = r_f - (y as f32 + 0.5);
                        let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r_f;
                        let outer = (0.5 - d).clamp(0.0, 1.0);
                        let inner = (0.5 - (d + 1.0)).clamp(0.0, 1.0);
                        let ring = (outer - inner).max(0.0);
                        if ring > 0.001 {
                            r = lerp_u8(r, border_col[0], ring);
                            g = lerp_u8(g, border_col[1], ring);
                            b = lerp_u8(b, border_col[2], ring);
                        }
                        if outer < 0.999 {
                            r = lerp_u8(outer_bg[0], r, outer);
                            g = lerp_u8(outer_bg[1], g, outer);
                            b = lerp_u8(outer_bg[2], b, outer);
                        }
                    } else if x == 0 || x + 1 == w as usize {
                        r = border_col[0];
                        g = border_col[1];
                        b = border_col[2];
                    }

                    let off = row_off + x * 4;
                    rgba[off] = r;
                    rgba[off + 1] = g;
                    rgba[off + 2] = b;
                    rgba[off + 3] = 255;
                }
            }
            CachedSurface { w, h, rgba }
        }
    }
}

/// Blits a cached, pre-scaled + pre-scrimmed RGBA8 hero surface onto `canvas` at logical
/// `(x, y, w, h)`. Rebuilds the cache ONLY when physical dimensions or style colors change.
pub(crate) fn blit_cached_hero(
    canvas: &mut OverlayCanvas,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    build_key: impl FnOnce(u32, u32) -> HeroSurfaceKind,
) {
    if w <= 0 || h <= 0 {
        return;
    }
    let px0 = canvas.to_phys(x);
    let py0 = canvas.to_phys(y);
    let px1 = canvas.to_phys(x.saturating_add(w));
    let py1 = canvas.to_phys(y.saturating_add(h));
    if px1 <= px0 || py1 <= py0 {
        return;
    }
    let surf_w = (px1 - px0) as u32;
    let surf_h = (py1 - py0) as u32;
    let key = build_key(surf_w, surf_h);

    let cache = SURFACE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut guard) = cache.lock() else {
        return;
    };
    if !guard.contains_key(&key) {
        if guard.len() >= MAX_CACHED_SURFACES {
            guard.clear();
        }
        guard.insert(key, build_surface(key));
    }
    let Some(surf) = guard.get(&key) else {
        return;
    };

    let dst_x0 = px0.clamp(0, canvas.phys_width as i32) as u32;
    let dst_y0 = py0.clamp(0, canvas.phys_height as i32) as u32;
    let dst_x1 = px1.clamp(0, canvas.phys_width as i32) as u32;
    let dst_y1 = py1.clamp(0, canvas.phys_height as i32) as u32;
    if dst_x0 >= dst_x1 || dst_y0 >= dst_y1 {
        return;
    }

    canvas.mark_drawn(dst_x0, dst_y0, dst_x1, dst_y1);
    let src_x_off = (dst_x0 as i32 - px0) as usize;
    let src_y_off = (dst_y0 as i32 - py0) as usize;
    let copy_cols = (dst_x1 - dst_x0) as usize;
    let src_stride = surf.w as usize * 4;
    let dst_stride = canvas.phys_width as usize * 4;
    let dst_col_off = dst_x0 as usize * 4;
    let src_col_off = src_x_off * 4;
    let byte_len = copy_cols * 4;

    for row in 0..(dst_y1 - dst_y0) as usize {
        let sy = src_y_off + row;
        if sy >= surf.h as usize {
            break;
        }
        let s_off = sy * src_stride + src_col_off;
        let d_off = (dst_y0 as usize + row) * dst_stride + dst_col_off;
        canvas.pixels[d_off..d_off + byte_len]
            .copy_from_slice(&surf.rgba[s_off..s_off + byte_len]);
    }
}

/// Pure-std RGBA8 PNG encoder (uncompressed RFC 1950 zlib stored blocks) used by offline
/// screenshot tests so zero external image/compression crates are required.
#[cfg(test)]
pub(crate) fn write_rgba_png(
    path: &std::path::Path,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> std::io::Result<()> {
    assert_eq!(rgba.len(), (width as usize) * (height as usize) * 4);

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn push_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(chunk_type);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let row_bytes = width as usize * 4;
    let raw_len = height as usize * (1 + row_bytes);
    let mut raw = Vec::with_capacity(raw_len);
    let mut adler_a: u32 = 1;
    let mut adler_b: u32 = 0;
    const MOD_ADLER: u32 = 65_521;

    for y in 0..height as usize {
        raw.push(0u8); // Filter type 0 (None)
        adler_b = (adler_b + adler_a) % MOD_ADLER;
        let row = &rgba[y * row_bytes..(y + 1) * row_bytes];
        raw.extend_from_slice(row);
        for &b in row {
            adler_a = (adler_a + u32::from(b)) % MOD_ADLER;
            adler_b = (adler_b + adler_a) % MOD_ADLER;
        }
    }

    // Wrap raw scanlines in RFC 1950 zlib header + stored DEFLATE blocks (max 65535 bytes each).
    let num_blocks = raw.len().div_ceil(65_535).max(1);
    let mut zlib = Vec::with_capacity(2 + raw.len() + num_blocks * 5 + 4);
    zlib.push(0x78); // CMF: DEFLATE, 32K window
    zlib.push(0x01); // FLG: no dict, check bits valid
    let mut offset = 0usize;
    while offset < raw.len() || offset == 0 {
        let end = (offset + 65_535).min(raw.len());
        let len = (end - offset) as u16;
        let is_final = end == raw.len();
        zlib.push(u8::from(is_final));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..end]);
        offset = end;
        if is_final {
            break;
        }
    }
    let adler = (adler_b << 16) | adler_a;
    zlib.extend_from_slice(&adler.to_be_bytes());

    let mut png = Vec::with_capacity(64 + zlib.len());
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit depth
    ihdr[9] = 6; // RGBA color type
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, &png)
}

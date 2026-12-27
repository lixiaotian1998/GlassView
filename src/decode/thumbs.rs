//! P2-1: filmstrip thumbnails. Runs on background threads: a thumbnail is produced by
//! WIC (scaler + EXIF orientation, no full-size pixel copy for WIC formats) when the
//! system can open the file, and by the regular decoder + box filter otherwise (SVG,
//! PSD, QOI, TGA, PPM, ...). The result is a small straight-alpha PNG plus a tiny
//! base64 encoder to ship it to the WebView as a data: URL.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

use super::DecodedFrame;
use crate::io::clipboard;

/// Longest side of a generated thumbnail in pixels (about 2x the 44–48 px filmstrip slot
/// so it stays crisp at 150%/200% display scaling).
pub const THUMB_MAX_SIDE: u32 = 96;

/// Which filmstrip tiles are worth requesting for a scroll position: `scroll_left` and
/// `viewport` in CSS px, `tile` = tile pitch (tile width + gap), `total` = images in the
/// folder, `overscan` = extra tiles to prefetch on either side. Returns `(start, count)`.
///
/// This is the single source of truth for the geometry rule and is mirrored 1:1 by
/// `filmstripVisibleRange` in `ui/index.html` (the UI owns the real scroll position and
/// sends the resulting window as `filmstrip_thumbs`). Pure, so it is unit tested here and
/// the host re-uses it to clamp whatever window arrives.
pub fn visible_tile_range(
    scroll_left: f64,
    viewport: f64,
    tile: f64,
    total: usize,
    overscan: usize,
) -> (usize, usize) {
    if total == 0 || tile.is_nan() || tile <= 0.0 || !tile.is_finite() {
        return (0, 0);
    }
    let scroll = if scroll_left.is_finite() {
        scroll_left.max(0.0)
    } else {
        0.0
    };
    let view = if viewport.is_finite() {
        viewport.max(0.0)
    } else {
        0.0
    };
    let first = (scroll / tile).floor().max(0.0) as usize;
    let last = ((scroll + view) / tile).ceil().max(0.0) as usize;
    let start = first.saturating_sub(overscan).min(total);
    let end = last.max(first + 1).saturating_add(overscan).min(total);
    (start, end.saturating_sub(start))
}

/// Clamps a `filmstrip_thumbs` window to the folder and caps it at `max_batch` tiles so a
/// stale or malformed request can never spawn a decode storm. A window that starts past
/// the end of the folder (or asks for nothing) collapses to (0, 0); otherwise the window
/// is normalised through visible_tile_range and its tail truncated at the folder end.
pub fn clamp_thumb_window(
    start: usize,
    count: usize,
    total: usize,
    max_batch: usize,
) -> (usize, usize) {
    if total == 0 || count == 0 || max_batch == 0 || start >= total {
        return (0, 0);
    }
    // Coarse window (start, count) in tile units -> the shared geometry rule, then cap.
    let (start, count) = visible_tile_range(start as f64, count as f64, 1.0, total, 0);
    (start, count.min(max_batch))
}

/// Target thumbnail box for a source of src_w x src_h: keeps the aspect ratio, never
/// upscales, and every side stays at least 1 px.
pub fn thumb_dimensions(src_w: u32, src_h: u32, max_side: u32) -> (u32, u32) {
    let w = src_w.max(1);
    let h = src_h.max(1);
    let max_side = max_side.max(1);
    let longest = w.max(h);
    if longest <= max_side {
        return (w, h);
    }
    let scale = max_side as f64 / longest as f64;
    let tw = ((w as f64 * scale).round() as u32).clamp(1, max_side);
    let th = ((h as f64 * scale).round() as u32).clamp(1, max_side);
    (tw, th)
}

/// Area-averaged box filter in premultiplied BGRA space (alpha-weighted averaging is
/// correct for transparent images because the colour is already multiplied by alpha).
pub fn downscale_pbgra(src_w: u32, src_h: u32, pbgra: &[u8], max_side: u32) -> (u32, u32, Vec<u8>) {
    let (sw, sh) = (src_w.max(1) as usize, src_h.max(1) as usize);
    let (tw, th) = thumb_dimensions(src_w, src_h, max_side);
    if pbgra.len() < sw * sh * 4 {
        return (tw, th, vec![0u8; (tw * th * 4) as usize]);
    }
    if (tw as usize, th as usize) == (sw, sh) {
        return (tw, th, pbgra.to_vec());
    }
    let twu = tw as usize;
    let thu = th as usize;
    let mut out = vec![0u8; twu * thu * 4];
    for ty in 0..thu {
        let y0 = ty * sh / thu;
        let y1 = ((ty + 1) * sh).div_ceil(thu).min(sh).max(y0 + 1);
        for tx in 0..twu {
            let x0 = tx * sw / twu;
            let x1 = ((tx + 1) * sw).div_ceil(twu).min(sw).max(x0 + 1);
            let (mut b, mut g, mut r, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in y0..y1 {
                let row = y * sw * 4;
                for x in x0..x1 {
                    let i = row + x * 4;
                    b += pbgra[i] as u64;
                    g += pbgra[i + 1] as u64;
                    r += pbgra[i + 2] as u64;
                    a += pbgra[i + 3] as u64;
                    n += 1;
                }
            }
            let n = n.max(1);
            let o = (ty * twu + tx) * 4;
            out[o] = ((b + n / 2) / n) as u8;
            out[o + 1] = ((g + n / 2) / n) as u8;
            out[o + 2] = ((r + n / 2) / n) as u8;
            out[o + 3] = ((a + n / 2) / n) as u8;
        }
    }
    (tw, th, out)
}

/// Produces a thumbnail PNG for the image at path (longest side <= max_side).
pub fn render_thumb_png(path: &Path, max_side: u32) -> Result<Vec<u8>, String> {
    if let Some(png) = wic_thumb_png(path, max_side) {
        return Ok(png);
    }
    let asset = super::decode_image(path).map_err(|e| e.to_string())?;
    let src = asset.primary_frame();
    let (tw, th, pbgra) = downscale_pbgra(src.width, src.height, &src.pixels_pbgra, max_side);
    let frame = DecodedFrame {
        width: tw,
        height: th,
        pixels_pbgra: pbgra,
        delay_ms: 0,
    };
    clipboard::frame_to_png_bytes(&frame)
}

/// WIC fast path: decoder -> EXIF orientation flip/rotator -> scaler (Fant) -> BGRA
/// straight alpha. Returns None when WIC cannot open the file (SVG / PSD / QOI / ...),
/// in which case the caller falls back to the pure-Rust decoder.
fn wic_thumb_png(path: &Path, max_side: u32) -> Option<Vec<u8>> {
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;

        // Upright thumbnails: honour the EXIF orientation exactly like the main decode.
        let transform = super::wic::read_exif_orientation(&frame);
        let oriented: IWICBitmapSource = if transform.0 != 0 {
            let rotator = factory.CreateBitmapFlipRotator().ok()?;
            rotator.Initialize(&frame, transform).ok()?;
            rotator.into()
        } else {
            frame.clone().into()
        };

        let mut src_w = 0u32;
        let mut src_h = 0u32;
        oriented.GetSize(&mut src_w, &mut src_h).ok()?;
        let (tw, th) = thumb_dimensions(src_w, src_h, max_side);

        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&oriented, tw, th, WICBitmapInterpolationModeFant)
            .ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let stride = tw.checked_mul(4)?;
        let len = (stride as usize).checked_mul(th as usize)?;
        let mut bgra = vec![0u8; len];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut bgra)
            .ok()?;

        let frame = DecodedFrame {
            width: tw,
            height: th,
            pixels_pbgra: clipboard::straight_bgra_to_pbgra(&bgra),
            delay_ms: 0,
        };
        clipboard::frame_to_png_bytes(&frame).ok()
    }
}

/// Standard base64 (RFC 4648, with padding) - enough to build data: URLs without a crate.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str, ext: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "glassview-thumb-{tag}-{}-{stamp}.{ext}",
            std::process::id()
        ))
    }

    #[test]
    fn thumb_dimensions_preserve_aspect_and_never_upscale() {
        assert_eq!(thumb_dimensions(4000, 3000, 96), (96, 72));
        assert_eq!(thumb_dimensions(3000, 4000, 96), (72, 96));
        assert_eq!(thumb_dimensions(50, 40, 96), (50, 40));
        assert_eq!(thumb_dimensions(96, 96, 96), (96, 96));
        // Extreme panoramas keep a 1px minimum on the short side.
        assert_eq!(thumb_dimensions(1, 1000, 96), (1, 96));
        assert_eq!(thumb_dimensions(1000, 1, 96), (96, 1));
        assert_eq!(thumb_dimensions(0, 0, 96), (1, 1));
    }

    #[test]
    fn downscale_box_filter_averages_premultiplied_pixels() {
        // 2x2 image: three opaque red pixels + one fully transparent black pixel.
        let red = [0u8, 0, 255, 255]; // BGRA, premultiplied == straight for alpha 255
        let clear = [0u8, 0, 0, 0];
        let src = [red, red, red, clear].concat();
        let (w, h, out) = downscale_pbgra(2, 2, &src, 1);
        assert_eq!((w, h), (1, 1));
        // average: B=0, G=0, R=round(765/4)=191, A=round(765/4)=191
        assert_eq!(out, vec![0, 0, 191, 191]);
    }

    #[test]
    fn downscale_keeps_small_images_untouched() {
        let src = [10u8, 20, 30, 255, 40, 50, 60, 255];
        let (w, h, out) = downscale_pbgra(2, 1, &src, 96);
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, src.to_vec());
    }

    #[test]
    fn base64_encode_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn visible_tile_range_covers_the_scrolled_viewport_with_overscan() {
        // Unscrolled 400px viewport, 62px tile pitch, 50 images: the first screenful plus
        // two tiles of overscan on the right.
        assert_eq!(visible_tile_range(0.0, 400.0, 62.0, 50, 2), (0, 9));
        // Scrolled into the middle: floor(620/62)=10 first, ceil(1020/62)=17 last.
        assert_eq!(visible_tile_range(620.0, 400.0, 62.0, 50, 2), (8, 11));
        // Scrolled to the end: the window clamps to the folder size.
        assert_eq!(visible_tile_range(3000.0, 400.0, 62.0, 50, 2), (46, 4));
        // A window smaller than one tile still asks for that tile.
        assert_eq!(visible_tile_range(0.0, 10.0, 62.0, 3, 0), (0, 1));
        // Degenerate inputs never panic.
        assert_eq!(visible_tile_range(0.0, 400.0, 62.0, 0, 2), (0, 0));
        assert_eq!(visible_tile_range(0.0, 400.0, 0.0, 50, 2), (0, 0));
        // A NaN scroll offset is treated as the top of the strip.
        assert_eq!(visible_tile_range(f64::NAN, 400.0, 62.0, 5, 0), (0, 5));
        assert_eq!(visible_tile_range(-500.0, 400.0, 62.0, 5, 0), (0, 5));
    }

    #[test]
    fn clamp_thumb_window_bounds_the_request_to_the_folder_and_batch_cap() {
        // A sane request passes through unchanged.
        assert_eq!(clamp_thumb_window(4, 12, 50, 24), (4, 12));
        // Past the end of the folder: nothing to do.
        assert_eq!(clamp_thumb_window(60, 12, 50, 24), (0, 0));
        // The tail is truncated at the folder size.
        assert_eq!(clamp_thumb_window(46, 12, 50, 24), (46, 4));
        // A decode-storm-sized request is capped.
        assert_eq!(clamp_thumb_window(0, 9999, 5000, 24), (0, 24));
        // Empty folder / zero count.
        assert_eq!(clamp_thumb_window(0, 12, 0, 24), (0, 0));
        assert_eq!(clamp_thumb_window(3, 0, 50, 24), (0, 0));
    }

    #[test]
    fn render_thumb_png_scales_a_real_png_via_wic() {
        // 200x100 solid colour PNG written by the png crate -> 96x48 thumbnail.
        let mut rgba = Vec::with_capacity(200 * 100 * 4);
        for _ in 0..200 * 100 {
            rgba.extend_from_slice(&[220, 40, 60, 255]);
        }
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 200, 100);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().expect("png header");
            w.write_image_data(&rgba).expect("png data");
            w.finish().expect("png finish");
        }
        let path = temp_path("png", "png");
        std::fs::write(&path, &png_bytes).expect("write fixture");

        let thumb = render_thumb_png(&path, THUMB_MAX_SIDE).expect("thumbnail");
        let _ = std::fs::remove_file(&path);

        let frame = clipboard::decode_png_to_frame(&thumb).expect("thumb is a valid PNG");
        assert_eq!((frame.width, frame.height), (96, 48));
        // Centre pixel keeps the source colour (opaque red-ish; BGRA premultiplied).
        let px = &frame.pixels_pbgra[(24 * 96 + 48) * 4..][..4];
        assert!(
            px[2] > 200 && px[1] < 60 && px[3] == 255,
            "centre pixel {px:?}"
        );
    }

    #[test]
    fn render_thumb_png_falls_back_for_formats_wic_cannot_open() {
        // Inline SVG is decoded by the pure-Rust path (WIC has no SVG codec) and box-filtered.
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="150"><rect width="300" height="150" fill="#38bdf8"/></svg>"##;
        let path = temp_path("svg", "svg");
        std::fs::write(&path, svg).expect("write fixture");

        let thumb = render_thumb_png(&path, THUMB_MAX_SIDE).expect("svg thumbnail");
        let _ = std::fs::remove_file(&path);

        let frame = clipboard::decode_png_to_frame(&thumb).expect("thumb is a valid PNG");
        assert_eq!((frame.width, frame.height), (96, 48));
    }
}

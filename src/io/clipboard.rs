//! Windows clipboard integration.
//!
//! Copy writes the current frame in three formats at once, all carrying **straight**
//! (non-premultiplied) alpha so every receiver sees correct colours with no dark fringe
//! around transparent pixels:
//!   * `"PNG"`    registered format — a standard 8-bit RGBA PNG byte stream (`IHDR` colour
//!                type 6, straight alpha, no premultiplication anywhere in the pipeline)
//!   * `CF_DIBV5` — 124-byte `BITMAPV5HEADER`, `BI_BITFIELDS`, `AlphaMask = 0xFF000000`,
//!                sRGB colour space, top-down 32bpp straight BGRA
//!   * `CF_DIB`   — 40-byte `BITMAPINFOHEADER`, 32bpp `BI_RGB`, top-down straight BGRA
//!                (legacy receivers that ignore alpha still get sensible colours)
//!
//! Paste reads the clipboard in priority order `"PNG"` → `CF_DIBV5` → `CF_DIB` → `CF_HDROP`
//! and returns a decoded, premultiplied `DecodedAsset` ready for the renderer. PNG decoding
//! is pure Rust (the `png` crate is already compiled for resvg); DIB payloads are parsed
//! here (32bpp / 24bpp, top-down or bottom-up, BI_RGB or bit-field masks).

use std::io::Cursor;
use std::path::PathBuf;

use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_BITFIELDS, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

use crate::decode::{self, DecodedAsset, DecodedFrame};

/// Display name used for an image that only exists on the clipboard (no backing file).
pub const CLIPBOARD_IMAGE_NAME: &str = "剪贴板图片";

/// `BI_ALPHABITFIELDS` (Windows 8+) — the windows crate only exports BI_RGB / BI_BITFIELDS.
const BI_ALPHABITFIELDS: u32 = 6;
/// `LCS_sRGB` = 'sRGB' as a little-endian DWORD (same value as `#define LCS_sRGB 'sRGB'`).
const LCS_SRGB: u32 = 0x7352_4742;
const DIBV5_HEADER_SIZE: usize = 124;
/// Upper bound for one clipboard pixel payload (512 MiB ≈ 8192×8192 RGBA) so a bogus
/// header on the clipboard cannot make us allocate unbounded memory.
const MAX_CLIPBOARD_PIXEL_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug)]
pub enum ClipboardError {
    /// Nothing image-like on the clipboard (empty, text, a file list without images…).
    Empty,
    /// Image data was present but could not be decoded.
    Failed(String),
}

impl std::fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClipboardError::Empty => write!(f, "剪贴板中没有图片"),
            ClipboardError::Failed(e) => write!(f, "{e}"),
        }
    }
}

/// A picture pasted from the clipboard.
#[derive(Clone)]
pub struct ClipboardImage {
    /// Decoded premultiplied BGRA image, ready for upload to the renderer.
    pub asset: DecodedAsset,
    /// Set when the clipboard carried a file list (`CF_HDROP`): the picture is a real file
    /// on disk (e.g. "Copy" in Explorer) and should open like any other dropped file.
    pub source_path: Option<PathBuf>,
}

/// A pasted image that can be appended to an in-memory stitch draft. It carries either a
/// real file path (`CF_HDROP`) or an already-decoded first frame (PNG / DIB clipboard data).
pub enum ClipboardStitchSource {
    Path(PathBuf),
    Frame(DecodedFrame),
}

// ---------------------------------------------------------------------------
// Pixel layout helpers (premultiplied PBGRA ⇄ straight BGRA)
// ---------------------------------------------------------------------------

/// Premultiplied BGRA → straight BGRA8 (the layout PNG / CF_DIBV5 / CF_DIB store).
/// Fully transparent pixels collapse to `(0,0,0,0)` and opaque pixels pass through
/// untouched, so no darkened premultiplied colour can leak into the outgoing payload.
pub fn pbgra_to_straight_bgra(pbgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pbgra.len());
    for px in pbgra.as_chunks::<4>().0 {
        let a = px[3] as u32;
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            out.extend_from_slice(px);
        } else {
            // Undo the `(c * a + 127) / 255` premultiplication with round-to-nearest.
            let b = ((px[0] as u32 * 255 + a / 2) / a).min(255) as u8;
            let g = ((px[1] as u32 * 255 + a / 2) / a).min(255) as u8;
            let r = ((px[2] as u32 * 255 + a / 2) / a).min(255) as u8;
            out.extend_from_slice(&[b, g, r, a as u8]);
        }
    }
    out
}

/// Straight BGRA8 → premultiplied PBGRA (the layout Direct2D / the renderer expect).
pub fn straight_bgra_to_pbgra(bgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bgra.len());
    for px in bgra.as_chunks::<4>().0 {
        let a = px[3] as u16;
        if a == 255 {
            out.extend_from_slice(px);
        } else if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let b = ((px[0] as u16 * a + 127) / 255) as u8;
            let g = ((px[1] as u16 * a + 127) / 255) as u8;
            let r = ((px[2] as u16 * a + 127) / 255) as u8;
            out.extend_from_slice(&[b, g, r, px[3]]);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// PNG encode / decode (standard non-premultiplied 8-bit RGBA)
// ---------------------------------------------------------------------------

/// Encodes `img` as a standard straight-alpha 8-bit RGBA PNG byte stream.
pub fn frame_to_png_bytes(img: &DecodedFrame) -> Result<Vec<u8>, String> {
    byte_len_of(img)?;
    let straight = pbgra_to_straight_bgra(&img.pixels_pbgra);
    let mut rgba = Vec::with_capacity(straight.len());
    for px in straight.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, img.width, img.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG 编码失败: {e}"))?;
        writer
            .write_image_data(&rgba)
            .map_err(|e| format!("PNG 编码失败: {e}"))?;
        writer.finish().map_err(|e| format!("PNG 编码失败: {e}"))?;
    }
    Ok(out)
}

/// Decodes a standard PNG byte stream (RGBA / RGB / grayscale / indexed / 16-bit) into a
/// premultiplied BGRA frame. Straight alpha is premultiplied exactly once on the way in.
pub fn decode_png_to_frame(bytes: &[u8]) -> Result<DecodedFrame, String> {
    if bytes.len() < 8 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("不是有效的 PNG 数据".to_string());
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: MAX_CLIPBOARD_PIXEL_BYTES,
        },
    );
    // EXPAND: palettes / tRNS / <8-bit → 8-bit samples; STRIP_16: 16-bit → 8-bit;
    // ALPHA: RGB → RGBA (and indexed/grayscale get an alpha channel).
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("PNG 解码失败: {e}"))?;
    let out_size = reader.output_buffer_size();
    if out_size == 0 || out_size > MAX_CLIPBOARD_PIXEL_BYTES {
        return Err("PNG 尺寸过大".to_string());
    }
    let mut buf = vec![0u8; out_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG 解码失败: {e}"))?;
    let data = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgba, png::BitDepth::Eight) => data.to_vec(),
        (png::ColorType::Rgb, png::BitDepth::Eight) => {
            let mut v = Vec::with_capacity(data.len() / 3 * 4);
            for p in data.as_chunks::<3>().0 {
                v.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
            v
        }
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => {
            let mut v = Vec::with_capacity(data.len() / 2 * 4);
            for p in data.as_chunks::<2>().0 {
                v.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
            }
            v
        }
        (png::ColorType::Grayscale, png::BitDepth::Eight) => {
            let mut v = Vec::with_capacity(data.len() * 4);
            for &g in data {
                v.extend_from_slice(&[g, g, g, 255]);
            }
            v
        }
        other => return Err(format!("不支持的 PNG 像素格式: {other:?}")),
    };
    if rgba.len() != (info.width as usize) * (info.height as usize) * 4 {
        return Err("PNG 像素数据长度异常".to_string());
    }
    Ok(DecodedFrame {
        width: info.width,
        height: info.height,
        pixels_pbgra: decode::rgba_to_pbgra(&rgba),
        delay_ms: 0,
    })
}

// ---------------------------------------------------------------------------
// DIB payloads for the clipboard (encode + decode)
// ---------------------------------------------------------------------------

fn byte_len_of(img: &DecodedFrame) -> Result<usize, String> {
    let expected = (img.width as usize)
        .checked_mul(img.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "图片尺寸溢出".to_string())?;
    if img.width == 0 || img.height == 0 || img.pixels_pbgra.len() != expected {
        return Err("无效的图片缓冲区".to_string());
    }
    Ok(expected)
}

/// Builds a `CF_DIBV5` payload: 124-byte `BITMAPV5HEADER` with explicit RGBA bit masks
/// (`AlphaMask = 0xFF000000`), sRGB colour space and top-down straight BGRA pixels.
pub fn frame_to_dibv5_bytes(img: &DecodedFrame) -> Vec<u8> {
    let pixels = pbgra_to_straight_bgra(&img.pixels_pbgra);
    let mut out = Vec::with_capacity(DIBV5_HEADER_SIZE + pixels.len());
    out.extend_from_slice(&(DIBV5_HEADER_SIZE as u32).to_le_bytes()); // bV5Size
    out.extend_from_slice(&(img.width as i32).to_le_bytes()); // bV5Width
    out.extend_from_slice(&(-(img.height as i32)).to_le_bytes()); // bV5Height (negative = top-down)
    out.extend_from_slice(&1u16.to_le_bytes()); // bV5Planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bV5BitCount
    out.extend_from_slice(&BI_BITFIELDS.0.to_le_bytes()); // bV5Compression
    out.extend_from_slice(&(pixels.len() as u32).to_le_bytes()); // bV5SizeImage
    out.extend_from_slice(&0i32.to_le_bytes()); // bV5XPelsPerMeter
    out.extend_from_slice(&0i32.to_le_bytes()); // bV5YPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5ClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5ClrImportant
    out.extend_from_slice(&0x00FF_0000u32.to_le_bytes()); // bV5RedMask
    out.extend_from_slice(&0x0000_FF00u32.to_le_bytes()); // bV5GreenMask
    out.extend_from_slice(&0x0000_00FFu32.to_le_bytes()); // bV5BlueMask
    out.extend_from_slice(&0xFF00_0000u32.to_le_bytes()); // bV5AlphaMask
    out.extend_from_slice(&LCS_SRGB.to_le_bytes()); // bV5CSType
    out.extend_from_slice(&[0u8; 36]); // bV5Endpoints (CIEXYZTRIPLE)
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5GammaRed
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5GammaGreen
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5GammaBlue
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5Intent
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5ProfileData
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5ProfileSize
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5Reserved
    debug_assert_eq!(out.len(), DIBV5_HEADER_SIZE);
    out.extend_from_slice(&pixels);
    out
}

/// Builds a `CF_DIB` payload: 40-byte `BITMAPINFOHEADER`, 32bpp `BI_RGB`, top-down
/// straight BGRA pixels (the fourth byte carries the real alpha for alpha-aware readers).
pub fn frame_to_dib_bytes(img: &DecodedFrame) -> Vec<u8> {
    let pixels = pbgra_to_straight_bgra(&img.pixels_pbgra);
    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let header = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: img.width as i32,
        biHeight: -(img.height as i32), // negative height = top-down
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: pixels.len() as u32,
        ..Default::default()
    };
    let mut out = Vec::with_capacity(header_size + pixels.len());
    out.extend_from_slice(unsafe {
        std::slice::from_raw_parts(&header as *const BITMAPINFOHEADER as *const u8, header_size)
    });
    out.extend_from_slice(&pixels);
    out
}

fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn read_u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

/// Extracts the 8-bit value encoded in `mask` from a little-endian DWORD pixel.
fn extract_masked(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let raw = (v & mask) >> shift;
    if bits >= 8 {
        (raw >> (bits - 8)) as u8
    } else {
        ((raw * 255) / ((1u32 << bits) - 1)) as u8
    }
}

/// Decodes a `CF_DIBV5` / `CF_DIB` payload (`BITMAPV5HEADER`, `BITMAPV4HEADER` or
/// `BITMAPINFOHEADER`) into a premultiplied BGRA frame. Supports 32bpp and 24bpp payloads,
/// top-down and bottom-up rows, `BI_RGB` and `BI_BITFIELDS` / `BI_ALPHABITFIELDS` masks.
///
/// Straight-alpha inputs are premultiplied exactly once here. When a 32bpp payload has no
/// alpha mask and every fourth byte is zero (classic GDI screen captures), the image is
/// treated as fully opaque instead of turning into a transparent hole.
pub fn decode_dib_to_frame(bytes: &[u8]) -> Result<DecodedFrame, String> {
    if bytes.len() < 40 {
        return Err("DIB 数据过短".to_string());
    }
    let header_size = read_u32_le(bytes, 0) as usize;
    if header_size < 40 || header_size > bytes.len() {
        return Err("DIB 头长度无效".to_string());
    }
    let width_raw = read_u32_le(bytes, 4) as i32;
    let height_raw = read_u32_le(bytes, 8) as i32;
    let bit_count = read_u16_le(bytes, 14) as u32;
    let compression = read_u32_le(bytes, 16);
    let clr_used = read_u32_le(bytes, 32) as usize;

    let width = width_raw.unsigned_abs() as usize;
    let height = height_raw.unsigned_abs() as usize;
    if width == 0 || height == 0 {
        return Err("DIB 尺寸无效".to_string());
    }
    let pixel_count = width
        .checked_mul(height)
        .ok_or_else(|| "DIB 尺寸溢出".to_string())?;
    if pixel_count
        .checked_mul(4)
        .map(|n| n > MAX_CLIPBOARD_PIXEL_BYTES)
        .unwrap_or(true)
    {
        return Err("DIB 尺寸过大".to_string());
    }
    if bit_count != 32 && bit_count != 24 {
        return Err(format!("不支持的 DIB 位深 {bit_count}"));
    }
    let top_down = height_raw < 0;

    let (mut red_mask, mut green_mask, mut blue_mask, mut alpha_mask) = (0u32, 0u32, 0u32, 0u32);
    let mut pixel_offset = header_size;
    match compression {
        c if c == BI_RGB.0 => {}
        c if c == BI_BITFIELDS.0 || c == BI_ALPHABITFIELDS => {
            if header_size >= 108 {
                // BITMAPV4HEADER / BITMAPV5HEADER carry the masks inside the header.
                red_mask = read_u32_le(bytes, 40);
                green_mask = read_u32_le(bytes, 44);
                blue_mask = read_u32_le(bytes, 48);
                alpha_mask = read_u32_le(bytes, 52);
            } else {
                // BITMAPINFOHEADER + trailing masks (3 DWORDs, or 4 for BI_ALPHABITFIELDS).
                let mask_bytes = if c == BI_ALPHABITFIELDS { 16 } else { 12 };
                if bytes.len() < header_size + mask_bytes {
                    return Err("DIB 位域掩码缺失".to_string());
                }
                red_mask = read_u32_le(bytes, header_size);
                green_mask = read_u32_le(bytes, header_size + 4);
                blue_mask = read_u32_le(bytes, header_size + 8);
                if c == BI_ALPHABITFIELDS {
                    alpha_mask = read_u32_le(bytes, header_size + 12);
                }
                pixel_offset = header_size + mask_bytes;
            }
            if (red_mask | green_mask | blue_mask) == 0 {
                // Degenerate BI_BITFIELDS payload: fall back to the standard BGRA layout.
                red_mask = 0x00FF_0000;
                green_mask = 0x0000_FF00;
                blue_mask = 0x0000_00FF;
            }
        }
        other => return Err(format!("不支持的 DIB 压缩方式 {other}")),
    }
    if compression == BI_RGB.0 {
        // BI_RGB pixels are 32bpp (BGRX) or 24bpp; a palette, when present, is RGBQUADs.
        pixel_offset = header_size + clr_used.saturating_mul(4);
    }
    let stride = (width * bit_count as usize).div_ceil(32) * 4;
    let needed = stride
        .checked_mul(height)
        .and_then(|n| pixel_offset.checked_add(n))
        .ok_or_else(|| "DIB 数据长度溢出".to_string())?;
    if needed > bytes.len() {
        return Err("DIB 像素数据不完整".to_string());
    }

    // 32bpp without an alpha mask: honour the fourth byte only if *any* pixel sets it.
    // GDI screen captures leave it at 0 everywhere (opaque); apps that stash real alpha
    // in the spare byte (CF_DIBV5 with BI_RGB and AlphaMask 0) get transparency.
    let mut use_byte_alpha = false;
    if bit_count == 32
        && alpha_mask == 0
        && ((red_mask | green_mask | blue_mask) & 0xFF00_0000 == 0)
    {
        'scan: for row in 0..height {
            let src_row = if top_down { row } else { height - 1 - row };
            let src = &bytes[pixel_offset + src_row * stride..];
            for x in 0..width {
                if src[x * 4 + 3] != 0 {
                    use_byte_alpha = true;
                    break 'scan;
                }
            }
        }
    }

    let mut out = vec![0u8; pixel_count * 4];
    let has_masks = red_mask != 0 || green_mask != 0 || blue_mask != 0;
    for y in 0..height {
        let src_row = if top_down { y } else { height - 1 - y };
        let src = &bytes[pixel_offset + src_row * stride..];
        let dst = &mut out[y * width * 4..(y + 1) * width * 4];
        for x in 0..width {
            let (b, g, r, a): (u8, u8, u8, u8) = if bit_count == 24 {
                (src[x * 3], src[x * 3 + 1], src[x * 3 + 2], 255)
            } else if !has_masks {
                let px = &src[x * 4..x * 4 + 4];
                (
                    px[0],
                    px[1],
                    px[2],
                    if use_byte_alpha { px[3] } else { 255 },
                )
            } else {
                let px = &src[x * 4..x * 4 + 4];
                let v = px[0] as u32
                    | (px[1] as u32) << 8
                    | (px[2] as u32) << 16
                    | (px[3] as u32) << 24;
                let a = if alpha_mask != 0 {
                    extract_masked(v, alpha_mask)
                } else if use_byte_alpha {
                    px[3]
                } else {
                    255
                };
                (
                    extract_masked(v, blue_mask),
                    extract_masked(v, green_mask),
                    extract_masked(v, red_mask),
                    a,
                )
            };
            let o = x * 4;
            dst[o] = b;
            dst[o + 1] = g;
            dst[o + 2] = r;
            dst[o + 3] = a;
        }
    }

    // Straight BGRA → premultiplied PBGRA exactly once, via the same helper the copy path
    // uses in reverse.
    let pixels_pbgra = straight_bgra_to_pbgra(&out);
    Ok(DecodedFrame {
        width: width as u32,
        height: height as u32,
        pixels_pbgra,
        delay_ms: 0,
    })
}

// ---------------------------------------------------------------------------
// HDROP path lists (WM_DROPFILES / CF_HDROP) — dynamic buffers, no 1024 cap
// ---------------------------------------------------------------------------

/// Reads every path from an `HDROP` list (a `WM_DROPFILES` handle or the `CF_HDROP`
/// clipboard payload). Each path gets a buffer sized from `DragQueryFileW`'s own length
/// query, so paths longer than `MAX_PATH` (and far longer than the old fixed 1024-char
/// stack buffer) come back in full.
pub fn hdrop_paths(hdrop: HDROP) -> Vec<PathBuf> {
    let mut out = Vec::new();
    unsafe {
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        if count == 0 || count == u32::MAX {
            return out;
        }
        for idx in 0..count {
            let len = DragQueryFileW(hdrop, idx, None);
            if len == 0 || len == u32::MAX {
                continue;
            }
            // `len` excludes the terminating NUL; allocate len + 1 code units.
            let mut buf = vec![0u16; len as usize + 1];
            let copied = DragQueryFileW(hdrop, idx, Some(&mut buf));
            if copied == 0 {
                continue;
            }
            out.push(PathBuf::from(String::from_utf16_lossy(
                &buf[..copied as usize],
            )));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Clipboard write: PNG + CF_DIBV5 + CF_DIB in one open/empty/close cycle
// ---------------------------------------------------------------------------

fn png_clipboard_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("PNG")) }
}

unsafe fn open_clipboard_with_retry(hwnd: HWND) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..8 {
        match OpenClipboard(hwnd) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = format!("OpenClipboard failed: {e}");
                if attempt < 7 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
    }
    Err(last_err)
}

fn alloc_global_bytes(bytes: &[u8]) -> Result<HGLOBAL, String> {
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            return Err("GlobalLock returned null".to_string());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(hmem);
        Ok(hmem)
    }
}

/// Hands `hmem` to the clipboard; the system owns the memory on success, so only a
/// rejected handle is freed here (leaking it would be the alternative).
unsafe fn set_clipboard_global(format: u32, hmem: HGLOBAL) -> Result<(), String> {
    match SetClipboardData(format, HANDLE(hmem.0)) {
        Ok(_) => Ok(()),
        Err(e) => {
            let _ = GlobalFree(hmem);
            Err(format!("SetClipboardData({format}) failed: {e}"))
        }
    }
}

/// Copies a decoded premultiplied BGRA frame onto the Windows clipboard as PNG + CF_DIBV5 +
/// CF_DIB at once (all straight-alpha, see the module docs), preserving the full alpha
/// channel without dark edges.
pub fn copy_frame_to_clipboard(hwnd: HWND, img: &DecodedFrame) -> Result<(), String> {
    byte_len_of(img)?;
    let png_bytes = frame_to_png_bytes(img)?;
    let dibv5_bytes = frame_to_dibv5_bytes(img);
    let dib_bytes = frame_to_dib_bytes(img);
    let png_format = png_clipboard_format();
    if png_format == 0 {
        return Err("RegisterClipboardFormatW(PNG) failed".to_string());
    }

    unsafe {
        open_clipboard_with_retry(hwnd)?;
        let res = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
            let h_png = alloc_global_bytes(&png_bytes)?;
            set_clipboard_global(png_format, h_png)?;
            let h_v5 = alloc_global_bytes(&dibv5_bytes)?;
            set_clipboard_global(CF_DIBV5.0 as u32, h_v5)?;
            let h_dib = alloc_global_bytes(&dib_bytes)?;
            set_clipboard_global(CF_DIB.0 as u32, h_dib)?;
            Ok(())
        })();
        let _ = CloseClipboard();
        res
    }
}

/// P3-1: copies plain text as `CF_UNICODETEXT` (UTF-16, NUL-terminated) onto the
/// clipboard. The canvas colour eyedropper uses it to put the picked `#RRGGBB` on the
/// clipboard; the whole clipboard is replaced, exactly like copying an image does.
pub fn copy_text_to_clipboard(hwnd: HWND, text: &str) -> Result<(), String> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * std::mem::size_of::<u16>();
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, byte_len) };
    unsafe {
        open_clipboard_with_retry(hwnd)?;
        let res = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
            let hmem = alloc_global_bytes(bytes)?;
            set_clipboard_global(CF_UNICODETEXT.0 as u32, hmem)?;
            Ok(())
        })();
        let _ = CloseClipboard();
        res
    }
}

// ---------------------------------------------------------------------------
// Clipboard read: PNG → CF_DIBV5 → CF_DIB → CF_HDROP
// ---------------------------------------------------------------------------

/// Runs `f` with the clipboard open and always closes it again.
fn with_open_clipboard<R>(hwnd: HWND, f: impl FnOnce() -> R) -> Result<R, ClipboardError> {
    unsafe {
        open_clipboard_with_retry(hwnd).map_err(ClipboardError::Failed)?;
        let out = f();
        let _ = CloseClipboard();
        Ok(out)
    }
}

/// Copies the raw bytes of a global-memory clipboard format. Must be called with the
/// clipboard open. Returns `None` when the format is absent or holds no data.
unsafe fn clipboard_bytes(format: u32) -> Option<Vec<u8>> {
    if IsClipboardFormatAvailable(format).is_err() {
        return None;
    }
    let handle = GetClipboardData(format).ok()?;
    if handle.0.is_null() {
        return None;
    }
    let hglobal = HGLOBAL(handle.0);
    let ptr = GlobalLock(hglobal) as *const u8;
    if ptr.is_null() {
        return None;
    }
    let size = GlobalSize(hglobal);
    let bytes = if size > 0 {
        Some(std::slice::from_raw_parts(ptr, size).to_vec())
    } else {
        None
    };
    let _ = GlobalUnlock(hglobal);
    bytes
}

/// Reads a `CF_HDROP` clipboard payload into its path list. Must be called with the
/// clipboard open (the HDROP stays owned by the clipboard).
unsafe fn clipboard_hdrop_paths() -> Option<Vec<PathBuf>> {
    if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_err() {
        return None;
    }
    let handle = GetClipboardData(CF_HDROP.0 as u32).ok()?;
    if handle.0.is_null() {
        return None;
    }
    Some(hdrop_paths(HDROP(handle.0)))
}

fn asset_from_frame(frame: DecodedFrame, label: &str) -> DecodedAsset {
    DecodedAsset {
        width: frame.width,
        height: frame.height,
        frames: vec![frame],
        format_label: label.to_string(),
        decode_ms: 0,
        svg_tree: None,
        svg_raster_scale: 1.0,
    }
}

/// Reads every supported source from the clipboard for the multi-image stitcher. Clipboard
/// file lists are returned in full; image payloads are returned as their decoded first frame.
pub fn paste_stitch_sources_from_clipboard(
    hwnd: HWND,
) -> Result<Vec<ClipboardStitchSource>, ClipboardError> {
    let files =
        with_open_clipboard(hwnd, || unsafe { clipboard_hdrop_paths() })?.unwrap_or_default();
    let mut paths: Vec<PathBuf> = files.into_iter().filter(|p| p.is_file()).collect();
    if !paths.is_empty() {
        return Ok(paths.drain(..).map(ClipboardStitchSource::Path).collect());
    }

    let mut last_err: Option<String> = None;
    if let Some(bytes) =
        with_open_clipboard(hwnd, || unsafe { clipboard_bytes(png_clipboard_format()) })?
            .filter(|b| !b.is_empty())
    {
        match decode_png_to_frame(&bytes) {
            Ok(frame) => return Ok(vec![ClipboardStitchSource::Frame(frame)]),
            Err(e) => last_err = Some(e),
        }
    }
    for format in [CF_DIBV5.0 as u32, CF_DIB.0 as u32] {
        if let Some(bytes) = with_open_clipboard(hwnd, || unsafe { clipboard_bytes(format) })?
            .filter(|b| !b.is_empty())
        {
            match decode_dib_to_frame(&bytes) {
                Ok(frame) => return Ok(vec![ClipboardStitchSource::Frame(frame)]),
                Err(e) => last_err = Some(e),
            }
        }
    }
    match last_err {
        Some(e) => Err(ClipboardError::Failed(e)),
        None => Err(ClipboardError::Empty),
    }
}

/// Pastes the clipboard image as a `DecodedAsset`: tries the `"PNG"` format first, then
/// `CF_DIBV5`, then `CF_DIB`, and finally a `CF_HDROP` file list. A corrupt payload falls
/// through to the next candidate, so e.g. a bad PNG next to a valid CF_DIBV5 still pastes.
pub fn paste_image_from_clipboard(hwnd: HWND) -> Result<ClipboardImage, ClipboardError> {
    let mut last_err: Option<String> = None;

    if let Some(bytes) =
        with_open_clipboard(hwnd, || unsafe { clipboard_bytes(png_clipboard_format()) })?
            .filter(|b| !b.is_empty())
    {
        match decode_png_to_frame(&bytes) {
            Ok(frame) => {
                return Ok(ClipboardImage {
                    asset: asset_from_frame(frame, "PNG"),
                    source_path: None,
                })
            }
            Err(e) => last_err = Some(e),
        }
    }

    for format in [CF_DIBV5.0 as u32, CF_DIB.0 as u32] {
        if let Some(bytes) = with_open_clipboard(hwnd, || unsafe { clipboard_bytes(format) })?
            .filter(|b| !b.is_empty())
        {
            match decode_dib_to_frame(&bytes) {
                Ok(frame) => {
                    return Ok(ClipboardImage {
                        asset: asset_from_frame(frame, "PNG"),
                        source_path: None,
                    })
                }
                Err(e) => last_err = Some(e),
            }
        }
    }

    let files =
        with_open_clipboard(hwnd, || unsafe { clipboard_hdrop_paths() })?.unwrap_or_default();
    for path in files {
        if !path.is_file() {
            continue;
        }
        // A file list may contain non-image files (mixed selection): skip those and keep
        // looking for the first decodable picture before declaring the clipboard empty.
        if let Ok(asset) = decode::decode_image(&path) {
            return Ok(ClipboardImage {
                asset,
                source_path: Some(path),
            });
        }
    }

    match last_err {
        Some(e) => Err(ClipboardError::Failed(e)),
        None => Err(ClipboardError::Empty),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Memory::GMEM_ZEROINIT;

    /// 2×2 fixture with one pixel of each alpha class (premultiplied BGRA):
    /// row 0: fully transparent | semi-transparent red (50%)
    /// row 1: semi-transparent green (50%) | opaque blue
    fn sample_frame() -> DecodedFrame {
        DecodedFrame {
            width: 2,
            height: 2,
            pixels_pbgra: vec![
                0, 0, 0, 0, // transparent
                0, 0, 128, 128, // red @ 50%: straight (0,0,255,128) premult → (0,0,128,128)
                0, 128, 0,
                128, // green @ 50%: straight (0,255,0,128) premult → (0,128,0,128)
                255, 0, 0, 255, // opaque blue
            ],
            delay_ms: 0,
        }
    }

    fn px(frame: &DecodedFrame, x: u32, y: u32) -> [u8; 4] {
        let o = ((y * frame.width + x) * 4) as usize;
        [
            frame.pixels_pbgra[o],
            frame.pixels_pbgra[o + 1],
            frame.pixels_pbgra[o + 2],
            frame.pixels_pbgra[o + 3],
        ]
    }

    #[test]
    fn straight_conversion_roundtrip_keeps_transparency_and_colour() {
        let frame = sample_frame();
        let straight = pbgra_to_straight_bgra(&frame.pixels_pbgra);
        assert_eq!(
            straight,
            vec![
                0, 0, 0, 0, // transparent collapses to zero — never a premultiplied black
                0, 0, 255, 128, // semi red comes back at full 255, not the premultiplied 128
                0, 255, 0, 128, 255, 0, 0, 255,
            ]
        );
        let premult = straight_bgra_to_pbgra(&straight);
        assert_eq!(
            premult, frame.pixels_pbgra,
            "round trip must be lossless here"
        );

        // A non-trivial semi-transparent colour stays within ±1 after both conversions.
        let src: Vec<u8> = vec![40, 120, 200, 96];
        let rt = pbgra_to_straight_bgra(&straight_bgra_to_pbgra(&src));
        assert_eq!(rt[3], 96);
        for c in 0..3 {
            assert!(
                (rt[c] as i32 - src[c] as i32).abs() <= 1,
                "channel {c}: {} vs {}",
                rt[c],
                src[c]
            );
        }
        // Premultiplying straight white at 50% gives the classic mid-grey, and the inverse
        // must restore full white — writing premultiplied data as straight would decode to 64.
        let premult = straight_bgra_to_pbgra(&[255, 255, 255, 128]);
        assert_eq!(premult, vec![128, 128, 128, 128]);
        assert_eq!(pbgra_to_straight_bgra(&premult), vec![255, 255, 255, 128]);
    }

    #[test]
    fn png_export_is_standard_straight_alpha_rgba() {
        let frame = sample_frame();
        let bytes = frame_to_png_bytes(&frame).expect("PNG encode");
        // Signature + IHDR fields: 8-bit, colour type 6 (RGBA), no tRNS chunk.
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(
            u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            2
        );
        assert_eq!(
            u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
            2
        );
        assert_eq!(bytes[24], 8, "bit depth");
        assert_eq!(bytes[25], 6, "colour type RGBA");
        assert!(!bytes.windows(4).any(|w| w == b"tRNS"));

        let decoded = decode_png_to_frame(&bytes).expect("PNG decode");
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(px(&decoded, 0, 0), [0, 0, 0, 0]);
        assert_eq!(px(&decoded, 1, 0), [0, 0, 128, 128]);
        assert_eq!(px(&decoded, 0, 1), [0, 128, 0, 128]);
        assert_eq!(px(&decoded, 1, 1), [255, 0, 0, 255]);
        // If the encoder had written premultiplied pixels as straight, decoding would
        // premultiply a second time and the semi red would land at 64 instead of 128.
        assert_ne!(px(&decoded, 1, 0)[2], 64);
    }

    #[test]
    fn png_bytes_decode_with_system_wic_decoder() {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        // Semi-transparent non-trivial colour (b=40,g=120,r=200 @ a=122) + semi white +
        // transparent + opaque red.
        let premult_semi = straight_bgra_to_pbgra(&[40, 120, 200, 122]);
        let mut pixels = vec![0u8; 16];
        pixels[0..4].copy_from_slice(&premult_semi);
        pixels[4..8].copy_from_slice(&[128, 128, 128, 128]); // semi white (straight 255,255,255,128)
        pixels[8..12].copy_from_slice(&[0, 0, 0, 0]);
        pixels[12..16].copy_from_slice(&[0, 0, 255, 255]); // opaque red
        let fx = DecodedFrame {
            width: 2,
            height: 2,
            pixels_pbgra: pixels,
            delay_ms: 0,
        };
        let bytes = frame_to_png_bytes(&fx).expect("PNG encode");
        let path = std::env::temp_dir().join(format!(
            "glassview-clipboard-wic-{}.png",
            std::process::id()
        ));
        std::fs::write(&path, &bytes).expect("write temp png");
        let decoded = decode::decode_image(&path).expect("WIC must decode our PNG");
        let _ = std::fs::remove_file(&path);
        assert_eq!((decoded.width, decoded.height), (2, 2));
        let got = &decoded.frames[0].pixels_pbgra;
        // Straight → WIC premultiply lands within ±1 of the original premultiplied values.
        for c in 0..3 {
            assert!(
                (got[c] as i32 - premult_semi[c] as i32).abs() <= 1,
                "c{c}: {} vs {}",
                got[c],
                premult_semi[c]
            );
        }
        assert_eq!(got[3], 122);
        assert_eq!(&got[4..8], &[128, 128, 128, 128]);
        assert_eq!(&got[8..12], &[0, 0, 0, 0]);
        assert_eq!(&got[12..16], &[0, 0, 255, 255]);
    }

    #[test]
    fn png_decoder_accepts_rgb_and_grayscale_payloads() {
        // RGB PNG without an alpha channel → opaque premultiplied BGRA.
        let mut rgb_png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut rgb_png, 1, 1);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[10, 20, 30]).unwrap();
            w.finish().unwrap();
        }
        let frame = decode_png_to_frame(&rgb_png).expect("RGB PNG");
        assert_eq!(px(&frame, 0, 0), [30, 20, 10, 255]);

        // Grayscale + alpha PNG → premultiplied BGRA with the gray value in all channels.
        let mut ga_png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut ga_png, 1, 1);
            enc.set_color(png::ColorType::GrayscaleAlpha);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[200, 128]).unwrap();
            w.finish().unwrap();
        }
        let frame = decode_png_to_frame(&ga_png).expect("GrayAlpha PNG");
        let p = px(&frame, 0, 0);
        assert_eq!(p[3], 128);
        assert!(
            p[0].abs_diff(100) <= 1 && p[0] == p[1] && p[1] == p[2],
            "{p:?}"
        );

        // Garbage and truncated PNGs are rejected, never panic.
        assert!(decode_png_to_frame(b"not a png at all").is_err());
        let bytes = frame_to_png_bytes(&sample_frame()).unwrap();
        assert!(decode_png_to_frame(&bytes[..bytes.len() / 2]).is_err());
    }

    #[test]
    fn png_roundtrip_keeps_every_alpha_class() {
        let frame = sample_frame();
        let decoded = decode_png_to_frame(&frame_to_png_bytes(&frame).unwrap()).expect("roundtrip");
        assert_eq!(decoded.pixels_pbgra, frame.pixels_pbgra);
    }

    #[test]
    fn dibv5_payload_has_alpha_mask_and_straight_pixels() {
        let frame = sample_frame();
        let dib = frame_to_dibv5_bytes(&frame);
        assert_eq!(dib.len(), DIBV5_HEADER_SIZE + 16);
        assert_eq!(read_u32_le(&dib, 0), 124); // bV5Size
        assert_eq!(read_u32_le(&dib, 4) as i32, 2); // width
        assert_eq!(read_u32_le(&dib, 8) as i32, -2); // negative = top-down
        assert_eq!(read_u16_le(&dib, 12), 1); // planes
        assert_eq!(read_u16_le(&dib, 14), 32); // bit count
        assert_eq!(read_u32_le(&dib, 16), BI_BITFIELDS.0); // compression
        assert_eq!(read_u32_le(&dib, 20) as usize, 16); // bV5SizeImage
        assert_eq!(read_u32_le(&dib, 40), 0x00FF_0000); // red mask
        assert_eq!(read_u32_le(&dib, 44), 0x0000_FF00); // green mask
        assert_eq!(read_u32_le(&dib, 48), 0x0000_00FF); // blue mask
        assert_eq!(read_u32_le(&dib, 52), 0xFF00_0000); // alpha mask
        assert_eq!(read_u32_le(&dib, 56), LCS_SRGB); // colour space
                                                     // Pixels are stored STRAIGHT: semi red is (0,0,255,128), not the premult (0,0,128,128).
        assert_eq!(
            &dib[DIBV5_HEADER_SIZE..],
            &[0, 0, 0, 0, 0, 0, 255, 128, 0, 255, 0, 128, 255, 0, 0, 255]
        );

        let decoded = decode_dib_to_frame(&dib).expect("DIBV5 decode");
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.pixels_pbgra, frame.pixels_pbgra);
    }

    #[test]
    fn dib_payload_is_32bpp_rgb_with_straight_pixels() {
        let frame = sample_frame();
        let dib = frame_to_dib_bytes(&frame);
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(read_u32_le(&dib, 0), 40);
        assert_eq!(read_u32_le(&dib, 4) as i32, 2);
        assert_eq!(read_u32_le(&dib, 8) as i32, -2);
        assert_eq!(read_u16_le(&dib, 14), 32);
        assert_eq!(read_u32_le(&dib, 16), BI_RGB.0);
        assert_eq!(
            &dib[40..],
            &[0, 0, 0, 0, 0, 0, 255, 128, 0, 255, 0, 128, 255, 0, 0, 255]
        );
        let decoded = decode_dib_to_frame(&dib).expect("DIB decode");
        assert_eq!(decoded.pixels_pbgra, frame.pixels_pbgra);
    }

    #[test]
    fn dib_reader_treats_legacy_zero_alpha_32bpp_as_opaque() {
        // GDI screen captures: 32bpp BI_RGB with every fourth byte zero → opaque, not a hole.
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&1i32.to_le_bytes());
        dib.extend_from_slice(&1i32.to_le_bytes()); // bottom-up
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes());
        dib.extend_from_slice(&4u32.to_le_bytes());
        dib.extend_from_slice(&[0u8; 16]);
        dib.extend_from_slice(&[10, 20, 30, 0]);
        let decoded = decode_dib_to_frame(&dib).expect("legacy DIB");
        assert_eq!(px(&decoded, 0, 0), [10, 20, 30, 255]);
    }

    #[test]
    fn dib_reader_handles_bottom_up_24bpp_and_custom_bitfields() {
        // 2×2 24bpp bottom-up: stored row 0 = bottom (blue, red), row 1 = top (green, white).
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&2i32.to_le_bytes());
        dib.extend_from_slice(&2i32.to_le_bytes()); // positive height = bottom-up
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&24u16.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes());
        dib.extend_from_slice(&16u32.to_le_bytes());
        dib.extend_from_slice(&[0u8; 16]);
        dib.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0]); // bottom: blue, red (+2 pad)
        dib.extend_from_slice(&[0, 255, 0, 255, 255, 255, 0, 0]); // top: green, white
        let decoded = decode_dib_to_frame(&dib).expect("24bpp DIB");
        assert_eq!(
            px(&decoded, 0, 0),
            [0, 255, 0, 255],
            "top-left is green → rows flipped"
        );
        assert_eq!(px(&decoded, 1, 0), [255, 255, 255, 255]);
        assert_eq!(px(&decoded, 0, 1), [255, 0, 0, 255], "bottom-left is blue");
        assert_eq!(px(&decoded, 1, 1), [0, 0, 255, 255], "bottom-right is red");

        // BITMAPV5HEADER with RGBA masks in a non-BGRA byte order (R=low byte, B=high byte).
        let mut v5 = Vec::new();
        v5.extend_from_slice(&124u32.to_le_bytes());
        v5.extend_from_slice(&1i32.to_le_bytes());
        v5.extend_from_slice(&(-1i32).to_le_bytes());
        v5.extend_from_slice(&1u16.to_le_bytes());
        v5.extend_from_slice(&32u16.to_le_bytes());
        v5.extend_from_slice(&3u32.to_le_bytes());
        v5.extend_from_slice(&4u32.to_le_bytes());
        v5.extend_from_slice(&[0u8; 16]); // xpels..clrimportant (offsets 24..40)
        v5.extend_from_slice(&0x0000_00FFu32.to_le_bytes()); // red mask  = byte 0
        v5.extend_from_slice(&0x0000_FF00u32.to_le_bytes()); // green mask = byte 1
        v5.extend_from_slice(&0x00FF_0000u32.to_le_bytes()); // blue mask  = byte 2
        v5.extend_from_slice(&0xFF00_0000u32.to_le_bytes()); // alpha mask = byte 3
        v5.resize(124, 0);
        v5.extend_from_slice(&[255, 0, 0, 128]); // r=255, g=0, b=0, a=128
        let decoded = decode_dib_to_frame(&v5).expect("bitfields V5");
        assert_eq!(
            px(&decoded, 0, 0),
            [0, 0, 128, 128],
            "red recovered via masks, not byte order"
        );
    }

    #[test]
    fn dib_reader_rejects_truncated_and_unsupported_payloads() {
        assert!(decode_dib_to_frame(&[0u8; 10]).is_err());
        let mut bad_depth = frame_to_dib_bytes(&sample_frame());
        bad_depth[14..16].copy_from_slice(&8u16.to_le_bytes());
        assert!(decode_dib_to_frame(&bad_depth).is_err());
        let mut truncated = frame_to_dib_bytes(&sample_frame());
        truncated.truncate(48);
        assert!(decode_dib_to_frame(&truncated).is_err());
        let mut bad_header = vec![0u8; 64];
        bad_header[0..4].copy_from_slice(&9999u32.to_le_bytes());
        assert!(decode_dib_to_frame(&bad_header).is_err());
    }

    #[test]
    fn hdrop_paths_reads_long_paths_without_truncation() {
        // A DROPFILES block: DWORD pFiles (offset), POINT pt, BOOL fNC, BOOL fWide = 20 bytes,
        // followed by a double-NUL-terminated UTF-16 file list.
        let long_path = format!(
            "C:\\{}\\final.png",
            "very_long_directory_segment\\".repeat(56)
        );
        assert!(
            long_path.len() > 1500,
            "fixture must exceed the old 1024-char buffer"
        );
        let second = "D:\\pics\\b.png".to_string();

        let mut block = Vec::new();
        block.extend_from_slice(&20u32.to_le_bytes());
        block.extend_from_slice(&[0u8; 12]); // pt (8) + fNC (4)
        block.extend_from_slice(&1u32.to_le_bytes()); // fWide = TRUE
        for ch in long_path.encode_utf16() {
            block.extend_from_slice(&ch.to_le_bytes());
        }
        block.extend_from_slice(&0u16.to_le_bytes());
        for ch in second.encode_utf16() {
            block.extend_from_slice(&ch.to_le_bytes());
        }
        block.extend_from_slice(&0u16.to_le_bytes());
        block.extend_from_slice(&0u16.to_le_bytes());

        unsafe {
            let hmem =
                GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, block.len()).expect("alloc HDROP");
            let ptr = GlobalLock(hmem) as *mut u8;
            std::ptr::copy_nonoverlapping(block.as_ptr(), ptr, block.len());
            let _ = GlobalUnlock(hmem);

            let paths = hdrop_paths(HDROP(hmem.0));
            let _ = GlobalFree(hmem);

            assert_eq!(paths.len(), 2, "both list entries are returned");
            assert_eq!(
                paths[0],
                PathBuf::from(&long_path),
                "no truncation past 1024 chars"
            );
            assert_eq!(paths[1], PathBuf::from(&second));
        }
    }
}

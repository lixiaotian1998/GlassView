pub mod anim;
pub mod exif;
pub mod extra_formats;
pub mod svg;
pub mod thumbs;
pub mod wic;

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA8 pixels (ready for Direct2D `DXGI_FORMAT_B8G8R8A8_UNORM` upload)
    pub pixels_pbgra: Vec<u8>,
    pub delay_ms: u32,
}

#[derive(Clone)]
pub struct DecodedAsset {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<DecodedFrame>,
    pub format_label: String,
    pub decode_ms: u64,
    /// Retained parsed SVG tree for crisp viewport re-rasterization when zooming in.
    pub svg_tree: Option<Arc<resvg::usvg::Tree>>,
    pub svg_raster_scale: f32,
}

impl DecodedAsset {
    pub fn primary_frame(&self) -> &DecodedFrame {
        &self.frames[0]
    }

    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }

    pub fn approx_bytes(&self) -> usize {
        self.frames.iter().map(|f| f.pixels_pbgra.len()).sum()
    }
}

#[derive(Clone, Debug)]
pub enum DecodeError {
    MissingSystemCodec {
        format: String,
        store_uri: String,
        detail: String,
    },
    Failed(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::MissingSystemCodec { format, detail, .. } => {
                write!(f, "系统缺少 {format} 解码扩展 ({detail})")
            }
            DecodeError::Failed(msg) => write!(f, "{msg}"),
        }
    }
}

/// P2-3: why a save of the current picture would lose information — a multi-frame
/// animation would be flattened to its current single frame, or an SVG vector drawing
/// would be rasterized into pixels. Drives the glass risk dialog shown before Ctrl+S /
/// 保存 on such files (另存为副本（推荐）/ 仍继续 / 取消).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticRasterRisk {
    /// Multi-frame GIF / animated WebP: saving writes a single static frame.
    Animated,
    /// Multi-page TIFF: the viewer only renders page 1 and an in-place save would drop
    /// every remaining page, so the save flow must force Save As.
    MultiPageTiff,
    /// SVG / SVGZ vector drawing: saving rasterizes it into a bitmap.
    Svg,
}

impl StaticRasterRisk {
    pub fn as_str(self) -> &'static str {
        match self {
            StaticRasterRisk::Animated => "animated",
            StaticRasterRisk::MultiPageTiff => "multipage_tiff",
            StaticRasterRisk::Svg => "svg",
        }
    }
}

/// P2-3: decides whether saving the current picture in place needs the static-rasterization
/// warning. Pure so the rule is unit-tested without a window:
/// - SVG (by extension or because the decoder kept a vector tree) -> `Svg`;
/// - more than one decoded frame (GIF / animated WebP) -> `Animated`;
/// - a single static frame -> `None` (plain overwrite, no warning).
pub fn static_raster_risk(
    path: Option<&Path>,
    frame_count: usize,
    has_svg_tree: bool,
) -> Option<StaticRasterRisk> {
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if has_svg_tree || ext == "svg" || ext == "svgz" {
        return Some(StaticRasterRisk::Svg);
    }
    if frame_count > 1 {
        return Some(StaticRasterRisk::Animated);
    }
    None
}

/// True when `path` is a TIFF/TIF with more than one page according to WIC. Used by the
/// save flow to force Save As so overwriting cannot silently discard the remaining pages.
pub fn is_multipage_tiff(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "tif" && ext != "tiff" {
        return false;
    }
    wic::wic_frame_count(path) > 1
}

/// Displayed dimensions of a source image, used by the stitcher before it commits
/// to decoding every pixel buffer. This reads headers only for every supported
/// container and applies the same EXIF orientation rule as `decode_with_wic`.
pub fn probe_dimensions(path: &Path) -> Result<(u32, u32), String> {
    let header = read_header_bytes(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if is_svg_magic(&header, &ext) {
        return svg::probe_svg_dimensions(path);
    }
    if header.len() >= 6 && (&header[0..6] == b"GIF87a" || &header[0..6] == b"GIF89a") {
        let w = u16::from_le_bytes([header[6], header[7]]) as u32;
        let h = u16::from_le_bytes([header[8], header[9]]) as u32;
        return if w > 0 && h > 0 {
            Ok((w, h))
        } else {
            Err("GIF has zero dimensions".to_string())
        };
    }
    if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
        let raw = std::fs::read(path).map_err(|e| e.to_string())?;
        let decoder =
            image_webp::WebPDecoder::new(std::io::Cursor::new(&raw)).map_err(|e| e.to_string())?;
        let (w, h) = decoder.dimensions();
        return if w > 0 && h > 0 {
            Ok((w, h))
        } else {
            Err("WebP has zero dimensions".to_string())
        };
    }
    if header.len() >= 26 && &header[0..4] == b"8BPS" {
        let w = u32::from_be_bytes([header[18], header[19], header[20], header[21]]);
        let h = u32::from_be_bytes([header[14], header[15], header[16], header[17]]);
        return if w > 0 && h > 0 {
            Ok((w, h))
        } else {
            Err("PSD has zero dimensions".to_string())
        };
    }
    if header.len() >= 12 && &header[0..4] == b"qoif" {
        let w = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        let h = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
        return if w > 0 && h > 0 {
            Ok((w, h))
        } else {
            Err("QOI has zero dimensions".to_string())
        };
    }
    if ext == "tga" && header.len() >= 16 {
        let w = u16::from_le_bytes([header[12], header[13]]) as u32;
        let h = u16::from_le_bytes([header[14], header[15]]) as u32;
        return if w > 0 && h > 0 {
            Ok((w, h))
        } else {
            Err("TGA has zero dimensions".to_string())
        };
    }
    if header.len() >= 2 && header[0] == b'P' && matches!(header[1], b'5' | b'6') {
        let raw = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut pos = 2usize;
        let mut tokens = [0u32; 3];
        for slot in &mut tokens {
            while pos < raw.len() {
                if raw[pos] == b'#' {
                    while pos < raw.len() && raw[pos] != b'\n' {
                        pos += 1;
                    }
                } else if raw[pos].is_ascii_whitespace() {
                    pos += 1;
                } else {
                    break;
                }
            }
            let start = pos;
            while pos < raw.len() && !raw[pos].is_ascii_whitespace() {
                pos += 1;
            }
            let s = std::str::from_utf8(&raw[start..pos])
                .map_err(|_| "Invalid PNM header text".to_string())?;
            *slot = s
                .parse::<u32>()
                .map_err(|_| "Invalid PNM number".to_string())?;
        }
        return if tokens[0] > 0 && tokens[1] > 0 && tokens[2] > 0 && tokens[2] <= 255 {
            Ok((tokens[0], tokens[1]))
        } else {
            Err("Unsupported PNM dimensions or maxval".to_string())
        };
    }
    wic::probe_with_wic(path).map(|(w, h, _)| (w, h))
}

/// Converts straight RGBA8 to premultiplied BGRA8 for Direct2D / DXGI composition.
pub fn rgba_to_pbgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        let a = px[3] as u16;
        if a == 255 {
            out.push(px[2]);
            out.push(px[1]);
            out.push(px[0]);
            out.push(255);
        } else if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let b = ((px[2] as u16 * a + 127) / 255) as u8;
            let g = ((px[1] as u16 * a + 127) / 255) as u8;
            let r = ((px[0] as u16 * a + 127) / 255) as u8;
            out.push(b);
            out.push(g);
            out.push(r);
            out.push(px[3]);
        }
    }
    out
}

/// Layered magic-byte router:
/// Tier 1 (PNG/JPG/BMP/TIFF/ICO) -> Fast Windows WIC
/// Tier 2 (GIF / WebP static+anim) -> Pure-Rust frame decoders
/// Tier 3 (SVG / SVGZ) -> resvg + usvg full vector engine
/// Tier 4 (HEIC/AVIF/RAW) -> WIC system codecs + graceful Store guidance
/// Tier 5 (PSD/QOI/TGA/PPM) -> Zero-dep pure-Rust decoders
pub fn decode_image(path: &Path) -> Result<DecodedAsset, DecodeError> {
    let start = Instant::now();
    let header = read_header_bytes(path).map_err(DecodeError::Failed)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut asset = if is_svg_magic(&header, &ext) {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        svg::decode_svg(path, &raw).map_err(DecodeError::Failed)?
    } else if header.len() >= 6 && (&header[0..6] == b"GIF87a" || &header[0..6] == b"GIF89a") {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        anim::decode_gif(&raw).map_err(DecodeError::Failed)?
    } else if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        anim::decode_webp(&raw).map_err(DecodeError::Failed)?
    } else if header.len() >= 4 && &header[0..4] == b"8BPS" {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        extra_formats::decode_psd(&raw).map_err(DecodeError::Failed)?
    } else if header.len() >= 4 && &header[0..4] == b"qoif" {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        extra_formats::decode_qoi(&raw).map_err(DecodeError::Failed)?
    } else if ext == "tga" {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        extra_formats::decode_tga(&raw).map_err(DecodeError::Failed)?
    } else if header.len() >= 2 && header[0] == b'P' && matches!(header[1], b'5' | b'6') {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        extra_formats::decode_pnm(&raw).map_err(DecodeError::Failed)?
    } else {
        match wic::decode_with_wic(path) {
            Ok(mut wic_asset) => {
                wic_asset.format_label = detect_wic_label(&header, &ext);
                wic_asset
            }
            Err(err) => {
                if let Some((fmt, uri)) = missing_store_codec_hint(&ext) {
                    return Err(DecodeError::MissingSystemCodec {
                        format: fmt.to_string(),
                        store_uri: uri.to_string(),
                        detail: err,
                    });
                }
                return Err(DecodeError::Failed(err));
            }
        }
    };

    asset.decode_ms = start.elapsed().as_millis() as u64;
    Ok(asset)
}

/// Decodes only the first frame of `path`. Used by the stitcher so animated GIF/WebP
/// sources do not allocate every frame when only the first frame is ever composited.
pub fn decode_image_first_frame(path: &Path) -> Result<DecodedFrame, DecodeError> {
    let header = read_header_bytes(path).map_err(DecodeError::Failed)?;

    if header.len() >= 6 && (&header[0..6] == b"GIF87a" || &header[0..6] == b"GIF89a") {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        return anim::decode_gif_first_frame(&raw).map_err(DecodeError::Failed);
    }
    if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
        let raw = std::fs::read(path).map_err(|e| DecodeError::Failed(e.to_string()))?;
        return anim::decode_webp_first_frame(&raw).map_err(DecodeError::Failed);
    }

    let asset = decode_image(path)?;
    asset
        .frames
        .into_iter()
        .next()
        .ok_or_else(|| DecodeError::Failed("图片没有可解码的帧".to_string()))
}

fn read_header_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let mut f = File::open(path).map_err(|e| format!("无法打开文件 {}: {e}", path.display()))?;
    let mut buf = vec![0u8; 64];
    let n = f
        .read(&mut buf)
        .map_err(|e| format!("读取文件头失败: {e}"))?;
    buf.truncate(n);
    Ok(buf)
}

fn is_svg_magic(header: &[u8], ext: &str) -> bool {
    if ext == "svg" || ext == "svgz" {
        return true;
    }
    let trimmed = header
        .iter()
        .skip_while(|b| b.is_ascii_whitespace() || **b == 0xEF || **b == 0xBB || **b == 0xBF)
        .copied()
        .collect::<Vec<u8>>();
    trimmed.starts_with(b"<svg") || trimmed.starts_with(b"<?xml") && ext == "svg"
}

fn detect_wic_label(header: &[u8], ext: &str) -> String {
    if header.len() >= 8 && &header[0..8] == b"\x89PNG\r\n\x1a\n" {
        "PNG".to_string()
    } else if header.len() >= 3 && header[0] == 0xFF && header[1] == 0xD8 && header[2] == 0xFF {
        "JPEG".to_string()
    } else if header.len() >= 2 && &header[0..2] == b"BM" {
        "BMP".to_string()
    } else if header.len() >= 4 && (&header[0..4] == b"II*\0" || &header[0..4] == b"MM\0*") {
        "TIFF".to_string()
    } else if header.len() >= 4 && header[0..4] == [0, 0, 1, 0] {
        "ICO".to_string()
    } else if !ext.is_empty() {
        ext.to_ascii_uppercase()
    } else {
        "IMAGE".to_string()
    }
}

fn missing_store_codec_hint(ext: &str) -> Option<(&'static str, &'static str)> {
    match ext {
        "heic" | "heif" => Some((
            "HEIC/HEIF",
            "ms-windows-store://pdp/?productid=9PMMSR1CGPWG",
        )),
        "avif" => Some(("AVIF", "ms-windows-store://pdp/?productid=9MVZQVXJBQ9V")),
        "cr2" | "cr3" | "nef" | "arw" | "dng" | "rw2" | "orf" | "raf" => {
            Some(("RAW", "ms-windows-store://pdp/?productid=9NCTDW2W1BH8"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_inline_svg_with_gradient_and_text() {
        let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80">
            <rect width="120" height="80" rx="12" fill="#38bdf8"/>
            <circle cx="60" cy="40" r="22" fill="#ffffff" fill-opacity="0.8"/>
        </svg>"##;
        let asset = svg::decode_svg(Path::new("test.svg"), svg_bytes).expect("SVG should decode");
        assert!(asset.width >= 120);
        assert!(asset.height >= 80);
        assert_eq!(asset.format_label, "SVG");
        assert!(asset.svg_tree.is_some());
    }

    #[test]
    fn static_raster_risk_flags_only_animations_and_svg() {
        use StaticRasterRisk::*;
        // Static pictures never trigger the dialog.
        assert_eq!(
            static_raster_risk(Some(Path::new("a/photo.jpg")), 1, false),
            None
        );
        assert_eq!(
            static_raster_risk(Some(Path::new("a/pic.png")), 1, false),
            None
        );
        assert_eq!(
            static_raster_risk(Some(Path::new("a/static.gif")), 1, false),
            None
        );
        assert_eq!(
            static_raster_risk(Some(Path::new("a/static.webp")), 1, false),
            None
        );
        assert_eq!(static_raster_risk(None, 1, false), None);

        // Multi-frame GIF / animated WebP (decoder produced >1 frame).
        assert_eq!(
            static_raster_risk(Some(Path::new("a/anim.gif")), 12, false),
            Some(Animated)
        );
        assert_eq!(
            static_raster_risk(Some(Path::new("a/anim.WEBP")), 2, false),
            Some(Animated)
        );
        // Frame count alone decides — even an odd extension is still an animation.
        assert_eq!(
            static_raster_risk(Some(Path::new("a/weird.bin")), 3, false),
            Some(Animated)
        );

        // SVG: by extension, by uppercase extension, or by the retained vector tree.
        assert_eq!(
            static_raster_risk(Some(Path::new("a/logo.svg")), 1, false),
            Some(Svg)
        );
        assert_eq!(
            static_raster_risk(Some(Path::new("a/LOGO.SVGZ")), 1, false),
            Some(Svg)
        );
        assert_eq!(
            static_raster_risk(Some(Path::new("a/noext")), 1, true),
            Some(Svg)
        );
        // SVG wins over the frame count (an SVG never animates in this app).
        assert_eq!(
            static_raster_risk(Some(Path::new("a/logo.svg")), 4, true),
            Some(Svg)
        );

        assert_eq!(Animated.as_str(), "animated");
        assert_eq!(StaticRasterRisk::MultiPageTiff.as_str(), "multipage_tiff");
        assert_eq!(Svg.as_str(), "svg");
    }

    #[test]
    fn multipage_tiff_detection_is_extension_scoped_and_safe_on_missing_files() {
        assert!(!is_multipage_tiff(Path::new("a/photo.png")));
        assert!(!is_multipage_tiff(Path::new("a/photo.tif")));
        assert!(!is_multipage_tiff(Path::new("a/photo.tiff")));
    }

    #[test]
    fn real_multipage_tiff_is_detected_and_first_page_still_decodes() {
        let path =
            std::env::temp_dir().join(format!("glassview-multipage-{}.tiff", std::process::id()));
        wic::encode_multipage_tiff_for_test(&path).expect("encode two-page TIFF");
        assert_eq!(wic::wic_frame_count(&path), 2);
        assert!(is_multipage_tiff(&path));
        let decoded = decode_image(&path).expect("decode first page");
        assert_eq!((decoded.width, decoded.height), (2, 2));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decode_inline_qoi_and_pnm_and_tga() {
        // Minimal 2x1 P6 PPM
        let ppm = b"P6\n2 1\n255\n\xFF\x00\x00\x00\xFF\x00";
        let asset = extra_formats::decode_pnm(ppm).expect("PPM should decode");
        assert_eq!((asset.width, asset.height), (2, 1));
        assert_eq!(asset.frames[0].pixels_pbgra[0..4], [0, 0, 255, 255]); // Red -> BGRA

        // Minimal 1x1 uncompressed 32-bit TGA (top-left origin)
        let mut tga = vec![0u8; 22];
        tga[2] = 2; // uncompressed truecolor
        tga[12] = 1; // width = 1
        tga[14] = 1; // height = 1
        tga[16] = 32; // 32bpp
        tga[17] = 0x20; // top-left
        tga[18..22].copy_from_slice(&[10, 20, 30, 255]); // BGRA
        let tga_asset = extra_formats::decode_tga(&tga).expect("TGA should decode");
        assert_eq!((tga_asset.width, tga_asset.height), (1, 1));
        assert_eq!(tga_asset.frames[0].pixels_pbgra[0..4], [10, 20, 30, 255]);
    }

    #[test]
    fn svg_probe_and_decode_dimensions_agree_across_scale_buckets() {
        let dir = std::env::temp_dir().join(format!("glassview-svg-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cases = [
            ("small.svg", 64u32, 64u32),
            ("medium.svg", 120, 80),
            ("large.svg", 4000, 2000),
        ];
        for (name, w, h) in cases {
            let path = dir.join(name);
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect width="{w}" height="{h}" fill="#38bdf8"/></svg>"##
            );
            std::fs::write(&path, svg).unwrap();
            let probed = probe_dimensions(&path).expect("probe SVG");
            let decoded = decode_image(&path).expect("decode SVG");
            assert_eq!(
                probed,
                (decoded.width, decoded.height),
                "SVG probe/decode mismatch for {name}"
            );
            assert_eq!(
                probed,
                svg::initial_raster_dimensions(w as f32, h as f32),
                "shared initial raster size for {name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn first_frame_decode_matches_full_decode_for_gif_and_webp() {
        // 1×1 GIF: a single transparent pixel (GIF89a header, logical screen 1×1).
        let gif = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";
        let full_gif = anim::decode_gif(gif).expect("full GIF decode");
        let first_gif = decode_image_first_frame_from_bytes_for_test(gif, "gif");
        assert_eq!(
            (first_gif.width, first_gif.height),
            (full_gif.width, full_gif.height)
        );
        assert_eq!(
            first_gif.pixels_pbgra, full_gif.frames[0].pixels_pbgra,
            "first-frame GIF pixels must equal full decode frame 0"
        );

        // 1×1 lossless WebP generated by the same encoder used for exports.
        let mut webp = Vec::new();
        let enc = image_webp::WebPEncoder::new(&mut webp);
        enc.encode(&[10, 20, 30, 255], 1, 1, image_webp::ColorType::Rgba8)
            .expect("encode webp fixture");
        let full_webp = anim::decode_webp(&webp).expect("full WebP decode");
        let first_webp = decode_image_first_frame_from_bytes_for_test(&webp, "webp");
        assert_eq!(
            (first_webp.width, first_webp.height),
            (full_webp.width, full_webp.height)
        );
        assert_eq!(
            first_webp.pixels_pbgra, full_webp.frames[0].pixels_pbgra,
            "first-frame WebP pixels must equal full decode frame 0"
        );
    }

    fn decode_image_first_frame_from_bytes_for_test(raw: &[u8], kind: &str) -> DecodedFrame {
        match kind {
            "gif" => anim::decode_gif_first_frame(raw).expect("first GIF frame"),
            "webp" => anim::decode_webp_first_frame(raw).expect("first WebP frame"),
            _ => unreachable!(),
        }
    }
}

use std::io::Read;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use flate2::read::GzDecoder;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

use super::{DecodedAsset, DecodedFrame};

/// Lazily loaded system font database so opening PNG/JPG pays ZERO font-scanning overhead.
static FONT_DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();

/// Initial raster scale for an SVG whose rendered size is `width`×`height`.
///
/// Kept in one place so the decoder, dimension probe and stitcher budget all agree
/// on the exact pixel buffer that `decode_svg` will produce.
pub fn initial_raster_scale(width: f32, height: f32) -> f32 {
    let max_dim = width.max(height).max(1.0);
    if max_dim < 512.0 {
        (1024.0 / max_dim).clamp(1.0, 16.0)
    } else if max_dim > 3840.0 {
        (3840.0 / max_dim).clamp(0.1, 1.0)
    } else {
        1.5
    }
}

/// Raster dimensions produced by `decode_svg` for an SVG tree of `width`×`height`.
pub fn initial_raster_dimensions(width: f32, height: f32) -> (u32, u32) {
    let scale = initial_raster_scale(width, height);
    let max_edge = 4096.0f32;
    let clamped_scale = scale.min(max_edge / width.max(height).max(1.0)).max(0.1);
    (
        (width.max(1.0) * clamped_scale).round().max(1.0) as u32,
        (height.max(1.0) * clamped_scale).round().max(1.0) as u32,
    )
}

fn font_db() -> Arc<usvg::fontdb::Database> {
    FONT_DB
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            // Fast path (~15ms): load core Windows Chinese + Latin UI fonts instead of scanning 400+ files
            let win_fonts = Path::new(r"C:\Windows\Fonts");
            let core_fonts = [
                "msyh.ttc",
                "msyhbd.ttc",
                "segoeui.ttf",
                "segoeuib.ttf",
                "arial.ttf",
                "consola.ttf",
            ];
            let mut loaded_any = false;
            for name in core_fonts {
                let p = win_fonts.join(name);
                if p.is_file() && db.load_font_file(&p).is_ok() {
                    loaded_any = true;
                }
            }
            if !loaded_any {
                db.load_system_fonts();
            }
            db.set_sans_serif_family("Microsoft YaHei");
            db.set_serif_family("Microsoft YaHei");
            db.set_monospace_family("Consolas");
            Arc::new(db)
        })
        .clone()
}

pub fn decode_svg(path: &Path, raw: &[u8]) -> Result<DecodedAsset, String> {
    // Handle .svgz (gzip-compressed SVG) transparently
    let xml_bytes: Vec<u8> = if raw.len() >= 2 && raw[0] == 0x1F && raw[1] == 0x8B {
        let mut decoder = GzDecoder::new(raw);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| format!("SVGZ gzip decompress failed: {e}"))?;
        out
    } else {
        raw.to_vec()
    };

    let mut opt = usvg::Options {
        resources_dir: path.parent().map(|p| p.to_path_buf()),
        ..Default::default()
    };
    // Only scan Windows system fonts if the SVG actually contains `<text` tags!
    if contains_ascii_ci(&xml_bytes, b"<text") {
        opt.fontdb = font_db();
    }

    let tree =
        usvg::Tree::from_data(&xml_bytes, &opt).map_err(|e| format!("SVG parse failed: {e}"))?;
    let tree = Arc::new(tree);

    let size = tree.size();
    let init_scale = initial_raster_scale(size.width(), size.height());

    let frame = rasterize_svg_tree(&tree, init_scale)?;

    Ok(DecodedAsset {
        width: frame.width,
        height: frame.height,
        frames: vec![frame],
        format_label: "SVG".to_string(),
        decode_ms: 0,
        svg_tree: Some(tree),
        svg_raster_scale: init_scale,
    })
}

/// Returns the raster size `decode_svg` will produce without allocating a pixmap.
pub fn probe_svg_dimensions(path: &Path) -> Result<(u32, u32), String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let xml_bytes: Vec<u8> = if raw.len() >= 2 && raw[0] == 0x1F && raw[1] == 0x8B {
        let mut decoder = GzDecoder::new(&raw[..]);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| format!("SVGZ gzip decompress failed: {e}"))?;
        out
    } else {
        raw
    };
    let opt = usvg::Options {
        resources_dir: path.parent().map(|p| p.to_path_buf()),
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(&xml_bytes, &opt).map_err(|e| e.to_string())?;
    let size = tree.size();
    Ok(initial_raster_dimensions(size.width(), size.height()))
}

/// Re-rasterizes an already-parsed SVG tree at a higher/target scale when the user zooms in.
pub fn rasterize_svg_tree(tree: &usvg::Tree, scale: f32) -> Result<DecodedFrame, String> {
    let size = tree.size();
    let max_edge = 4096.0f32;
    let clamped_scale = scale
        .min(max_edge / size.width().max(size.height()).max(1.0))
        .max(0.1);
    let w = (size.width() * clamped_scale).round().max(1.0) as u32;
    let h = (size.height() * clamped_scale).round().max(1.0) as u32;

    let mut pixmap = Pixmap::new(w, h).ok_or_else(|| "SVG Pixmap allocation failed".to_string())?;
    let sx = w as f32 / size.width().max(1.0);
    let sy = h as f32 / size.height().max(1.0);
    resvg::render(tree, Transform::from_scale(sx, sy), &mut pixmap.as_mut());

    // tiny-skia Pixmap stores premultiplied RGBA8; swap R <-> B in place to premultiplied BGRA8 for Direct2D!
    let mut pixels = pixmap.take();
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }

    Ok(DecodedFrame {
        width: w,
        height: h,
        pixels_pbgra: pixels,
        delay_ms: 0,
    })
}

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

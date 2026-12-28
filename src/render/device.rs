use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_COMPOSITE_MODE_SOURCE_COPY,
    D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
    D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory, ID2D1Factory1,
    ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_DASH, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_WRAP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_ERROR_DEVICE_HUNG,
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::app::compare::{self, CompareMode, CompareSpec};
use crate::app::config::BgPlate;
use crate::decode::DecodedFrame;
use crate::editor::document::{AnnotationDocument, AnnotationItem, EditorMode, PointF, RectF};
use crate::io::stitch::StitchEdge;
use crate::render::annotations::{
    create_dwrite_factory, draw_annotation_item, draw_crop_overlay, draw_selection_handles,
    rgb_to_d2d,
};
use crate::render::glass::{GlassCompositor, GlassRect};

/// Checkerboard cell size in device pixels (kept screen-sized by scaling with `1 / zoom`).
const CHECKER_CELL_PX: u32 = 8;

/// P3-1: the pixel grid only appears at ≥ 800% zoom (8 image pixels per screen pixel and
/// above). Below this the grid is hidden outright — no lines are generated or drawn.
pub const PIXEL_GRID_MIN_ZOOM: f32 = 8.0;

/// Checkerboard cell colors as `(even_cell, odd_cell)` RGB triples, keyed by theme:
/// dark `#1e2430` / `#262e3d`, light `#f1f5f9` / `#e2e8f0`.
pub(crate) fn checker_colors(light_theme: bool) -> (u32, u32) {
    if light_theme {
        (0xf1f5f9, 0xe2e8f0)
    } else {
        (0x1e2430, 0x262e3d)
    }
}

/// Builds the 2×2-cell checkerboard tile (16×16 px, 8 px per cell) as premultiplied BGRA.
pub(crate) fn build_checker_tile_pixels(light_theme: bool) -> Vec<u8> {
    let (col_a, col_b) = checker_colors(light_theme);
    let to_px = |rgb: u32| -> [u8; 4] {
        [
            (rgb & 0xFF) as u8,         // B
            ((rgb >> 8) & 0xFF) as u8,  // G
            ((rgb >> 16) & 0xFF) as u8, // R
            0xFF,
        ]
    };
    let cell = CHECKER_CELL_PX;
    let size = cell * 2;
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let odd = ((x / cell) + (y / cell)) % 2 == 1;
            let px = to_px(if odd { col_b } else { col_a });
            let off = ((y * size + x) * 4) as usize;
            pixels[off..off + 4].copy_from_slice(&px);
        }
    }
    pixels
}

/// Sampling mode for the zoomed image: nearest-neighbour (hard pixel edges) at ≥300%,
/// high-quality cubic when shrinking below 100%, linear in between.
pub(crate) fn interpolation_mode_for_zoom(
    zoom: f32,
) -> windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE {
    if zoom >= 3.0 {
        D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
    } else if zoom < 1.0 {
        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
    } else {
        D2D1_INTERPOLATION_MODE_LINEAR
    }
}

// ---------------------------------------------------------------------------
// P3-1: high-zoom pixel grid (≥ 800%)
// ---------------------------------------------------------------------------

/// P3-1: the integer pixel boundaries that fall inside the visible image-space rectangle
/// `[left, right) × [top, bottom)` — the only boundaries the grid is allowed to draw.
///
/// * returns `(xs, ys)` = vertical boundary columns `x = k` and horizontal boundary rows
///   `y = k`; the image's own outer edges (`0` and `width`/`height`) are the hairline
///   frame, not grid lines, so only `1..=width-1` / `1..=height-1` are ever returned;
/// * nothing at all below `PIXEL_GRID_MIN_ZOOM` (800%) or for an empty / non-positive
///   visible rectangle;
/// * the result is bounded by the visible rectangle, never by the image: on a 100000 ×
///   100000 picture at 800% in a 400 × 600 viewport this yields at most ~50 + ~75 lines,
///   so the renderer never walks the whole image to draw the grid.
pub fn visible_pixel_grid_lines(
    vis_left: f32,
    vis_top: f32,
    vis_right: f32,
    vis_bottom: f32,
    img_w: u32,
    img_h: u32,
    zoom: f32,
) -> (Vec<u32>, Vec<u32>) {
    if zoom.is_nan() || zoom < PIXEL_GRID_MIN_ZOOM || img_w == 0 || img_h == 0 {
        return (Vec::new(), Vec::new());
    }
    if !vis_left.is_finite()
        || !vis_top.is_finite()
        || !vis_right.is_finite()
        || !vis_bottom.is_finite()
    {
        return (Vec::new(), Vec::new());
    }
    // Clamp the visible span to the image bounds first.
    let x0 = vis_left.max(0.0).min(img_w as f32);
    let x1 = vis_right.max(0.0).min(img_w as f32);
    let y0 = vis_top.max(0.0).min(img_h as f32);
    let y1 = vis_bottom.max(0.0).min(img_h as f32);
    if x1 <= x0 || y1 <= y0 {
        return (Vec::new(), Vec::new());
    }
    // Boundary k lies inside the half-open span [a, b) when ceil(a) <= k <= ceil(b) - 1.
    // (For b = 20.0 the boundary at 20 sits on the clip's outer edge and is skipped;
    // for b = 20.7 the boundary at 20 is inside and kept.)
    let xs: Vec<u32> = if img_w >= 2 {
        let start = (x0.ceil() as i64).max(1);
        let end = ((x1.ceil() as i64) - 1).min(img_w as i64 - 1);
        if end >= start {
            (start..=end).map(|k| k as u32).collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let ys: Vec<u32> = if img_h >= 2 {
        let start = (y0.ceil() as i64).max(1);
        let end = ((y1.ceil() as i64) - 1).min(img_h as i64 - 1);
        if end >= start {
            (start..=end).map(|k| k as u32).collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    (xs, ys)
}

/// P3-1: adaptive-contrast colour of the grid lines. The grid picks a light line over dark
/// pixels and a dark line over bright pixels, and scales its alpha with how far the visible
/// pixels sit from mid-grey — so the line never competes with the pixel colours it marks
/// (alpha stays in 0.16..=0.32, i.e. a semi-transparent hairline).
///
/// `avg_luma` is the mean luma (0..255) of the visible source pixels; `None` (no pixel
/// data, e.g. a fully transparent region) falls back to the theme's backdrop polarity.
pub fn pixel_grid_line_color(avg_luma: Option<f32>, light_theme: bool) -> D2D1_COLOR_F {
    let luma = match avg_luma {
        Some(v) if v.is_finite() => v.clamp(0.0, 255.0),
        _ => {
            return if light_theme {
                D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.20,
                }
            } else {
                D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.26,
                }
            };
        }
    };
    if luma <= 128.0 {
        let strength = 0.16 + 0.16 * ((128.0 - luma) / 128.0);
        D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: strength,
        }
    } else {
        let strength = 0.16 + 0.16 * ((luma - 128.0) / 127.0);
        D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: strength,
        }
    }
}

/// P3-1: sub-pixel image-space offsets `(dx, dy)` that move a vertical (`x = k`) and a
/// horizontal (`y = k`) grid line onto the centre of a device pixel column / row after
/// `mat` (image → screen). Without it a 1-device-px stroke centred on an integer boundary
/// is split across two device pixels (a blurry 2px line at half alpha); with it the line
/// covers exactly one device pixel at the full line alpha.
///
/// Derived for the quarter-turn + optional flip matrices the renderer builds (`|M11|,
/// |M22| = zoom`, `M12/M21 ∈ {0, ±zoom}`): shifting the line by `d` along the image axis
/// moves it `d · zoom` perpendicular on screen, so `d = 0.5 / zoom` in the right direction
/// lands it half a device pixel past the boundary — the pixel centre.
pub fn pixel_grid_snap_offsets(mat: &Matrix3x2) -> (f32, f32) {
    let s2 = mat.M11 * mat.M11 + mat.M21 * mat.M21;
    if s2 < 1e-12 {
        return (0.0, 0.0);
    }
    let s = s2.sqrt();
    let det = mat.M11 * mat.M22 - mat.M12 * mat.M21;
    let dx = 0.5 * (mat.M22 * mat.M11 - mat.M21 * mat.M21) / (s2 * s);
    let dy = 0.5 * det / (s2 * s);
    (dx, dy)
}

/// P3-1: the image-space rectangle the viewport currently shows: the four viewport
/// corners mapped through the inverse of `mat` (image → screen), as a bounding rect.
/// Because the renderer only ever rotates by quarter turns and flips horizontally, that
/// image-space region is axis-aligned.
pub fn viewport_rect_in_image_space(mat: &Matrix3x2, viewport_w: f32, viewport_h: f32) -> RectF {
    let det = mat.M11 * mat.M22 - mat.M12 * mat.M21;
    if det.abs() < 1e-9 {
        return RectF {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
    }
    let inv = |sx: f32, sy: f32| -> (f32, f32) {
        let dx = sx - mat.M31;
        let dy = sy - mat.M32;
        (
            (dx * mat.M22 - dy * mat.M21) / det,
            (-dx * mat.M12 + dy * mat.M11) / det,
        )
    };
    let corners = [
        inv(0.0, 0.0),
        inv(viewport_w, 0.0),
        inv(0.0, viewport_h),
        inv(viewport_w, viewport_h),
    ];
    let min_x = corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min);
    let max_x = corners
        .iter()
        .map(|c| c.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = corners.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
    let max_y = corners
        .iter()
        .map(|c| c.1)
        .fold(f32::NEG_INFINITY, f32::max);
    RectF {
        x: min_x,
        y: min_y,
        w: (max_x - min_x).max(0.0),
        h: (max_y - min_y).max(0.0),
    }
}

/// P3-1: the grid's clip rectangle in image space: the viewport's image-space rect
/// intersected with the visible image rect (crop-aware) and the image bounds. Grid lines
/// are both generated from and clipped to this rectangle, so nothing outside the visible
/// viewport — and nothing outside the picture — is ever drawn or iterated.
pub fn pixel_grid_clip_rect(
    mat: &Matrix3x2,
    viewport_w: f32,
    viewport_h: f32,
    visible: RectF,
    img_w: u32,
    img_h: u32,
) -> RectF {
    let view = viewport_rect_in_image_space(mat, viewport_w, viewport_h);
    let left = view.x.max(visible.x).max(0.0);
    let top = view.y.max(visible.y).max(0.0);
    let right = (view.x + view.w).min(visible.right()).min(img_w as f32);
    let bottom = (view.y + view.h).min(visible.bottom()).min(img_h as f32);
    RectF {
        x: left,
        y: top,
        w: (right - left).max(0.0),
        h: (bottom - top).max(0.0),
    }
}

/// P3-1: mean luma (0..255, Rec. 709 weights) of the straight-coloured source pixels inside
/// `rect` (image space). Samples on a fixed ≤ 32 × 32 grid, so the cost is constant no
/// matter how large the picture is; fully transparent samples are skipped, and `None` is
/// returned when no opaque-enough sample exists (the caller then uses the theme fallback).
pub fn visible_average_luma(frame: &DecodedFrame, rect: RectF) -> Option<f32> {
    let w = frame.width as usize;
    let h = frame.height as usize;
    if w == 0 || h == 0 || frame.pixels_pbgra.len() < w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    if !(rect.w.is_finite() && rect.h.is_finite()) || rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    let x0 = (rect.x.floor().max(0.0) as usize).min(w);
    let y0 = (rect.y.floor().max(0.0) as usize).min(h);
    let x1 = ((rect.x + rect.w).ceil().max(0.0) as usize).min(w);
    let y1 = ((rect.y + rect.h).ceil().max(0.0) as usize).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    const MAX_SAMPLES_PER_AXIS: usize = 32;
    let step_x = ((x1 - x0) / MAX_SAMPLES_PER_AXIS).max(1);
    let step_y = ((y1 - y0) / MAX_SAMPLES_PER_AXIS).max(1);
    let mut sum = 0.0f64;
    let mut count = 0u32;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let off = (y * w + x) * 4;
            let px = [
                frame.pixels_pbgra[off],
                frame.pixels_pbgra[off + 1],
                frame.pixels_pbgra[off + 2],
                frame.pixels_pbgra[off + 3],
            ];
            let c = crate::app::eyedropper::unpremultiply_pbgra(px);
            if c.a >= 16 {
                sum += 0.2126 * c.r as f64 + 0.7152 * c.g as f64 + 0.0722 * c.b as f64;
                count += 1;
            }
            x += step_x;
        }
        y += step_y;
    }
    if count == 0 {
        None
    } else {
        Some((sum / count as f64) as f32)
    }
}

/// P3-1: draws the high-zoom pixel grid into `rt` (which must already carry the image →
/// screen transform). Only the boundaries inside `grid_rect` are drawn — 1 device pixel
/// wide (stroke `1 / zoom` image units) and snapped onto device pixel centres — and the
/// whole pass is clipped to `grid_rect`. Caller guarantees `zoom >= PIXEL_GRID_MIN_ZOOM`.
pub(crate) fn draw_pixel_grid_lines(
    rt: &ID2D1RenderTarget,
    grid_rect: RectF,
    img_w: u32,
    img_h: u32,
    mat: &Matrix3x2,
    zoom: f32,
    color: D2D1_COLOR_F,
) {
    if grid_rect.w <= 0.0 || grid_rect.h <= 0.0 || zoom < PIXEL_GRID_MIN_ZOOM {
        return;
    }
    let (xs, ys) = visible_pixel_grid_lines(
        grid_rect.x,
        grid_rect.y,
        grid_rect.right(),
        grid_rect.bottom(),
        img_w,
        img_h,
        zoom,
    );
    if xs.is_empty() && ys.is_empty() {
        return;
    }
    unsafe {
        let Ok(brush) = rt.CreateSolidColorBrush(&color, None) else {
            return;
        };
        let (ox, oy) = pixel_grid_snap_offsets(mat);
        let stroke = 1.0 / zoom.max(0.05);
        let left = grid_rect.x;
        let top = grid_rect.y;
        let right = grid_rect.right();
        let bottom = grid_rect.bottom();
        rt.PushAxisAlignedClip(
            &D2D_RECT_F {
                left,
                top,
                right,
                bottom,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
        for &k in &xs {
            let x = k as f32 + ox;
            rt.DrawLine(
                D2D_POINT_2F { x, y: top },
                D2D_POINT_2F { x, y: bottom },
                &brush,
                stroke,
                None,
            );
        }
        for &k in &ys {
            let y = k as f32 + oy;
            rt.DrawLine(
                D2D_POINT_2F { x: left, y },
                D2D_POINT_2F { x: right, y },
                &brush,
                stroke,
                None,
            );
        }
        rt.PopAxisAlignedClip();
    }
}

// ---------------------------------------------------------------------------
// P1-3: tiled upload for images larger than the device's maximum bitmap size
// (e.g. screenshots longer than 16384 px)
// ---------------------------------------------------------------------------

/// P1-3: how many image pixels a tile also uploads around its partition rectangle (on
/// every side that has a neighbour), so a resampling kernel at a tile seam reads the
/// neighbour tile's real pixels instead of a clamped edge — whichever side of the seam the
/// output pixel belongs to. Two pixels cover the 4-tap cubic kernel used when zoomed out.
pub const TILE_OVERLAP: u32 = 2;

/// P1-3: one tile of an oversized image. `x/y/w/h` is the partition rectangle (image
/// pixels) the tile owns and draws; `src_x/src_y/src_w/src_h` is the bitmap actually
/// uploaded: the owned rect grown by up to `TILE_OVERLAP` pixels on each side that has a
/// neighbour (clamped to the image), so it never exceeds `limit` in either dimension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TilePlan {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
}

/// Splits one axis of `len` pixels into spans that own `stride` pixels each (the last one
/// may be shorter). Each span's uploaded source is its owned range grown by up to
/// `overlap` pixels before and after it — never past the axis ends — so an interior span
/// uploads at most `stride + 2 * overlap = limit` pixels.
/// Returns `(origin, owned, src_origin, src_len)`.
fn tile_spans(len: u32, stride: u32, overlap: u32) -> Vec<(u32, u32, u32, u32)> {
    let mut spans = Vec::new();
    let mut origin = 0u32;
    while origin < len {
        let owned = stride.min(len - origin);
        let lead = overlap.min(origin);
        let tail = overlap.min(len - origin - owned);
        spans.push((origin, owned, origin - lead, owned + lead + tail));
        match origin.checked_add(stride) {
            Some(next) => origin = next,
            None => break,
        }
    }
    spans
}

/// P1-3: cuts a `width`×`height` image into a grid of tiles whose uploaded bitmaps never
/// exceed `limit` in either dimension (the device's `GetMaximumBitmapSize()`: 16384 on
/// FL11 hardware and WARP, 8192/2048 on older feature levels). Returns an empty vector
/// when the image already fits a single bitmap — the single-texture path is used as-is.
pub fn plan_tiles(width: u32, height: u32, limit: u32, overlap: u32) -> Vec<TilePlan> {
    if width == 0 || height == 0 || limit == 0 {
        return Vec::new();
    }
    if width <= limit && height <= limit {
        return Vec::new();
    }
    // Both sides of a tile can carry overlap, and a tile always owns at least one pixel.
    let overlap = overlap.min((limit - 1) / 2);
    let stride = limit - 2 * overlap;
    let cols = tile_spans(width, stride, overlap);
    let rows = tile_spans(height, stride, overlap);
    let mut plan = Vec::with_capacity(cols.len() * rows.len());
    for &(y, h, src_y, src_h) in &rows {
        for &(x, w, src_x, src_w) in &cols {
            plan.push(TilePlan {
                x,
                y,
                w,
                h,
                src_x,
                src_y,
                src_w,
                src_h,
            });
        }
    }
    plan
}

/// P1-3: one uploaded tile of an oversized image.
struct ImageTile {
    bitmap: ID2D1Bitmap1,
    /// Image-space partition rectangle this tile owns and is clipped to when drawn.
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    /// Image-space origin of the uploaded bitmap (the owned rect minus its overlap).
    src_x: u32,
    src_y: u32,
}

/// P1-3: how many halvings a `max_dim`-pixel image needs before it fits one `limit`-pixel
/// bitmap (0 when it already fits). The ceil halving matches [`build_downscale_mip`].
pub fn mip_levels_for(max_dim: u32, limit: u32) -> u32 {
    if limit == 0 {
        return 0;
    }
    let mut levels = 0u32;
    let mut dim = max_dim;
    while dim > limit && levels < 30 {
        dim = dim.div_ceil(2);
        levels += 1;
    }
    levels
}

/// P1-3: box-filters premultiplied BGRA pixels down `levels` times (2×2 average per
/// level). Because premultiplied colour averages correctly, the result stays valid
/// premultiplied BGRA. Dimensions are halved rounding up and the odd edge pixel is
/// duplicated, so mip pixel `i` always covers image pixels `[i·2^levels, (i+1)·2^levels)`.
/// Returns `(pixels, width, height)`.
pub fn build_downscale_mip(
    pixels_pbgra: &[u8],
    width: u32,
    height: u32,
    levels: u32,
) -> (Vec<u8>, u32, u32) {
    let mut cur_w = width;
    let mut cur_h = height;
    let mut owned: Option<Vec<u8>> = None;
    for _ in 0..levels {
        if cur_w <= 1 && cur_h <= 1 {
            break;
        }
        let next_w = cur_w.div_ceil(2);
        let next_h = cur_h.div_ceil(2);
        let src: &[u8] = owned.as_deref().unwrap_or(pixels_pbgra);
        let src_stride = (cur_w * 4) as usize;
        let mut next = vec![0u8; (next_w as usize) * (next_h as usize) * 4];
        for y in 0..next_h {
            let y0 = (2 * y) as usize;
            let y1 = ((2 * y + 1) as usize).min(cur_h as usize - 1);
            for x in 0..next_w {
                let x0 = (2 * x) as usize;
                let x1 = ((2 * x + 1) as usize).min(cur_w as usize - 1);
                let o = ((y as usize) * (next_w as usize) + x as usize) * 4;
                for c in 0..4 {
                    let sum = src[y0 * src_stride + x0 * 4 + c] as u32
                        + src[y0 * src_stride + x1 * 4 + c] as u32
                        + src[y1 * src_stride + x0 * 4 + c] as u32
                        + src[y1 * src_stride + x1 * 4 + c] as u32;
                    next[o + c] = ((sum + 2) / 4) as u8;
                }
            }
        }
        owned = Some(next);
        cur_w = next_w;
        cur_h = next_h;
    }
    (owned.unwrap_or_else(|| pixels_pbgra.to_vec()), cur_w, cur_h)
}

/// P1-3: power-of-two prefiltered copy of an oversized image — always one bitmap within
/// the device limit. It is what gets drawn when the image is shown below 100%: Direct2D's
/// high-quality cubic downscale is a per-bitmap filter, so a minified image is resampled
/// as one picture from this mip (seam-free and antialiased), while 100% and above draw
/// the full-resolution tile grid.
struct ImageMip {
    bitmap: ID2D1Bitmap1,
    /// One mip pixel covers `scale`×`scale` image pixels (a power of two).
    scale: u32,
}

/// P1-3: what one uploaded frame lives in — a single Direct2D bitmap when the image fits
/// the device's bitmap limit, or the tile grid of [`plan_tiles`] (plus its mip, see
/// [`ImageMip`]) when it does not.
#[derive(Default)]
struct ImageUpload {
    bitmap: Option<ID2D1Bitmap1>,
    tiles: Vec<ImageTile>,
    mip: Option<ImageMip>,
}

impl ImageUpload {
    fn is_empty(&self) -> bool {
        self.bitmap.is_none() && self.tiles.is_empty()
    }

    /// The mip to draw at this zoom, if any: only tiled images below 100% use one.
    fn mip_for_zoom(&self, zoom: f32) -> Option<&ImageMip> {
        match &self.mip {
            Some(mip) if zoom < 1.0 => Some(mip),
            _ => None,
        }
    }
}

/// Creates the Direct2D bitmap(s) for one frame (`pixels_pbgra`: tightly packed
/// premultiplied BGRA). `max_edge` is the device's `GetMaximumBitmapSize()`: frames within
/// it become one bitmap, larger frames become the tile grid from [`plan_tiles`]. On
/// failure the reason and — when the device is gone — the loss kind are returned.
unsafe fn create_image_upload(
    ctx: &ID2D1DeviceContext,
    width: u32,
    height: u32,
    pixels_pbgra: &[u8],
    max_edge: u32,
    overlap: u32,
) -> Result<ImageUpload, (String, Option<DeviceLossKind>)> {
    if width == 0 || height == 0 {
        return Err((
            "D2D upload: frame has zero width or height".to_string(),
            None,
        ));
    }
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    let fail = |e: windows::core::Error, what: String| -> (String, Option<DeviceLossKind>) {
        (format!("{what}: {e}"), device_loss_from_hresult(e.code().0))
    };
    let pitch = match width.checked_mul(4) {
        Some(pitch) => pitch,
        None => return Err(("D2D upload: stride overflow".to_string(), None)),
    };
    let buffer_len = pixels_pbgra.len();

    let plan = plan_tiles(width, height, max_edge, overlap);
    if plan.is_empty() {
        if (pitch as usize).saturating_mul(height as usize) > buffer_len {
            return Err((
                "D2D upload: pixel buffer is smaller than its dimensions".to_string(),
                None,
            ));
        }
        let bmp = ctx
            .CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(pixels_pbgra.as_ptr() as *const _),
                pitch,
                &props,
            )
            .map_err(|e| fail(e, format!("D2D CreateBitmap failed ({width}x{height})")))?;
        return Ok(ImageUpload {
            bitmap: Some(bmp),
            tiles: Vec::new(),
            mip: None,
        });
    }

    let mut tiles: Vec<ImageTile> = Vec::with_capacity(plan.len());
    for t in &plan {
        // The source rect of the tile must lie inside the tightly packed pixel buffer.
        let last_row = (t.src_y + t.src_h - 1) as usize;
        let last_byte = last_row
            .saturating_mul(pitch as usize)
            .saturating_add((t.src_x + t.src_w) as usize * 4);
        if last_byte > buffer_len {
            return Err((
                "D2D tiled upload: pixel buffer is smaller than its dimensions".to_string(),
                None,
            ));
        }
        // Pitch stays the full frame width: Direct2D reads `src_w` pixels per row and
        // skips the rest of the row, so a tile is uploaded straight out of the frame buffer
        // with no copy. The owned rect plus its overlap is at most `max_edge` wide/tall.
        let src = pixels_pbgra
            .as_ptr()
            .add(t.src_y as usize * pitch as usize + t.src_x as usize * 4);
        let bmp = ctx
            .CreateBitmap(
                D2D_SIZE_U {
                    width: t.src_w,
                    height: t.src_h,
                },
                Some(src as *const _),
                pitch,
                &props,
            )
            .map_err(|e| {
                fail(
                    e,
                    format!(
                        "D2D tiled CreateBitmap failed (tile {}x{} at {},{}+{}x{} of {width}x{height})",
                        t.src_w, t.src_h, t.src_x, t.src_y, t.w, t.h
                    ),
                )
            })?;
        tiles.push(ImageTile {
            bitmap: bmp,
            x: t.x,
            y: t.y,
            w: t.w,
            h: t.h,
            src_x: t.src_x,
            src_y: t.src_y,
        });
    }
    // P1-3: the minified view (zoom < 100%) draws this prefiltered single-bitmap copy
    // instead of the tile grid — see [`ImageMip`]/[`draw_image_mip`].
    let levels = mip_levels_for(width.max(height), max_edge);
    let mip = if levels > 0 {
        let (mip_pixels, mip_w, mip_h) = build_downscale_mip(pixels_pbgra, width, height, levels);
        let mip_bitmap = ctx
            .CreateBitmap(
                D2D_SIZE_U {
                    width: mip_w,
                    height: mip_h,
                },
                Some(mip_pixels.as_ptr() as *const _),
                mip_w * 4,
                &props,
            )
            .map_err(|e| {
                fail(
                    e,
                    format!(
                        "D2D CreateBitmap failed ({mip_w}x{mip_h} mip, 1/{} of {width}x{height})",
                        1u32 << levels
                    ),
                )
            })?;
        Some(ImageMip {
            bitmap: mip_bitmap,
            scale: 1u32 << levels,
        })
    } else {
        None
    };
    Ok(ImageUpload {
        bitmap: None,
        tiles,
        mip,
    })
}

/// P1-3: draws the prefiltered mip of a tiled image under the image→screen matrix `mat`:
/// one bitmap scaled by `mip.scale` so each mip pixel covers `scale`×`scale` image
/// pixels, source-cropped to the exact image extent (the last mip row/column may be a
/// partial one when a dimension is odd). The transform is restored to `mat` afterwards.
unsafe fn draw_image_mip(
    ctx: &ID2D1DeviceContext,
    mip: &ImageMip,
    image_size: (u32, u32),
    mat: &Matrix3x2,
    interp: D2D1_INTERPOLATION_MODE,
) {
    let k = mip.scale as f32;
    let scaled = Matrix3x2 {
        M11: mat.M11 * k,
        M12: mat.M12 * k,
        M21: mat.M21 * k,
        M22: mat.M22 * k,
        M31: mat.M31,
        M32: mat.M32,
    };
    ctx.SetTransform(&scaled);
    let src = D2D_RECT_F {
        left: 0.0,
        top: 0.0,
        right: image_size.0 as f32 / k,
        bottom: image_size.1 as f32 / k,
    };
    ctx.DrawImage(
        &mip.bitmap,
        Some(&D2D_POINT_2F { x: 0.0, y: 0.0 }),
        Some(&src),
        interp,
        D2D1_COMPOSITE_MODE_SOURCE_OVER,
    );
    ctx.SetTransform(mat);
}

/// P1-3: draws the uploaded frame into the device context at the current transform — the
/// single full-frame bitmap, or every tile of a tiled upload. Each tile's bitmap (its
/// partition rect plus the neighbour pixels around it) is drawn at its own image-space
/// origin and clipped to the exact rectangle the tile owns, so tiles butt together with no
/// gap and no double-blended overlap strip; the pixels outside that rectangle (the
/// overlap) still feed the resampling kernel, so no seam shows at any zoom. Everything
/// stays in image coordinates, so zoom, pan and annotations are unaffected.
unsafe fn draw_image_upload(
    ctx: &ID2D1DeviceContext,
    upload: &ImageUpload,
    image_size: (u32, u32),
    interp: D2D1_INTERPOLATION_MODE,
) {
    if let Some(bmp) = &upload.bitmap {
        let src = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: image_size.0 as f32,
            bottom: image_size.1 as f32,
        };
        ctx.DrawImage(
            bmp,
            Some(&D2D_POINT_2F { x: 0.0, y: 0.0 }),
            Some(&src),
            interp,
            D2D1_COMPOSITE_MODE_SOURCE_OVER,
        );
        return;
    }
    let (img_w, img_h) = image_size;
    for tile in &upload.tiles {
        // The clip must be hard (aliased): with an antialiased clip two neighbouring
        // tiles would each draw a fraction of a seam pixel with SOURCE_OVER and the
        // canvas would bleed through the seam. Aliased, every pixel belongs to exactly
        // one tile. On the image's own outer edges the clip reaches TILE_OVERLAP px past
        // the image so the bitmap quad's antialiased edge — the same edge the
        // single-bitmap path draws — is not cut off there.
        let pad_l = if tile.x == 0 { TILE_OVERLAP } else { 0 };
        let pad_t = if tile.y == 0 { TILE_OVERLAP } else { 0 };
        let pad_r = if tile.x + tile.w >= img_w {
            TILE_OVERLAP
        } else {
            0
        };
        let pad_b = if tile.y + tile.h >= img_h {
            TILE_OVERLAP
        } else {
            0
        };
        ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: tile.x as f32 - pad_l as f32,
                top: tile.y as f32 - pad_t as f32,
                right: (tile.x + tile.w + pad_r) as f32,
                bottom: (tile.y + tile.h + pad_b) as f32,
            },
            D2D1_ANTIALIAS_MODE_ALIASED,
        );
        ctx.DrawImage(
            &tile.bitmap,
            Some(&D2D_POINT_2F {
                x: tile.src_x as f32,
                y: tile.src_y as f32,
            }),
            None,
            interp,
            D2D1_COMPOSITE_MODE_SOURCE_OVER,
        );
        ctx.PopAxisAlignedClip();
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ViewTransform {
    pub zoom: f32,
    pub fit_mode: bool,
    pub pan_x: f32,
    pub pan_y: f32,
}

/// Live visual parameters for the interactive drag-to-stitch pasted image overlay.
#[derive(Clone, Copy, Debug)]
pub struct PasteOverlayRender {
    /// Current top-left position of the floating pasted image in base image coordinates.
    pub x: f32,
    pub y: f32,
    /// Visual elevation in `[0.0, 1.0]`: `1.0` while floating above the canvas, eases to
    /// `0.0` as the pasted image locks into place along an edge.
    pub elevation: f32,
    /// Currently engaged stitch edge (`Top / Bottom / Left / Right`), if any.
    pub hovered_edge: Option<StitchEdge>,
    /// Target dock rectangle in base image coordinates when `hovered_edge` is `Some`.
    pub dock_rect: Option<RectF>,
    /// Smoothly animated visibility `[0.0, 1.0]` of the magnetic dock zone preview.
    pub dock_alpha: f32,
    /// Seam merge highlight progress `[0.0, 1.0]` during snap-in commit.
    pub merge_pulse: f32,
    /// Elapsed seconds driving the animated dashed dock outline.
    pub phase_sec: f32,
    /// True while the user is actively dragging the floating pasted image.
    pub dragging: bool,
}

/// Screen-space circular progress ring shown during a long-press on a stitched tile before
/// it detaches into floating re-stitch mode.
#[derive(Clone, Copy, Debug)]
pub struct LongPressRingRender {
    pub screen_x: f32,
    pub screen_y: f32,
    /// Progress in `(0.0, 1.0]`.
    pub progress: f32,
}

impl Default for ViewTransform {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            fit_mode: true,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }
}

// ---------------------------------------------------------------------------
// P1-2: D3D11 WARP software fallback + device-loss recovery
// ---------------------------------------------------------------------------

/// Which rasterizer the renderer's D3D11 device runs on. `Warp` is the Windows software
/// rasterizer (D3D_DRIVER_TYPE_WARP): no GPU, driver or WDDM device required, used on VMs,
/// remote-desktop sessions and machines whose graphics driver failed to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderBackend {
    Hardware,
    Warp,
}

impl RenderBackend {
    pub fn label(self) -> &'static str {
        match self {
            RenderBackend::Hardware => "hardware",
            RenderBackend::Warp => "warp",
        }
    }

    fn driver_type(self) -> D3D_DRIVER_TYPE {
        match self {
            RenderBackend::Hardware => D3D_DRIVER_TYPE_HARDWARE,
            RenderBackend::Warp => D3D_DRIVER_TYPE_WARP,
        }
    }
}

/// The order in which D3D11 backends are attempted: hardware first, WARP as the automatic
/// fallback when hardware device creation fails (or keeps dying with DEVICE_REMOVED).
pub fn render_backend_plan() -> [RenderBackend; 2] {
    [RenderBackend::Hardware, RenderBackend::Warp]
}

/// True when an environment variable value asks for a switch: `1`, `true`, `yes` or `on`.
pub fn env_flag_set(value: Option<&str>) -> bool {
    matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

/// `GLASSVIEW_SIMULATE_DEVICE_LOST=<n>`: the n-th `render()` call (1-based) reports a
/// simulated `DXGI_ERROR_DEVICE_REMOVED` exactly once per process, so the rebuild path can
/// be exercised on a healthy GPU.
pub fn parse_simulate_device_lost(value: Option<&str>) -> Option<u64> {
    let raw = value?.trim();
    match raw.parse::<u64>() {
        Ok(n) if n >= 1 => Some(n),
        _ => None,
    }
}

/// One-shot latch for the `GLASSVIEW_SIMULATE_DEVICE_LOST` simulation: the rebuilt renderer
/// re-reads the environment, so the latch makes sure the simulation never fires twice.
static SIMULATED_LOSS_FIRED: AtomicBool = AtomicBool::new(false);

/// Why the GPU device is unusable and the renderer has to be rebuilt from scratch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceLossKind {
    Removed,
    Reset,
    Hung,
    RecreateTarget,
}

impl DeviceLossKind {
    pub fn label(self) -> &'static str {
        match self {
            DeviceLossKind::Removed => "DXGI_ERROR_DEVICE_REMOVED",
            DeviceLossKind::Reset => "DXGI_ERROR_DEVICE_RESET",
            DeviceLossKind::Hung => "DXGI_ERROR_DEVICE_HUNG",
            DeviceLossKind::RecreateTarget => "D2DERR_RECREATE_TARGET",
        }
    }
}

/// Maps an HRESULT returned by EndDraw / Present / DComp Commit to a device-loss kind.
/// `None` means the failure is not a lost device and the frame can simply be dropped.
pub fn device_loss_from_hresult(code: i32) -> Option<DeviceLossKind> {
    if code == DXGI_ERROR_DEVICE_REMOVED.0 {
        Some(DeviceLossKind::Removed)
    } else if code == DXGI_ERROR_DEVICE_RESET.0 {
        Some(DeviceLossKind::Reset)
    } else if code == DXGI_ERROR_DEVICE_HUNG.0 {
        Some(DeviceLossKind::Hung)
    } else if code == D2DERR_RECREATE_TARGET.0 {
        Some(DeviceLossKind::RecreateTarget)
    } else {
        None
    }
}

pub struct Renderer {
    _d3d_device: ID3D11Device,
    d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_ctx: ID2D1DeviceContext,
    dwrite: Option<IDWriteFactory>,
    swap_chain: IDXGISwapChain1,
    dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _root_visual: IDCompositionVisual,
    _canvas_visual: IDCompositionVisual,
    pub webview_visual: IDCompositionVisual,
    /// M1b-4: in-canvas D2D glass compositor (backdrop bitmap + single gaussian blur
    /// effect). `None` when the effect could not be created; the sharp canvas is then
    /// drawn alone (the WebView tint still shows as a plain translucent surface).
    glass: Option<GlassCompositor>,
    /// Last glass rect set pushed through [`Renderer::set_glass_rects`] (physical pixels).
    glass_rects: Vec<GlassRect>,
    /// Diagnostic log guard so a failing composite call is reported once, not every frame.
    glass_error_logged: bool,
    target_bitmap: Option<ID2D1Bitmap1>,
    /// P1-3: the current image — one bitmap, or a tile grid when the frame exceeds
    /// `max_bitmap_size` (see [`plan_tiles`] / [`create_image_upload`]).
    image: ImageUpload,
    /// P1-3: `ID2D1DeviceContext::GetMaximumBitmapSize()` of the live device: the largest
    /// bitmap edge (pixels at 96 DPI) Direct2D can create here.
    max_bitmap_size: u32,
    image_size: (u32, u32),
    /// True when the currently uploaded frame contains at least one non-opaque pixel.
    image_has_alpha: bool,
    /// P3-3: second picture (B) of the dual-image compare — same upload shape as the main
    /// frame (single bitmap / tile grid / mip). Empty when not comparing.
    image_b: ImageUpload,
    image_b_size: (u32, u32),
    image_b_has_alpha: bool,
    /// P3-3: compare layout (split-wipe / side-by-side); `None` = normal single picture.
    compare: Option<CompareSpec>,
    /// Floating pasted image texture for interactive 4-edge drag-to-stitch.
    paste_image: ImageUpload,
    paste_image_size: (u32, u32),
    paste_image_has_alpha: bool,
    paste_overlay: Option<PasteOverlayRender>,
    long_press_ring: Option<LongPressRingRender>,
    /// Cached 2×2-cell checkerboard tile: `(light_theme, bitmap)`.
    checker_tile: Option<(bool, ID2D1Bitmap1)>,
    viewport: (u32, u32),
    pub light_theme: bool,
    pub bg_plate: BgPlate,
    pub window_opacity: f32,
    /// P3-1: high-zoom pixel grid (≥800%) toggle — mirrors `AppConfig::pixel_grid`.
    pub pixel_grid: bool,
    /// P1-2: which rasterizer this device runs on (hardware or the WARP fallback).
    backend: RenderBackend,
    /// P1-2: number of render() calls since this renderer was built (loss simulation index).
    render_count: u64,
    /// P1-2: 1-based render index that reports a simulated device loss
    /// (`GLASSVIEW_SIMULATE_DEVICE_LOST`), if the simulation is armed.
    simulate_loss_at: Option<u64>,
    /// P1-2: set by `upload_frame` when the upload failed because the device is gone; the
    /// next `render()` hands it back to the caller so the renderer can be rebuilt.
    pending_device_loss: Option<DeviceLossKind>,
}

impl Renderer {
    /// P1-2: creates the renderer on the first backend that works. Hardware D3D11 is tried
    /// first; when it fails (or `GLASSVIEW_FORCE_WARP` simulates that failure) the device is
    /// created on the WARP software rasterizer instead, so VMs / remote desktop / broken
    /// drivers still get a working canvas instead of an error and an empty window.
    pub fn new(
        hwnd: HWND,
        light_theme: bool,
        window_opacity: f32,
        blur_px: f32,
    ) -> Result<Self, String> {
        let force_warp = env_flag_set(std::env::var("GLASSVIEW_FORCE_WARP").ok().as_deref());
        let mut last_err = String::new();
        for backend in render_backend_plan() {
            if backend == RenderBackend::Hardware && force_warp {
                last_err =
                    "GLASSVIEW_FORCE_WARP: simulated hardware D3D11 device failure".to_string();
                eprintln!(
                    "[GlassView] D3D11 hardware device skipped ({last_err}) - falling back to WARP software rendering"
                );
                continue;
            }
            match Self::with_backend(hwnd, light_theme, window_opacity, blur_px, backend) {
                Ok(renderer) => {
                    if backend == RenderBackend::Warp {
                        eprintln!(
                            "[GlassView] renderer backend: D3D11 WARP software rasterizer ({last_err})"
                        );
                    } else {
                        eprintln!("[GlassView] renderer backend: D3D11 hardware");
                    }
                    eprintln!(
                        "[GlassView] max Direct2D bitmap size: {} px",
                        renderer.max_bitmap_size
                    );
                    return Ok(renderer);
                }
                Err(err) => {
                    eprintln!(
                        "[GlassView] D3D11 {} renderer init failed: {err}",
                        backend.label()
                    );
                    last_err = err;
                }
            }
        }
        Err(format!(
            "no usable D3D11 device (hardware and WARP both failed): {last_err}"
        ))
    }

    /// P1-2: which rasterizer the live device runs on.
    pub fn backend(&self) -> RenderBackend {
        self.backend
    }

    /// P1-2: takes a device loss noticed during `upload_frame`, if any.
    pub fn take_pending_device_loss(&mut self) -> Option<DeviceLossKind> {
        self.pending_device_loss.take()
    }

    fn with_backend(
        hwnd: HWND,
        light_theme: bool,
        window_opacity: f32,
        blur_px: f32,
        backend: RenderBackend,
    ) -> Result<Self, String> {
        unsafe {
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            let width = (rect.right - rect.left).max(1) as u32;
            let height = (rect.bottom - rect.top).max(1) as u32;

            let mut d3d_device: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                backend.driver_type(),
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )
            .map_err(|e| format!("D3D11CreateDevice({}) failed: {e}", backend.label()))?;
            let d3d_device = d3d_device.ok_or("D3D11CreateDevice returned None")?;

            let dxgi_device: IDXGIDevice = d3d_device
                .cast()
                .map_err(|e| format!("Cast IDXGIDevice failed: {e}"))?;
            let dxgi_adapter = dxgi_device
                .GetAdapter()
                .map_err(|e| format!("GetAdapter failed: {e}"))?;
            let dxgi_factory: IDXGIFactory2 = dxgi_adapter
                .GetParent()
                .map_err(|e| format!("GetParent IDXGIFactory2 failed: {e}"))?;

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };

            let swap_chain = dxgi_factory
                .CreateSwapChainForComposition(&d3d_device, &desc, None)
                .map_err(|e| format!("CreateSwapChainForComposition failed: {e}"))?;

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;
            let d2d_device = d2d_factory
                .CreateDevice(&dxgi_device)
                .map_err(|e| format!("D2D1 CreateDevice failed: {e}"))?;
            let d2d_ctx = d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .map_err(|e| format!("D2D1 CreateDeviceContext failed: {e}"))?;

            // M1b-4: the glass no longer uses compositor effects, so the plain v1 device
            // (target + visuals + commit) is all this tree needs. The M1b-1 device-version
            // probing for IDCompositionDevice3 / gaussian blur is gone with the effect.
            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)
                .map_err(|e| format!("DComposition device creation failed: {e}"))?;
            let dcomp_target = dcomp_device
                .CreateTargetForHwnd(hwnd, true)
                .map_err(|e| format!("CreateTargetForHwnd failed: {e}"))?;
            let root_visual = dcomp_device
                .CreateVisual()
                .map_err(|e| format!("CreateVisual root failed: {e}"))?;
            let canvas_visual = dcomp_device
                .CreateVisual()
                .map_err(|e| format!("CreateVisual canvas failed: {e}"))?;
            let webview_visual = dcomp_device
                .CreateVisual()
                .map_err(|e| format!("CreateVisual webview failed: {e}"))?;

            canvas_visual
                .SetContent(&swap_chain)
                .map_err(|e| format!("SetContent swap_chain failed: {e}"))?;
            root_visual
                .AddVisual(&canvas_visual, false, None)
                .map_err(|e| format!("AddVisual canvas failed: {e}"))?;

            // M1b-4: the DirectComposition tree is back to the plain two-visual layout —
            //   root -> [canvas_visual, webview_visual]
            // The frosted glass is composited inside the canvas frame itself (glass.rs), so
            // no compositor blur visual sits between them any more: nothing is shared
            // between several visuals, and DWM never evaluates an effect for this window.
            root_visual
                .AddVisual(&webview_visual, true, Some(&canvas_visual))
                .map_err(|e| format!("AddVisual webview failed: {e}"))?;
            dcomp_target
                .SetRoot(&root_visual)
                .map_err(|e| format!("SetRoot failed: {e}"))?;
            dcomp_device
                .Commit()
                .map_err(|e| format!("DComp Commit failed: {e}"))?;

            // In-canvas glass: window-sized backdrop + the single gaussian blur effect.
            // Failure is non-fatal: the renderer then draws the sharp canvas without glass.
            let dpi_scale = {
                let dpi = GetDpiForWindow(hwnd);
                if dpi == 0 {
                    1.0
                } else {
                    dpi as f32 / 96.0
                }
            };
            let glass = match GlassCompositor::try_new(&d2d_ctx, width, height, blur_px, dpi_scale)
            {
                Ok(compositor) => Some(compositor),
                Err(err) => {
                    eprintln!(
                        "[GlassView] in-canvas glass unavailable: {err} - rendering the sharp canvas only"
                    );
                    None
                }
            };

            // P1-3: how large a single Direct2D bitmap may be on this device (16384 px on
            // FL11 hardware and WARP, 8192/2048 on older feature levels). Images that exceed
            // it are uploaded as a tile grid instead of failing CreateBitmap.
            let max_bitmap_size = d2d_ctx.GetMaximumBitmapSize();
            let mut renderer = Self {
                _d3d_device: d3d_device,
                d2d_factory,
                _d2d_device: d2d_device,
                d2d_ctx,
                dwrite: create_dwrite_factory(),
                swap_chain,
                dcomp_device,
                _dcomp_target: dcomp_target,
                _root_visual: root_visual,
                _canvas_visual: canvas_visual,
                webview_visual,
                glass,
                glass_rects: Vec::new(),
                glass_error_logged: false,
                target_bitmap: None,
                image: ImageUpload::default(),
                max_bitmap_size,
                image_size: (0, 0),
                image_has_alpha: false,
                image_b: ImageUpload::default(),
                image_b_size: (0, 0),
                image_b_has_alpha: false,
                compare: None,
                paste_image: ImageUpload::default(),
                paste_image_size: (0, 0),
                paste_image_has_alpha: false,
                paste_overlay: None,
                long_press_ring: None,
                checker_tile: None,
                viewport: (width, height),
                light_theme,
                bg_plate: BgPlate::Checker,
                window_opacity: window_opacity.clamp(0.05, 1.0),
                pixel_grid: true,
                backend,
                render_count: 0,
                simulate_loss_at: parse_simulate_device_lost(
                    std::env::var("GLASSVIEW_SIMULATE_DEVICE_LOST")
                        .ok()
                        .as_deref(),
                ),
                pending_device_loss: None,
            };
            renderer.bind_backbuffer()?;
            Ok(renderer)
        }
    }

    pub fn commit_composition(&self) {
        unsafe {
            let _ = self.dcomp_device.Commit();
        }
    }

    /// Replaces the glass surfaces (client coordinates, physical pixels).
    ///
    /// Only the rect list and its rounded-rect mask geometries are updated here; the next
    /// [`Renderer::render`] composites the blur from that frame's own backdrop, so the
    /// glass can never lag behind the canvas or replay another frame's pixels. Callers
    /// redraw right away (`render_now`). No-op when the glass effect is unavailable.
    pub fn set_glass_rects(&mut self, rects: &[GlassRect]) -> Result<(), String> {
        self.glass_rects = rects.to_vec();
        let factory = self.d2d_factory.clone();
        if let Some(glass) = self.glass.as_mut() {
            glass.set_rects(&factory, rects)?;
        }
        Ok(())
    }

    /// Updates the blur slider value (CSS px, 8..=36 → true gaussian sigma, no DWM ceiling).
    /// Takes effect on the next render — the frame the caller draws right after this call.
    pub fn set_glass_blur_px(&mut self, blur_px: f32) -> Result<(), String> {
        if let Some(glass) = self.glass.as_mut() {
            glass.set_blur_px(blur_px);
        }
        Ok(())
    }

    /// Re-scales the blur when the window moves to a monitor with a different DPI factor.
    pub fn set_glass_dpi_scale(&mut self, dpi_scale: f32) -> Result<(), String> {
        if let Some(glass) = self.glass.as_mut() {
            glass.set_dpi_scale(dpi_scale);
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        if self.viewport == (w, h) {
            return Ok(());
        }
        unsafe {
            self.d2d_ctx.SetTarget(None);
            self.target_bitmap = None;
            self.swap_chain
                .ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0))
                .map_err(|e| format!("ResizeBuffers failed: {e}"))?;
            self.viewport = (w, h);
            self.bind_backbuffer()?;
        }
        // M1b-4: the glass backdrop is window-sized, so it follows the resize. A failure to
        // rebuild it disables glass compositing (sharp canvas only) instead of crashing.
        let ctx = self.d2d_ctx.clone();
        let resized = match self.glass.as_mut() {
            Some(glass) => glass.resize(&ctx, w, h),
            None => Ok(()),
        };
        if let Err(err) = resized {
            eprintln!("[GlassView] glass backdrop resize failed: {err} - glass disabled");
            self.glass = None;
        }
        Ok(())
    }

    fn bind_backbuffer(&mut self) -> Result<(), String> {
        unsafe {
            let surface: IDXGISurface = self
                .swap_chain
                .GetBuffer(0)
                .map_err(|e| format!("SwapChain GetBuffer(0) failed: {e}"))?;

            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };

            let bmp = self
                .d2d_ctx
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                .map_err(|e| format!("CreateBitmapFromDxgiSurface failed: {e}"))?;
            self.d2d_ctx.SetTarget(&bmp);
            self.target_bitmap = Some(bmp);
            Ok(())
        }
    }

    pub fn upload_frame(&mut self, img: &DecodedFrame) -> Result<(), String> {
        unsafe {
            // P1-3: images larger than the device's maximum bitmap size (e.g. a screenshot
            // longer than 16384 px) cannot become one ID2D1Bitmap1; `create_image_upload`
            // cuts them into the tile grid of `plan_tiles` and the renderer draws the tiles
            // in image coordinates — zoom, pan and annotations stay exactly where they are.
            let upload = match create_image_upload(
                &self.d2d_ctx,
                img.width,
                img.height,
                &img.pixels_pbgra,
                self.max_bitmap_size,
                TILE_OVERLAP,
            ) {
                Ok(upload) => upload,
                Err((err, loss)) => {
                    // P1-2: a bitmap upload can be the first call to notice a dead device
                    // (D2DERR_RECREATE_TARGET / DXGI_ERROR_DEVICE_REMOVED). Remember it so
                    // the next render() reports the loss and the caller rebuilds the renderer.
                    if let Some(kind) = loss {
                        self.pending_device_loss = Some(kind);
                    }
                    return Err(err);
                }
            };
            if !upload.tiles.is_empty() {
                eprintln!(
                    "[GlassView] oversized image {}x{} exceeds the {} px single-bitmap limit - uploaded as {} tiles",
                    img.width,
                    img.height,
                    self.max_bitmap_size,
                    upload.tiles.len(),
                );
            }
            self.image = upload;
            self.image_size = (img.width, img.height);
            self.image_has_alpha = frame_has_transparency(&img.pixels_pbgra);
            Ok(())
        }
    }

    /// P2-5: releases the uploaded frame (single bitmap, tile grid and mip alike) so the
    /// canvas holds no stale GPU texture once the image is gone. Used when the last image
    /// of a folder is recycled and the app returns to the welcome card: without this the
    /// deleted picture kept painting behind the welcome card on the next `render_now()`.
    /// The next `upload_frame` repopulates everything as usual.
    pub fn clear_image(&mut self) {
        self.image = ImageUpload::default();
        self.image_size = (0, 0);
        self.image_has_alpha = false;
    }

    /// P3-3: uploads the second picture (B) of the dual-image compare view. Same tiling /
    /// mip path as `upload_frame`; a dead device noticed during the upload is recorded in
    /// `pending_device_loss` exactly like the main frame.
    pub fn upload_compare_frame(&mut self, img: &DecodedFrame) -> Result<(), String> {
        unsafe {
            let upload = match create_image_upload(
                &self.d2d_ctx,
                img.width,
                img.height,
                &img.pixels_pbgra,
                self.max_bitmap_size,
                TILE_OVERLAP,
            ) {
                Ok(upload) => upload,
                Err((err, loss)) => {
                    if let Some(kind) = loss {
                        self.pending_device_loss = Some(kind);
                    }
                    return Err(err);
                }
            };
            self.image_b = upload;
            self.image_b_size = (img.width, img.height);
            self.image_b_has_alpha = frame_has_transparency(&img.pixels_pbgra);
            Ok(())
        }
    }

    /// P3-3: drops the compare picture B and leaves the compare layout (back to the normal
    /// single-picture canvas on the next render).
    pub fn clear_compare(&mut self) {
        self.image_b = ImageUpload::default();
        self.image_b_size = (0, 0);
        self.image_b_has_alpha = false;
        self.compare = None;
    }

    /// P3-3: sets / clears the compare layout. Only takes effect while picture B is
    /// uploaded (`has_compare`), so a layout alone never blanks the canvas.
    pub fn set_compare(&mut self, spec: Option<CompareSpec>) {
        self.compare = spec;
    }

    /// Uploads a floating pasted image for interactive 4-edge drag-to-stitch.
    pub fn upload_paste_overlay(&mut self, img: &DecodedFrame) -> Result<(), String> {
        unsafe {
            let upload = match create_image_upload(
                &self.d2d_ctx,
                img.width,
                img.height,
                &img.pixels_pbgra,
                self.max_bitmap_size,
                TILE_OVERLAP,
            ) {
                Ok(upload) => upload,
                Err((err, loss)) => {
                    if let Some(kind) = loss {
                        self.pending_device_loss = Some(kind);
                    }
                    return Err(err);
                }
            };
            self.paste_image = upload;
            self.paste_image_size = (img.width, img.height);
            self.paste_image_has_alpha = frame_has_transparency(&img.pixels_pbgra);
            Ok(())
        }
    }

    /// Drops the uploaded floating pasted image and clears its overlay state.
    pub fn clear_paste_overlay(&mut self) {
        self.paste_image = ImageUpload::default();
        self.paste_image_size = (0, 0);
        self.paste_image_has_alpha = false;
        self.paste_overlay = None;
    }

    /// Updates the floating paste overlay's animation and position parameters.
    pub fn set_paste_overlay(&mut self, spec: Option<PasteOverlayRender>) {
        self.paste_overlay = spec;
    }

    /// Updates the long-press hold progress ring drawn in screen space.
    pub fn set_long_press_ring(&mut self, ring: Option<LongPressRingRender>) {
        self.long_press_ring = ring;
    }

    /// Computes `(zoom, pan_x, pan_y)` that fits `bounds` (in base image space, upright)
    /// centred inside the viewport with scale factor `pad` (`1.0` matches `compute_fit_zoom`).
    pub fn compute_camera_for_bounds(&self, bounds: RectF, pad: f32) -> (f32, f32, f32) {
        let bw = bounds.w.max(1.0);
        let bh = bounds.h.max(1.0);
        let vw = self.viewport.0 as f32 * pad.clamp(0.1, 1.0);
        let vh = self.viewport.1 as f32 * pad.clamp(0.1, 1.0);
        let zoom = (vw / bw).min(vh / bh).clamp(0.05, 1.0);
        let base_cx = self.image_size.0 as f32 * 0.5;
        let base_cy = self.image_size.1 as f32 * 0.5;
        let bounds_cx = bounds.x + bw * 0.5;
        let bounds_cy = bounds.y + bh * 0.5;
        let pan_x = (base_cx - bounds_cx) * zoom;
        let pan_y = (base_cy - bounds_cy) * zoom;
        (zoom, pan_x, pan_y)
    }

    /// P3-3: true when a compare scene can be drawn: layout set and both pictures uploaded.
    fn has_compare(&self) -> bool {
        self.compare.is_some() && self.has_image() && !self.image_b.is_empty()
    }

    /// True when an image is currently uploaded, as one bitmap or as a tile grid.
    fn has_image(&self) -> bool {
        !self.image.is_empty()
    }

    /// P3-3: paints the dual-image compare scene onto the (already cleared) target.
    /// `fit_mode` resolves the layout's own fit zoom (split: union bounds fit the
    /// viewport; side-by-side: both pictures fit their half-width pane at one scale) and
    /// resets the pan, exactly like the normal scene's fit.
    fn draw_compare_scene(&mut self, view: &mut ViewTransform) {
        let Some(spec) = self.compare else {
            return;
        };
        let vw = self.viewport.0 as f32;
        let vh = self.viewport.1 as f32;
        if view.fit_mode {
            view.zoom =
                compare::compare_fit_zoom(spec.mode, vw, vh, self.image_size, self.image_b_size);
            view.pan_x = 0.0;
            view.pan_y = 0.0;
        }
        let checker = if (self.image_has_alpha || self.image_b_has_alpha)
            && self.bg_plate == BgPlate::Checker
        {
            self.ensure_checker_tile(self.light_theme)
        } else {
            None
        };
        let a = ComparePicture {
            upload: &self.image,
            size: self.image_size,
            has_alpha: self.image_has_alpha,
        };
        let b = ComparePicture {
            upload: &self.image_b,
            size: self.image_b_size,
            has_alpha: self.image_b_has_alpha,
        };
        unsafe {
            draw_compare_pictures(
                &self.d2d_ctx,
                &a,
                &b,
                spec,
                view.zoom,
                view.pan_x,
                view.pan_y,
                vw,
                vh,
                self.light_theme,
                self.bg_plate,
                checker.as_ref(),
            );
        }
    }

    /// Lazily builds (and caches) a 2×2-cell checkerboard tile bitmap for the given theme.
    /// The tile is 16×16 px with 8px cells: dark `#1e2430`/`#262e3d`, light `#f1f5f9`/`#e2e8f0`.
    fn ensure_checker_tile(&mut self, light: bool) -> Option<ID2D1Bitmap1> {
        if let Some((cached_light, bmp)) = &self.checker_tile {
            if *cached_light == light {
                return Some(bmp.clone());
            }
        }
        let size = CHECKER_CELL_PX * 2;
        let pixels = build_checker_tile_pixels(light);
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let bmp = self
                .d2d_ctx
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: size,
                        height: size,
                    },
                    Some(pixels.as_ptr() as *const _),
                    size * 4,
                    &props,
                )
                .ok()?;
            self.checker_tile = Some((light, bmp.clone()));
            Some(bmp)
        }
    }

    fn visible_image_rect(&self, doc: &AnnotationDocument, mode: EditorMode) -> RectF {
        let full = RectF {
            x: 0.0,
            y: 0.0,
            w: self.image_size.0 as f32,
            h: self.image_size.1 as f32,
        };
        if mode == EditorMode::Crop {
            full
        } else {
            doc.crop
                .map(|c| c.clamp_to_image(full.w, full.h))
                .unwrap_or(full)
        }
    }

    pub fn compute_fit_zoom(&self, doc: &AnnotationDocument, mode: EditorMode) -> f32 {
        let vis = self.visible_image_rect(doc, mode);
        let (eff_w, eff_h) = if doc.rotation_quarter % 2 == 1 {
            (vis.h, vis.w)
        } else {
            (vis.w, vis.h)
        };
        if eff_w <= 0.0 || eff_h <= 0.0 {
            return 1.0;
        }
        let pad = if mode == EditorMode::Crop { 0.84 } else { 1.0 };
        let vw = self.viewport.0 as f32 * pad;
        let vh = self.viewport.1 as f32 * pad;
        (vw / eff_w).min(vh / eff_h).clamp(0.05, 1.0)
    }

    /// Computes the exact 2D affine matrix mapping original image pixels -> client screen pixels.
    pub fn image_to_screen_matrix(
        &self,
        view: &ViewTransform,
        doc: &AnnotationDocument,
        mode: EditorMode,
    ) -> Matrix3x2 {
        let vis = self.visible_image_rect(doc, mode);
        let cx = vis.x + vis.w * 0.5;
        let cy = vis.y + vis.h * 0.5;
        let tx = self.viewport.0 as f32 * 0.5 + view.pan_x;
        let ty = self.viewport.1 as f32 * 0.5 + view.pan_y;

        let angle = (doc.rotation_quarter as f32) * std::f32::consts::FRAC_PI_2;
        let cos = angle.cos();
        let sin = angle.sin();
        let s = view.zoom;
        let fx = if doc.flip_h { -1.0f32 } else { 1.0f32 };

        let m11 = s * fx * cos;
        let m12 = s * fx * sin;
        let m21 = -s * sin;
        let m22 = s * cos;
        let m31 = tx - (cx * m11 + cy * m21);
        let m32 = ty - (cx * m12 + cy * m22);

        Matrix3x2 {
            M11: m11,
            M12: m12,
            M21: m21,
            M22: m22,
            M31: m31,
            M32: m32,
        }
    }

    pub fn screen_to_image(
        &self,
        sx: f32,
        sy: f32,
        view: &ViewTransform,
        doc: &AnnotationDocument,
        mode: EditorMode,
    ) -> PointF {
        let m = self.image_to_screen_matrix(view, doc, mode);
        let det = m.M11 * m.M22 - m.M12 * m.M21;
        if det.abs() < 1e-6 {
            return PointF { x: 0.0, y: 0.0 };
        }
        let dx = sx - m.M31;
        let dy = sy - m.M32;
        PointF {
            x: (dx * m.M22 - dy * m.M21) / det,
            y: (-dx * m.M12 + dy * m.M11) / det,
        }
    }

    pub fn image_to_screen(
        &self,
        pt: PointF,
        view: &ViewTransform,
        doc: &AnnotationDocument,
        mode: EditorMode,
    ) -> PointF {
        let m = self.image_to_screen_matrix(view, doc, mode);
        PointF {
            x: pt.x * m.M11 + pt.y * m.M21 + m.M31,
            y: pt.x * m.M12 + pt.y * m.M22 + m.M32,
        }
    }

    /// Renders one frame: the sharp scene, and — when glass surfaces are reported — the
    /// in-canvas frosted glass composited from this frame's own backdrop before `Present`.
    ///
    /// P1-2: returns `Some(kind)` when the GPU device turned out to be gone
    /// (DXGI_ERROR_DEVICE_REMOVED / DXGI_ERROR_DEVICE_RESET / D2DERR_RECREATE_TARGET, or a
    /// loss recorded by an earlier `upload_frame`). The caller must drop this renderer and
    /// build a fresh one; every resource here belongs to the dead device.
    pub fn render(
        &mut self,
        view: &mut ViewTransform,
        doc: &AnnotationDocument,
        mode: EditorMode,
        draft: Option<&AnnotationItem>,
        crop_draft: Option<RectF>,
        source_frame: Option<&DecodedFrame>,
    ) -> Option<DeviceLossKind> {
        // A device loss noticed during an upload (CreateBitmap) surfaces here.
        if let Some(kind) = self.pending_device_loss.take() {
            return Some(kind);
        }
        self.render_count += 1;
        if let Some(at) = self.simulate_loss_at {
            if self.render_count >= at && !SIMULATED_LOSS_FIRED.swap(true, Ordering::SeqCst) {
                eprintln!(
                    "[GlassView] simulated device loss on render #{at} (GLASSVIEW_SIMULATE_DEVICE_LOST)"
                );
                return Some(DeviceLossKind::Removed);
            }
        }
        unsafe {
            // M1b-4: with glass surfaces on screen the sharp scene goes to the offscreen
            // backdrop first, is copied to the swap-chain backbuffer (SOURCE_COPY), and the
            // single gaussian blur of that backdrop is composited through every rounded
            // glass rect — all inside this frame, so glass and canvas can never disagree.
            let glass_framing = self.glass.is_some() && !self.glass_rects.is_empty();
            let backdrop = if glass_framing {
                Some(self.glass.as_ref().unwrap().backdrop().clone())
            } else {
                None
            };

            self.d2d_ctx.BeginDraw();
            if let Some(backdrop) = &backdrop {
                self.d2d_ctx.SetTarget(backdrop);
            }
            self.d2d_ctx.SetTransform(&Matrix3x2::identity());
            self.draw_scene(view, doc, mode, draft, crop_draft, source_frame);

            if let Some(backdrop) = &backdrop {
                if let Some(target) = &self.target_bitmap {
                    self.d2d_ctx.SetTarget(target);
                }
                self.d2d_ctx.SetTransform(&Matrix3x2::identity());
                // Exact copy of the premultiplied backdrop, alpha included: outside the
                // glass rects the backbuffer is pixel-identical to the no-glass path.
                self.d2d_ctx.DrawImage(
                    backdrop,
                    Some(&D2D_POINT_2F { x: 0.0, y: 0.0 }),
                    None,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    D2D1_COMPOSITE_MODE_SOURCE_COPY,
                );
                let ctx = self.d2d_ctx.clone();
                let composite = match self.glass.as_mut() {
                    Some(glass) => glass.composite(&ctx),
                    None => Ok(()),
                };
                if let Err(err) = composite {
                    if !self.glass_error_logged {
                        self.glass_error_logged = true;
                        eprintln!("[GlassView] in-canvas glass composite failed: {err}");
                    }
                }
            }

            if let Err(err) = self.d2d_ctx.EndDraw(None, None) {
                if let Some(kind) = device_loss_from_hresult(err.code().0) {
                    return Some(kind);
                }
            }
            let present = self
                .swap_chain
                .Present(1, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
            if let Some(kind) = device_loss_from_hresult(present.0) {
                return Some(kind);
            }
            if let Err(err) = self.dcomp_device.Commit() {
                if let Some(kind) = device_loss_from_hresult(err.code().0) {
                    return Some(kind);
                }
            }
            None
        }
    }

    /// Draws the sharp scene (substrate, image with checkerboard plate, annotations, crop
    /// overlay) onto the device context's current target.
    fn draw_scene(
        &mut self,
        view: &mut ViewTransform,
        doc: &AnnotationDocument,
        mode: EditorMode,
        draft: Option<&AnnotationItem>,
        crop_draft: Option<RectF>,
        source_frame: Option<&DecodedFrame>,
    ) {
        unsafe {
            let a = if self.has_image() {
                self.window_opacity.clamp(0.05, 1.0)
            } else {
                (self.window_opacity * 0.72).clamp(0.10, 0.94)
            };
            // Calibrated neutral dark obsidian / cool alabaster substrate so images pop with crisp clarity
            let clear = if self.light_theme {
                D2D1_COLOR_F {
                    r: 0.93 * a,
                    g: 0.95 * a,
                    b: 0.98 * a,
                    a,
                }
            } else {
                D2D1_COLOR_F {
                    r: 0.055 * a,
                    g: 0.065 * a,
                    b: 0.095 * a,
                    a,
                }
            };
            self.d2d_ctx.Clear(Some(&clear));

            if self.has_image() {
                // P3-3: dual-image compare (split-wipe / side-by-side) replaces the normal
                // single-picture scene. View-only: both pictures are drawn from their raw
                // frames, the document (crop / rotation / annotations) is not overlaid.
                if self.has_compare() {
                    self.draw_compare_scene(view);
                    return;
                }
                if view.fit_mode {
                    view.zoom = self.compute_fit_zoom(doc, mode);

                    view.pan_x = 0.0;
                    view.pan_y = 0.0;
                }

                let mat = self.image_to_screen_matrix(view, doc, mode);
                self.d2d_ctx.SetTransform(&mat);

                let vis = self.visible_image_rect(doc, mode);
                let clip_active = mode != EditorMode::Crop && doc.crop.is_some();
                if clip_active {
                    self.d2d_ctx.PushAxisAlignedClip(
                        &D2D_RECT_F {
                            left: vis.x,
                            top: vis.y,
                            right: vis.right(),
                            bottom: vis.bottom(),
                        },
                        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    );
                }

                // Transparency plate + hairline frame + the picture itself (single bitmap /
                // tile grid / prefiltered mip) — shared with the compare panes (P3-3).
                let inv_zoom = (1.0 / view.zoom.max(0.05)).clamp(1.0 / 16.0, 20.0);
                let interp = interpolation_mode_for_zoom(view.zoom);
                let checker = if self.image_has_alpha && self.bg_plate == BgPlate::Checker {
                    self.ensure_checker_tile(self.light_theme)
                } else {
                    None
                };
                draw_image_content(
                    &self.d2d_ctx,
                    &self.image,
                    self.image_size,
                    self.image_has_alpha,
                    checker.as_ref(),
                    self.bg_plate,
                    self.light_theme,
                    &mat,
                    view.zoom,
                    interp,
                );

                // P3-1: high-zoom pixel grid (≥800%). Drawn in image space right on top of
                // the pixels and below every annotation / crop overlay, limited to the
                // visible viewport clip rect (never a whole-image walk) and tinted for
                // contrast against the pixels actually on screen. The 1-device-px stroke is
                // snapped onto device pixel centres by `pixel_grid_snap_offsets`.
                if self.pixel_grid && view.zoom >= PIXEL_GRID_MIN_ZOOM {
                    if let Ok(rt) = self.d2d_ctx.cast::<ID2D1RenderTarget>() {
                        let grid_rect = pixel_grid_clip_rect(
                            &mat,
                            self.viewport.0 as f32,
                            self.viewport.1 as f32,
                            vis,
                            self.image_size.0,
                            self.image_size.1,
                        );
                        let avg_luma =
                            source_frame.and_then(|f| visible_average_luma(f, grid_rect));
                        let line_col = pixel_grid_line_color(avg_luma, self.light_theme);
                        draw_pixel_grid_lines(
                            &rt,
                            grid_rect,
                            self.image_size.0,
                            self.image_size.1,
                            &mat,
                            view.zoom,
                            line_col,
                        );
                    }
                }

                // Draw committed vector annotations + live draft stroke/box/arrow/mosaic
                if let Ok(rt) = self.d2d_ctx.cast::<ID2D1RenderTarget>() {
                    for item in &doc.items {
                        draw_annotation_item(
                            &rt,
                            &self.d2d_factory,
                            self.dwrite.as_ref(),
                            source_frame,
                            item,
                        );
                    }
                    if let Some(d) = draft {
                        draw_annotation_item(
                            &rt,
                            &self.d2d_factory,
                            self.dwrite.as_ref(),
                            source_frame,
                            d,
                        );
                    }

                    if mode == EditorMode::Annotate {
                        if let Some(sel_id) = doc.selected_id {
                            if let Some(sel_item) = doc.items.iter().find(|i| i.id == sel_id) {
                                draw_selection_handles(&rt, sel_item, inv_zoom);
                            }
                        }
                    }

                    if clip_active {
                        self.d2d_ctx.PopAxisAlignedClip();
                    }

                    // Interactive floating paste overlay & 4-edge stitch animation
                    if let Some(overlay_spec) = self.paste_overlay {
                        if !self.paste_image.is_empty() {
                            let overlay_checker = if self.paste_image_has_alpha
                                && self.bg_plate == BgPlate::Checker
                            {
                                self.ensure_checker_tile(self.light_theme)
                            } else {
                                None
                            };
                            draw_paste_overlay(
                                &self.d2d_ctx,
                                &self.d2d_factory,
                                self.image_size,
                                &self.paste_image,
                                self.paste_image_size,
                                self.paste_image_has_alpha,
                                overlay_checker.as_ref(),
                                self.bg_plate,
                                self.light_theme,
                                &mat,
                                view.zoom,
                                interp,
                                &overlay_spec,
                            );
                        }
                    }

                    if mode == EditorMode::Crop {
                        let crop_rect = crop_draft.unwrap_or(RectF {
                            x: 0.0,
                            y: 0.0,
                            w: self.image_size.0 as f32,
                            h: self.image_size.1 as f32,
                        });
                        draw_crop_overlay(
                            &rt,
                            self.image_size.0 as f32,
                            self.image_size.1 as f32,
                            crop_rect,
                            inv_zoom,
                        );
                    }
                } else if clip_active {
                    self.d2d_ctx.PopAxisAlignedClip();
                }

                // Screen-space radial hold ring while long-pressing a stitched tile to detach.
                if let Some(ring) = self.long_press_ring {
                    if ring.progress > 0.01 {
                        self.d2d_ctx.SetTransform(&Matrix3x2::identity());
                        draw_long_press_ring(&self.d2d_ctx, &self.d2d_factory, ring);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// P3-3: dual-image compare drawing (split-wipe / side-by-side)
// ---------------------------------------------------------------------------

/// P3-3: one picture of a compare scene: its uploaded textures, pixel size and whether it
/// carries transparency (checker / plate decision).
struct ComparePicture<'a> {
    upload: &'a ImageUpload,
    size: (u32, u32),
    has_alpha: bool,
}

/// P3-3: draws one uploaded picture under the current image→screen transform — the
/// transparency plate (checker / solid), the hairline frame and the picture itself (single
/// bitmap / tile grid / prefiltered mip). Extracted from `draw_scene` so the compare panes
/// render with the exact same plate / frame / interpolation rules as the normal canvas.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_image_content(
    ctx: &ID2D1DeviceContext,
    upload: &ImageUpload,
    size: (u32, u32),
    has_alpha: bool,
    checker: Option<&ID2D1Bitmap1>,
    bg_plate: BgPlate,
    light_theme: bool,
    mat: &Matrix3x2,
    zoom: f32,
    interp: D2D1_INTERPOLATION_MODE,
) {
    let inv_zoom = (1.0 / zoom.max(0.05)).clamp(1.0 / 16.0, 20.0);
    let img_rect = D2D_RECT_F {
        left: 0.0,
        top: 0.0,
        right: size.0 as f32,
        bottom: size.1 as f32,
    };
    if has_alpha {
        ctx.PushAxisAlignedClip(&img_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        if let Ok(rt) = ctx.cast::<ID2D1RenderTarget>() {
            match bg_plate {
                BgPlate::Checker => {
                    if let Some(tile) = checker {
                        let brush_props = D2D1_BITMAP_BRUSH_PROPERTIES {
                            extendModeX: D2D1_EXTEND_MODE_WRAP,
                            extendModeY: D2D1_EXTEND_MODE_WRAP,
                            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                        };
                        if let Ok(brush) =
                            rt.CreateBitmapBrush(tile, Some(&brush_props as *const _), None)
                        {
                            // Scale the 16px tile by 1/zoom so each cube stays 8 device px
                            let t = Matrix3x2 {
                                M11: inv_zoom,
                                M22: inv_zoom,
                                ..Matrix3x2::identity()
                            };
                            brush.SetTransform(&t);
                            rt.FillRectangle(&img_rect, &brush);
                        }
                    }
                }
                BgPlate::Dark => {
                    let col = rgb_to_d2d(0x1e2430, 1.0);
                    if let Ok(plate_brush) = rt.CreateSolidColorBrush(&col, None) {
                        rt.FillRectangle(&img_rect, &plate_brush);
                    }
                }
                BgPlate::Light => {
                    let col = rgb_to_d2d(0xf1f5f9, 1.0);
                    if let Ok(plate_brush) = rt.CreateSolidColorBrush(&col, None) {
                        rt.FillRectangle(&img_rect, &plate_brush);
                    }
                }
            }
        }
        ctx.PopAxisAlignedClip();
    }
    if let Ok(rt) = ctx.cast::<ID2D1RenderTarget>() {
        // Delicate 1px hairline border framing the image so white screenshots separate cleanly from the backdrop
        let edge_col = if light_theme {
            D2D1_COLOR_F {
                r: 0.08,
                g: 0.12,
                b: 0.20,
                a: 0.14,
            }
        } else {
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.14,
            }
        };
        if let Ok(edge_brush) = rt.CreateSolidColorBrush(&edge_col, None) {
            rt.DrawRectangle(&img_rect, &edge_brush, 1.0 * inv_zoom, None);
        }
    }
    // Pixel-crisp zoom: nearest-neighbour at ≥300%, cubic when shrinking, linear in between
    // P1-3: an oversized image at < 100% is drawn from its prefiltered mip — one bitmap,
    // so the high-quality cubic downscale resamples the picture as a whole — and at 100%
    // and above from the full-resolution tile grid (the single full-frame bitmap otherwise).
    // Everything stays in image space.
    if let Some(mip) = upload.mip_for_zoom(zoom) {
        draw_image_mip(ctx, mip, size, mat, interp);
    } else {
        draw_image_upload(ctx, upload, size, interp);
    }
}

/// Renders the interactive floating pasted image overlay, 4-edge magnetic dock guides,
/// animated dock preview zone, ghost image, drop shadow and seam merge glow.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_paste_overlay(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    base_size: (u32, u32),
    overlay_upload: &ImageUpload,
    overlay_size: (u32, u32),
    overlay_has_alpha: bool,
    checker: Option<&ID2D1Bitmap1>,
    bg_plate: BgPlate,
    light_theme: bool,
    base_mat: &Matrix3x2,
    zoom: f32,
    interp: D2D1_INTERPOLATION_MODE,
    spec: &PasteOverlayRender,
) {
    let bw = base_size.0 as f32;
    let bh = base_size.1 as f32;
    let ow = overlay_size.0 as f32;
    let oh = overlay_size.1 as f32;
    if bw <= 0.0 || bh <= 0.0 || ow <= 0.0 || oh <= 0.0 {
        return;
    }
    let inv_zoom = (1.0 / zoom.max(0.05)).clamp(1.0 / 16.0, 20.0);
    let rt = ctx.cast::<ID2D1RenderTarget>().ok();

    // 1. Subtle 4-edge dock hints on the base image border while floating/dragging.
    if let Some(rt) = &rt {
        if spec.elevation > 0.05 && spec.merge_pulse <= 0.0 {
            let base_alpha = if spec.dragging { 0.36 } else { 0.20 } * spec.elevation;
            let bar_thick = 4.0 * inv_zoom;
            let gap = 7.0 * inv_zoom;
            let h_span = (bw * 0.32).clamp(24.0 * inv_zoom, bw * 0.7);
            let v_span = (bh * 0.32).clamp(24.0 * inv_zoom, bh * 0.7);
            let guides = [
                (
                    StitchEdge::Top,
                    D2D_RECT_F {
                        left: (bw - h_span) * 0.5,
                        top: -gap - bar_thick,
                        right: (bw + h_span) * 0.5,
                        bottom: -gap,
                    },
                ),
                (
                    StitchEdge::Bottom,
                    D2D_RECT_F {
                        left: (bw - h_span) * 0.5,
                        top: bh + gap,
                        right: (bw + h_span) * 0.5,
                        bottom: bh + gap + bar_thick,
                    },
                ),
                (
                    StitchEdge::Left,
                    D2D_RECT_F {
                        left: -gap - bar_thick,
                        top: (bh - v_span) * 0.5,
                        right: -gap,
                        bottom: (bh + v_span) * 0.5,
                    },
                ),
                (
                    StitchEdge::Right,
                    D2D_RECT_F {
                        left: bw + gap,
                        top: (bh - v_span) * 0.5,
                        right: bw + gap + bar_thick,
                        bottom: (bh + v_span) * 0.5,
                    },
                ),
            ];
            for (edge, rect) in guides {
                let active = spec.hovered_edge == Some(edge);
                let alpha = if active {
                    (0.88 * spec.dock_alpha.max(0.45)).min(0.95)
                } else {
                    base_alpha
                };
                if let Ok(brush) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x38BDF8, alpha), None) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: bar_thick * 0.5,
                        radiusY: bar_thick * 0.5,
                    };
                    rt.FillRoundedRectangle(&rr, &brush);
                }
            }
        }
    }

    // 2. Animated magnetic dock target zone & ghost preview when an edge is engaged.
    if let (Some(edge), Some(dock)) = (spec.hovered_edge, spec.dock_rect) {
        if spec.dock_alpha > 0.01 {
            let da = spec.dock_alpha.clamp(0.0, 1.0);
            let pulse = 0.5 + 0.5 * (spec.phase_sec * 5.2).sin();
            if let Some(rt) = &rt {
                let dock_d2d = D2D_RECT_F {
                    left: dock.x,
                    top: dock.y,
                    right: dock.right(),
                    bottom: dock.bottom(),
                };
                if let Ok(fill) = rt
                    .CreateSolidColorBrush(&rgb_to_d2d(0x38BDF8, (0.10 + 0.06 * pulse) * da), None)
                {
                    rt.FillRectangle(&dock_d2d, &fill);
                }
            }

            // Ghost preview of the pasted image snapped cleanly inside the target dock zone.
            let ghost_opacity = 0.28 * da * spec.elevation;
            if ghost_opacity > 0.01 {
                let ghost_mat = Matrix3x2::translation(dock.x, dock.y) * *base_mat;
                ctx.SetTransform(&ghost_mat);
                let layer_params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: ow,
                        bottom: oh,
                    },
                    geometricMask: std::mem::ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: ghost_opacity,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                ctx.PushLayer(&layer_params, None);
                if let Some(mip) = overlay_upload.mip_for_zoom(zoom) {
                    draw_image_mip(ctx, mip, overlay_size, &ghost_mat, interp);
                } else {
                    draw_image_upload(ctx, overlay_upload, overlay_size, interp);
                }
                ctx.PopLayer();
                ctx.SetTransform(base_mat);
            }

            // Marching dashed border + luminous joining seam bar.
            if let Some(rt) = &rt {
                let dock_d2d = D2D_RECT_F {
                    left: dock.x,
                    top: dock.y,
                    right: dock.right(),
                    bottom: dock.bottom(),
                };
                let dash_props = D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    dashStyle: D2D1_DASH_STYLE_DASH,
                    dashOffset: -spec.phase_sec * 4.5,
                    ..Default::default()
                };
                let dash_style =
                    ID2D1Factory::CreateStrokeStyle(d2d_factory, &dash_props, None).ok();
                if let Ok(stroke) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x38BDF8, 0.88 * da), None)
                {
                    rt.DrawRectangle(&dock_d2d, &stroke, 2.2 * inv_zoom, dash_style.as_ref());
                }

                // Glowing joining seam right between base image and target dock.
                let (p1, p2) = seam_segment(bw, bh, dock, edge);
                if let Ok(glow) = rt
                    .CreateSolidColorBrush(&rgb_to_d2d(0x38BDF8, (0.24 + 0.14 * pulse) * da), None)
                {
                    rt.DrawLine(p1, p2, &glow, 12.0 * inv_zoom, None);
                }
                if let Ok(core) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xE0F2FE, 0.94 * da), None) {
                    rt.DrawLine(p1, p2, &core, 2.6 * inv_zoom, None);
                }
            }
        }
    }

    // 3. Elevated drop shadow beneath the floating pasted image card.
    let elev = spec.elevation.clamp(0.0, 1.0);
    if let Some(rt) = &rt {
        if elev > 0.01 {
            let layers = [
                (14.0 * inv_zoom * elev, 8.0 * inv_zoom * elev, 0.09 * elev),
                (7.0 * inv_zoom * elev, 4.0 * inv_zoom * elev, 0.14 * elev),
                (3.0 * inv_zoom * elev, 2.0 * inv_zoom * elev, 0.18 * elev),
            ];
            for (spread, dy, alpha) in layers {
                if let Ok(sh) = rt.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: alpha,
                    },
                    None,
                ) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: spec.x - spread,
                            top: spec.y - spread + dy,
                            right: spec.x + ow + spread,
                            bottom: spec.y + oh + spread + dy,
                        },
                        radiusX: spread.max(2.0 * inv_zoom),
                        radiusY: spread.max(2.0 * inv_zoom),
                    };
                    rt.FillRoundedRectangle(&rr, &sh);
                }
            }
        }
    }

    // 4. The floating pasted image itself at 100% original pixel dimensions.
    let overlay_mat = Matrix3x2::translation(spec.x, spec.y) * *base_mat;
    ctx.SetTransform(&overlay_mat);
    draw_image_content(
        ctx,
        overlay_upload,
        overlay_size,
        overlay_has_alpha,
        checker,
        bg_plate,
        light_theme,
        &overlay_mat,
        zoom,
        interp,
    );

    // Crisp floating accent rim (fades smoothly to 0 as elevation reaches 0 on commit).
    if elev > 0.01 {
        if let Some(rt) = &rt {
            let card_rect = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: ow,
                bottom: oh,
            };
            if let Ok(halo) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 0.72 * elev), None) {
                rt.DrawRectangle(&card_rect, &halo, 4.0 * inv_zoom, None);
            }
            if let Ok(accent) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x0EA5E9, 0.96 * elev), None) {
                rt.DrawRectangle(&card_rect, &accent, 2.0 * inv_zoom, None);
            }
        }
    }
    ctx.SetTransform(base_mat);

    // 5. Snap-in seam merge highlight sweep as the two images fuse together.
    if spec.merge_pulse > 0.0 {
        if let (Some(rt), Some(edge), Some(dock)) = (&rt, spec.hovered_edge, spec.dock_rect) {
            let wave = (spec.merge_pulse.clamp(0.0, 1.0) * std::f32::consts::PI).sin();
            if wave > 0.01 {
                let (p1, p2) = seam_segment(bw, bh, dock, edge);
                let wide = (6.0 + 18.0 * spec.merge_pulse) * inv_zoom;
                if let Ok(glow) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x38BDF8, 0.55 * wave), None)
                {
                    rt.DrawLine(p1, p2, &glow, wide, None);
                }
                if let Ok(core) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 0.92 * wave), None)
                {
                    rt.DrawLine(p1, p2, &core, 3.2 * inv_zoom, None);
                }
            }
        }
    }
}

fn seam_segment(bw: f32, bh: f32, dock: RectF, edge: StitchEdge) -> (D2D_POINT_2F, D2D_POINT_2F) {
    match edge {
        StitchEdge::Top => (
            D2D_POINT_2F {
                x: dock.x.min(0.0),
                y: 0.0,
            },
            D2D_POINT_2F {
                x: dock.right().max(bw),
                y: 0.0,
            },
        ),
        StitchEdge::Bottom => (
            D2D_POINT_2F {
                x: dock.x.min(0.0),
                y: bh,
            },
            D2D_POINT_2F {
                x: dock.right().max(bw),
                y: bh,
            },
        ),
        StitchEdge::Left => (
            D2D_POINT_2F {
                x: 0.0,
                y: dock.y.min(0.0),
            },
            D2D_POINT_2F {
                x: 0.0,
                y: dock.bottom().max(bh),
            },
        ),
        StitchEdge::Right => (
            D2D_POINT_2F {
                x: bw,
                y: dock.y.min(0.0),
            },
            D2D_POINT_2F {
                x: bw,
                y: dock.bottom().max(bh),
            },
        ),
    }
}

/// Draws a crisp circular hold-progress ring around `(screen_x, screen_y)` in device pixels.
unsafe fn draw_long_press_ring(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    ring: LongPressRingRender,
) {
    let Ok(rt) = ctx.cast::<ID2D1RenderTarget>() else {
        return;
    };
    let p = ring.progress.clamp(0.0, 1.0);
    let r = 20.0f32;
    let center = D2D_POINT_2F {
        x: ring.screen_x,
        y: ring.screen_y,
    };
    if let Ok(bg) = rt.CreateSolidColorBrush(
        &D2D1_COLOR_F {
            r: 0.06,
            g: 0.09,
            b: 0.16,
            a: 0.34,
        },
        None,
    ) {
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: center,
                radiusX: r + 3.0,
                radiusY: r + 3.0,
            },
            &bg,
        );
    }
    if let Ok(track) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 0.32), None) {
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: center,
                radiusX: r,
                radiusY: r,
            },
            &track,
            3.0,
            None,
        );
    }
    let steps = ((p * 36.0).ceil() as usize).max(2);
    let start_angle = -std::f32::consts::FRAC_PI_2;
    let sweep = p * std::f32::consts::TAU;
    if let Ok(path) = d2d_factory.CreatePathGeometry() {
        if let Ok(sink) = path.Open() {
            let p0 = D2D_POINT_2F {
                x: center.x + r * start_angle.cos(),
                y: center.y + r * start_angle.sin(),
            };
            sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
            let mut pts = Vec::with_capacity(steps);
            for i in 1..=steps {
                let a = start_angle + sweep * (i as f32 / steps as f32);
                pts.push(D2D_POINT_2F {
                    x: center.x + r * a.cos(),
                    y: center.y + r * a.sin(),
                });
            }
            sink.AddLines(&pts);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            let round_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let stroke_style =
                ID2D1Factory::CreateStrokeStyle(d2d_factory, &round_props, None).ok();
            if let Ok(accent) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x38BDF8, 0.98), None) {
                rt.DrawGeometry(&path, &accent, 3.6, stroke_style.as_ref());
            }
        }
    }
}

/// P3-3: draws picture `pic` into the device-pixel rectangle `rect` (hard ALIASED clip):
/// split-wipe sides and side-by-side panes both go through here, so an oversized picture
/// can never bleed out of its pane and the clip boundary is a crisp pixel edge.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_compare_picture(
    ctx: &ID2D1DeviceContext,
    pic: &ComparePicture,
    rect: &RectF,
    mat: &Matrix3x2,
    zoom: f32,
    interp: D2D1_INTERPOLATION_MODE,
    light_theme: bool,
    bg_plate: BgPlate,
    checker: Option<&ID2D1Bitmap1>,
) {
    if pic.size.0 == 0 || pic.size.1 == 0 || rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    ctx.SetTransform(&Matrix3x2::identity());
    ctx.PushAxisAlignedClip(
        &D2D_RECT_F {
            left: rect.x,
            top: rect.y,
            right: rect.right(),
            bottom: rect.bottom(),
        },
        D2D1_ANTIALIAS_MODE_ALIASED,
    );
    ctx.SetTransform(mat);
    draw_image_content(
        ctx,
        pic.upload,
        pic.size,
        pic.has_alpha,
        checker,
        bg_plate,
        light_theme,
        mat,
        zoom,
        interp,
    );
    ctx.PopAxisAlignedClip();
    ctx.SetTransform(&Matrix3x2::identity());
}

/// P3-3: the split-wipe divider: a 2 device-px white line on the pixel boundary (with a
/// soft dark under-stroke so it reads on light pictures too) plus the round drag handle at
/// the vertical centre — white disc, accent ring, ‹ › chevrons.
unsafe fn draw_split_divider(
    ctx: &ID2D1DeviceContext,
    viewport_w: f32,
    viewport_h: f32,
    split: f32,
) {
    let Ok(rt) = ctx.cast::<ID2D1RenderTarget>() else {
        return;
    };
    let dx = compare::split_divider_x(viewport_w, split);
    let shadow = D2D1_COLOR_F {
        r: 0.02,
        g: 0.03,
        b: 0.06,
        a: 0.42,
    };
    if let Ok(brush) = rt.CreateSolidColorBrush(&shadow, None) {
        rt.FillRectangle(
            &D2D_RECT_F {
                left: dx - 2.0,
                top: 0.0,
                right: dx + 2.0,
                bottom: viewport_h,
            },
            &brush,
        );
    }
    let line = D2D1_COLOR_F {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 0.96,
    };
    if let Ok(brush) = rt.CreateSolidColorBrush(&line, None) {
        rt.FillRectangle(
            &D2D_RECT_F {
                left: dx - 1.0,
                top: 0.0,
                right: dx + 1.0,
                bottom: viewport_h,
            },
            &brush,
        );
    }
    let cx = dx;
    let cy = (viewport_h * 0.5).round();
    let r = compare::SPLIT_HANDLE_DRAW_RADIUS;
    let halo_col = D2D1_COLOR_F {
        r: 0.02,
        g: 0.03,
        b: 0.06,
        a: 0.36,
    };
    if let Ok(halo) = rt.CreateSolidColorBrush(&halo_col, None) {
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r + 2.5,
                radiusY: r + 2.5,
            },
            &halo,
        );
    }
    let disc_col = D2D1_COLOR_F {
        r: 0.976,
        g: 0.98,
        b: 0.992,
        a: 0.97,
    };
    if let Ok(disc) = rt.CreateSolidColorBrush(&disc_col, None) {
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r,
                radiusY: r,
            },
            &disc,
        );
    }
    if let Ok(ring) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x0ea5e9, 1.0), None) {
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r - 1.0,
                radiusY: r - 1.0,
            },
            &ring,
            2.0,
            None,
        );
    }
    if let Ok(chev) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x0f172a, 1.0), None) {
        for dir in [-1.0f32, 1.0f32] {
            let tip = cx + dir * 7.5;
            let base = cx + dir * 3.0;
            rt.DrawLine(
                D2D_POINT_2F {
                    x: base,
                    y: cy - 5.0,
                },
                D2D_POINT_2F { x: tip, y: cy },
                &chev,
                2.0,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: tip, y: cy },
                D2D_POINT_2F {
                    x: base,
                    y: cy + 5.0,
                },
                &chev,
                2.0,
                None,
            );
        }
    }
}

/// P3-3: hairline in the middle of the side-by-side gutter so the two panes read as
/// separate surfaces (same subtle tone as the picture frame).
unsafe fn draw_side_gutter(
    ctx: &ID2D1DeviceContext,
    viewport_w: f32,
    viewport_h: f32,
    light_theme: bool,
) {
    let Ok(rt) = ctx.cast::<ID2D1RenderTarget>() else {
        return;
    };
    let mid = (viewport_w * 0.5).round();
    let col = if light_theme {
        D2D1_COLOR_F {
            r: 0.06,
            g: 0.09,
            b: 0.16,
            a: 0.16,
        }
    } else {
        D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.16,
        }
    };
    if let Ok(brush) = rt.CreateSolidColorBrush(&col, None) {
        rt.FillRectangle(
            &D2D_RECT_F {
                left: mid - 0.5,
                top: 0.0,
                right: mid + 0.5,
                bottom: viewport_h,
            },
            &brush,
        );
    }
}

/// P3-3: paints the whole compare scene: split-wipe (A clipped left / B clipped right,
/// each picture centred on the shared viewport centre at the same zoom and pan — one
/// shared matrix for equal-size pairs, see `split_matrix_for`; divider + handle on top)
/// or side-by-side (A in the left pane, B in the right pane, same zoom and the same pan
/// delta in both).
#[allow(clippy::too_many_arguments)]
unsafe fn draw_compare_pictures(
    ctx: &ID2D1DeviceContext,
    a: &ComparePicture,
    b: &ComparePicture,
    spec: CompareSpec,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    viewport_w: f32,
    viewport_h: f32,
    light_theme: bool,
    bg_plate: BgPlate,
    checker: Option<&ID2D1Bitmap1>,
) {
    let interp = interpolation_mode_for_zoom(zoom);
    match spec.mode {
        CompareMode::Split => {
            let (left, right) = compare::split_clip_rects(viewport_w, viewport_h, spec.split);
            // P3-4 fix: each picture is centred on the shared viewport centre (same zoom and
            // pan). Equal-size pairs get identical matrices (a true pixel-aligned wipe);
            // different-size pairs keep a small picture B visible right of the divider.
            let mat_a =
                compare::split_matrix_for(viewport_w, viewport_h, zoom, pan_x, pan_y, a.size);
            let mat_b =
                compare::split_matrix_for(viewport_w, viewport_h, zoom, pan_x, pan_y, b.size);
            draw_compare_picture(
                ctx,
                a,
                &left,
                &mat_a,
                zoom,
                interp,
                light_theme,
                bg_plate,
                checker,
            );
            draw_compare_picture(
                ctx,
                b,
                &right,
                &mat_b,
                zoom,
                interp,
                light_theme,
                bg_plate,
                checker,
            );
            draw_split_divider(ctx, viewport_w, viewport_h, spec.split);
        }
        CompareMode::SideBySide => {
            let (left, right) =
                compare::side_by_side_panes(viewport_w, viewport_h, compare::SIDE_BY_SIDE_GUTTER);
            let mat_a = compare::pane_matrix(&left, a.size, zoom, pan_x, pan_y);
            let mat_b = compare::pane_matrix(&right, b.size, zoom, pan_x, pan_y);
            draw_compare_picture(
                ctx,
                a,
                &left,
                &mat_a,
                zoom,
                interp,
                light_theme,
                bg_plate,
                checker,
            );
            draw_compare_picture(
                ctx,
                b,
                &right,
                &mat_b,
                zoom,
                interp,
                light_theme,
                bg_plate,
                checker,
            );
            draw_side_gutter(ctx, viewport_w, viewport_h, light_theme);
        }
    }
    ctx.SetTransform(&Matrix3x2::identity());
}
/// Cheap alpha probe over premultiplied BGRA pixels: returns true as soon as one pixel is not
/// fully opaque, so the checkerboard plate is only drawn behind images that really need it.
fn frame_has_transparency(pixels_pbgra: &[u8]) -> bool {
    pixels_pbgra
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] != 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;
    // P1-3 tile-rendering rig (WARP device + D3D11 texture target for pixel readback).
    use windows::Win32::Graphics::Direct3D11::{
        ID3D11DeviceContext, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ,
        D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
        D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

    fn pixel(pixels: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let off = ((y * size + x) * 4) as usize;
        [
            pixels[off],
            pixels[off + 1],
            pixels[off + 2],
            pixels[off + 3],
        ]
    }

    #[test]
    fn checker_tile_uses_spec_colors_and_8px_cells() {
        assert_eq!(checker_colors(false), (0x1e2430, 0x262e3d));
        assert_eq!(checker_colors(true), (0xf1f5f9, 0xe2e8f0));

        let size = CHECKER_CELL_PX * 2;
        assert_eq!((CHECKER_CELL_PX, size), (8, 16));

        // Premultiplied BGRA: #1e2430 -> B=0x30 G=0x24 R=0x1e A=0xff; #262e3d -> B=0x3d G=0x2e R=0x26
        let dark = build_checker_tile_pixels(false);
        assert_eq!(dark.len(), (size * size * 4) as usize);
        assert_eq!(pixel(&dark, size, 0, 0), [0x30, 0x24, 0x1e, 0xff]);
        assert_eq!(pixel(&dark, size, 7, 7), [0x30, 0x24, 0x1e, 0xff]); // cell boundary sits at 8px
        assert_eq!(pixel(&dark, size, 8, 0), [0x3d, 0x2e, 0x26, 0xff]);
        assert_eq!(pixel(&dark, size, 0, 8), [0x3d, 0x2e, 0x26, 0xff]);
        assert_eq!(pixel(&dark, size, 8, 8), [0x30, 0x24, 0x1e, 0xff]);
        assert_eq!(pixel(&dark, size, 15, 0), [0x3d, 0x2e, 0x26, 0xff]); // last pixel of the odd cell
        assert_eq!(pixel(&dark, size, 15, 15), [0x30, 0x24, 0x1e, 0xff]); // (1,1) cell is even again
        assert!(dark.as_chunks::<4>().0.iter().all(|px| px[3] == 0xff));

        // #f1f5f9 -> B=0xf9 G=0xf5 R=0xf1; #e2e8f0 -> B=0xf0 G=0xe8 R=0xe2
        let light = build_checker_tile_pixels(true);
        assert_eq!(pixel(&light, size, 0, 0), [0xf9, 0xf5, 0xf1, 0xff]);
        assert_eq!(pixel(&light, size, 8, 0), [0xf0, 0xe8, 0xe2, 0xff]);
        assert_eq!(pixel(&light, size, 0, 8), [0xf0, 0xe8, 0xe2, 0xff]);
        assert_eq!(pixel(&light, size, 8, 8), [0xf9, 0xf5, 0xf1, 0xff]);
        assert!(light.as_chunks::<4>().0.iter().all(|px| px[3] == 0xff));
    }

    /// Runs the same bitmap-brush plate the live canvas uses through a real Direct2D software
    /// render target at several zoom levels and checks every device pixel: the `1/zoom` brush
    /// transform against the zoom-scaled world transform must keep every checker cell exactly
    /// 8 device pixels (i.e. the brush transform applies in the render target's local space).
    #[test]
    fn checker_brush_stays_8_device_px_at_any_zoom() {
        use windows::Win32::Graphics::Direct2D::{
            D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
            D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        };
        use windows::Win32::Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
            WICBitmapCacheOnLoad,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };

        unsafe {
            let com_initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            {
                let wic: IWICImagingFactory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                        .expect("WIC factory");
                let factory: ID2D1Factory1 =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                        .expect("D2D factory");
                let pixel_format = D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                };
                let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: pixel_format,
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let bmp_props = windows::Win32::Graphics::Direct2D::D2D1_BITMAP_PROPERTIES {
                    pixelFormat: pixel_format,
                    dpiX: 96.0,
                    dpiY: 96.0,
                };

                let tile_size = CHECKER_CELL_PX * 2;
                let tile_pixels = build_checker_tile_pixels(false);
                let (col_a, col_b) = checker_colors(false);
                let bgra = |rgb: u32| [rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8, 0xff];
                let view = 64u32;

                let wic_bmp = wic
                    .CreateBitmap(
                        view,
                        view,
                        &GUID_WICPixelFormat32bppPBGRA,
                        WICBitmapCacheOnLoad,
                    )
                    .expect("wic bitmap");
                let rt = factory
                    .CreateWicBitmapRenderTarget(&wic_bmp, &rt_props)
                    .expect("wic render target");

                for zoom in [0.5f32, 1.0, 2.0, 4.0, 16.0] {
                    rt.BeginDraw();
                    rt.SetTransform(&Matrix3x2::identity());
                    rt.Clear(Some(&D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    }));
                    let tile = rt
                        .CreateBitmap(
                            D2D_SIZE_U {
                                width: tile_size,
                                height: tile_size,
                            },
                            Some(tile_pixels.as_ptr() as *const _),
                            tile_size * 4,
                            &bmp_props,
                        )
                        .expect("tile bitmap");
                    let brush = rt
                        .CreateBitmapBrush(
                            &tile,
                            Some(&D2D1_BITMAP_BRUSH_PROPERTIES {
                                extendModeX: D2D1_EXTEND_MODE_WRAP,
                                extendModeY: D2D1_EXTEND_MODE_WRAP,
                                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                            }),
                            None,
                        )
                        .expect("bitmap brush");
                    rt.SetTransform(&Matrix3x2 {
                        M11: zoom,
                        M22: zoom,
                        ..Matrix3x2::identity()
                    });
                    brush.SetTransform(&Matrix3x2 {
                        M11: 1.0 / zoom,
                        M22: 1.0 / zoom,
                        ..Matrix3x2::identity()
                    });
                    let extent = view as f32 / zoom;
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: extent,
                            bottom: extent,
                        },
                        &brush,
                    );
                    rt.EndDraw(None, None).expect("EndDraw");

                    let stride = view * 4;
                    let mut out = vec![0u8; (stride * view) as usize];
                    wic_bmp
                        .CopyPixels(std::ptr::null(), stride, &mut out)
                        .expect("CopyPixels");
                    for y in 0..view {
                        for x in 0..view {
                            let cell = CHECKER_CELL_PX;
                            let odd = ((x / cell) + (y / cell)) % 2 == 1;
                            let expect = bgra(if odd { col_b } else { col_a });
                            let off = ((y * view + x) * 4) as usize;
                            assert_eq!(
                                &out[off..off + 4],
                                &expect[..],
                                "zoom {zoom}: device pixel ({x},{y}) should keep 8px checker cells"
                            );
                        }
                    }
                }
            }
            if com_initialized {
                CoUninitialize();
            }
        }
    }

    #[test]
    fn interpolation_switches_to_nearest_neighbour_at_300_percent() {
        assert_eq!(
            interpolation_mode_for_zoom(4.0),
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        );
        assert_eq!(
            interpolation_mode_for_zoom(3.0),
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        );
        assert_eq!(
            interpolation_mode_for_zoom(2.999),
            D2D1_INTERPOLATION_MODE_LINEAR
        );
        assert_eq!(
            interpolation_mode_for_zoom(1.0),
            D2D1_INTERPOLATION_MODE_LINEAR
        );
        assert_eq!(
            interpolation_mode_for_zoom(0.5),
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
        );
    }

    // -------------------------------------------------------------------------------------
    // P1-2: WARP fallback + device-loss recovery
    // -------------------------------------------------------------------------------------

    #[test]
    fn device_loss_hresults_are_classified() {
        // The exact three codes the recovery contract names (pinned as literals so an ABI
        // change in the bindings could never silently re-route them).
        assert_eq!(
            device_loss_from_hresult(0x887A0005u32 as i32),
            Some(DeviceLossKind::Removed)
        );
        assert_eq!(
            device_loss_from_hresult(0x887A0007u32 as i32),
            Some(DeviceLossKind::Reset)
        );
        assert_eq!(
            device_loss_from_hresult(0x8899000Cu32 as i32),
            Some(DeviceLossKind::RecreateTarget)
        );
        assert_eq!(
            device_loss_from_hresult(DXGI_ERROR_DEVICE_REMOVED.0),
            Some(DeviceLossKind::Removed)
        );
        assert_eq!(
            device_loss_from_hresult(DXGI_ERROR_DEVICE_RESET.0),
            Some(DeviceLossKind::Reset)
        );
        assert_eq!(
            device_loss_from_hresult(DXGI_ERROR_DEVICE_HUNG.0),
            Some(DeviceLossKind::Hung)
        );
        assert_eq!(
            device_loss_from_hresult(D2DERR_RECREATE_TARGET.0),
            Some(DeviceLossKind::RecreateTarget)
        );
        // Ordinary failures are not a lost device: the frame is dropped like before.
        assert_eq!(device_loss_from_hresult(0), None);
        assert_eq!(device_loss_from_hresult(0x80004005u32 as i32), None);
        assert_eq!(device_loss_from_hresult(0x887A0001u32 as i32), None);
        assert_eq!(DeviceLossKind::Removed.label(), "DXGI_ERROR_DEVICE_REMOVED");
        assert_eq!(
            DeviceLossKind::RecreateTarget.label(),
            "D2DERR_RECREATE_TARGET"
        );
    }

    #[test]
    fn render_backend_plan_falls_back_from_hardware_to_warp() {
        // Hardware is always tried first; WARP is the automatic fallback behind it.
        let plan = render_backend_plan();
        assert_eq!(plan, [RenderBackend::Hardware, RenderBackend::Warp]);
        assert_eq!(plan[0].label(), "hardware");
        assert_eq!(plan[1].label(), "warp");
        assert_ne!(plan[0].driver_type(), plan[1].driver_type());
        // GLASSVIEW_FORCE_WARP switch parsing (forces the fallback on a healthy GPU).
        assert!(env_flag_set(Some("1")));
        assert!(env_flag_set(Some(" true ")));
        assert!(env_flag_set(Some("YES")));
        assert!(env_flag_set(Some("on")));
        assert!(!env_flag_set(Some("0")));
        assert!(!env_flag_set(Some("off")));
        assert!(!env_flag_set(Some("")));
        assert!(!env_flag_set(None));
    }

    #[test]
    fn simulated_device_loss_parsing() {
        // GLASSVIEW_SIMULATE_DEVICE_LOST=<render index> (1-based).
        assert_eq!(parse_simulate_device_lost(Some("1")), Some(1));
        assert_eq!(parse_simulate_device_lost(Some(" 7 ")), Some(7));
        assert_eq!(parse_simulate_device_lost(Some("0")), None);
        assert_eq!(parse_simulate_device_lost(Some("-3")), None);
        assert_eq!(parse_simulate_device_lost(Some("abc")), None);
        assert_eq!(parse_simulate_device_lost(Some("")), None);
        assert_eq!(parse_simulate_device_lost(None), None);
    }

    /// The WARP path the renderer falls back to really exists on this host: a WARP D3D11
    /// device (BGRA support), a software adapter, the D2D device/context built on it and the
    /// in-canvas glass compositor — everything `Renderer::with_backend(.., Warp)` needs.
    #[test]
    fn warp_device_supports_d2d_interop_and_glass_compositor() {
        use windows::Win32::Graphics::Direct2D::{
            ID2D1Factory1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
        };
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .expect("WARP D3D11CreateDevice");
            let device = device.expect("WARP device handle");
            let dxgi: IDXGIDevice = device.cast().expect("IDXGIDevice on WARP device");
            let adapter = dxgi.GetAdapter().expect("WARP adapter");
            let desc = adapter.GetDesc().expect("WARP adapter desc");
            // 0x1414 = Microsoft: the WARP device must sit on the software adapter.
            assert_eq!(
                desc.VendorId, 0x1414,
                "WARP adapter must be the Microsoft software adapter, got vendor {:#06X}",
                desc.VendorId
            );
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("D2D factory");
            let d2d_device = factory.CreateDevice(&dxgi).expect("D2D device on WARP");
            let ctx = d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .expect("D2D context on WARP");
            let glass = GlassCompositor::try_new(&ctx, 96, 96, 22.0, 1.0);
            assert!(
                glass.is_ok(),
                "glass compositor on WARP failed: {:?}",
                glass.err()
            );
        }
    }

    /// P1-2 recovery contract at the device level: the renderer can be dropped and rebuilt
    /// on the SAME HWND (DirectComposition allows one target per window, so recovery must
    /// release the dead tree first), and the rebuilt renderer uploads + presents the image
    /// again. Uses a hidden top-level window, never shown.
    #[test]
    fn renderer_can_be_rebuilt_on_the_same_hwnd_and_redraws_the_image() {
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, WNDCLASSEXW,
            WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
        };

        unsafe extern "system" fn test_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: windows::Win32::Foundation::WPARAM,
            lparam: windows::Win32::Foundation::LPARAM,
        ) -> windows::Win32::Foundation::LRESULT {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        unsafe {
            let hinstance = GetModuleHandleW(None).expect("module handle");
            let class = w!("GlassViewP12RebuildTestClass");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                class,
                w!("p1-2 rebuild test"),
                WS_POPUP,
                0,
                0,
                320,
                240,
                None,
                None,
                hinstance,
                None,
            )
            .expect("create hidden test window");

            let frame = DecodedFrame {
                width: 2,
                height: 2,
                pixels_pbgra: vec![0x80; 16],
                delay_ms: 0,
            };
            let doc = AnnotationDocument::default();

            let mut first = Renderer::new(hwnd, false, 0.78, 22.0).expect("first renderer");
            let first_backend = first.backend();
            first
                .upload_frame(&frame)
                .expect("upload to first renderer");
            let mut view = ViewTransform::default();
            assert_eq!(
                first.render(&mut view, &doc, EditorMode::View, None, None, Some(&frame)),
                None,
                "healthy renderer must not report a device loss"
            );

            // Simulated loss: recovery drops the dead renderer, then builds a fresh one for
            // the same window and re-uploads the current image.
            drop(first);
            let mut second = Renderer::new(hwnd, false, 0.78, 22.0).expect("rebuild on same hwnd");
            assert_eq!(second.backend(), first_backend);
            second
                .upload_frame(&frame)
                .expect("re-upload after rebuild");
            let mut view = ViewTransform::default();
            assert_eq!(
                second.render(&mut view, &doc, EditorMode::View, None, None, Some(&frame)),
                None,
                "rebuilt renderer must present the image again"
            );
            drop(second);
            let _ = DestroyWindow(hwnd);
        }
    }

    // -------------------------------------------------------------------------------------
    // P1-3: tiled upload for images beyond the device bitmap limit (16384 px on FL11)
    // -------------------------------------------------------------------------------------

    #[test]
    fn plan_tiles_covers_oversized_images_without_exceeding_the_limit() {
        // An image within the device limit stays on the single-bitmap path.
        assert!(plan_tiles(16384, 16384, 16384, TILE_OVERLAP).is_empty());
        assert!(plan_tiles(1024, 768, 16384, TILE_OVERLAP).is_empty());
        assert!(plan_tiles(0, 100, 16, TILE_OVERLAP).is_empty());
        assert!(plan_tiles(100, 0, 16, TILE_OVERLAP).is_empty());
        assert!(plan_tiles(100, 100, 0, TILE_OVERLAP).is_empty());

        // A 1080×20000 long screenshot on a 16384 px device → 2 stacked tiles. Each owns
        // limit - 2*overlap rows and uploads TILE_OVERLAP real neighbour rows on every
        // side that has a neighbour.
        let plan = plan_tiles(1080, 20000, 16384, TILE_OVERLAP);
        assert_eq!(plan.len(), 2);
        let (a, b) = (plan[0], plan[1]);
        assert_eq!((a.x, a.y, a.w, a.h), (0, 0, 1080, 16380));
        assert_eq!((a.src_x, a.src_y, a.src_w, a.src_h), (0, 0, 1080, 16382));
        assert_eq!((b.x, b.y, b.w, b.h), (0, 16380, 1080, 3620));
        assert_eq!((b.src_x, b.src_y, b.src_w, b.src_h), (0, 16378, 1080, 3622));
        assert_eq!(a.h + b.h, 20000, "the two tiles own every row exactly once");
        // Tile A's last two uploaded rows are tile B's first two owned rows (and vice versa).
        assert_eq!(a.src_y + a.src_h, b.y + TILE_OVERLAP);
        assert_eq!(b.src_y + TILE_OVERLAP, a.y + a.h);
        for t in &plan {
            assert!(
                t.src_w <= 16384 && t.src_h <= 16384,
                "tile {t:?} exceeds the device limit"
            );
            assert!(
                t.src_x + t.src_w <= 1080 && t.src_y + t.src_h <= 20000,
                "tile {t:?} leaves the image"
            );
            assert!(t.src_x <= t.x && t.src_y <= t.y);
            assert!(t.x + t.w <= t.src_x + t.src_w && t.y + t.h <= t.src_y + t.src_h);
        }

        // A 20000×17000 panorama exceeds the limit on both axes → 2×2 grid.
        let plan = plan_tiles(20000, 17000, 16384, TILE_OVERLAP);
        assert_eq!(plan.len(), 4);
        let owned: u64 = plan.iter().map(|t| t.w as u64 * t.h as u64).sum();
        assert_eq!(owned, 20000u64 * 17000);
        for t in &plan {
            assert!(
                t.src_w <= 16384 && t.src_h <= 16384,
                "tile {t:?} exceeds the device limit"
            );
            assert!(t.src_x + t.src_w <= 20000 && t.src_y + t.src_h <= 17000);
            assert!(t.w >= 1 && t.h >= 1);
            // Overlap on each side exactly when that side has a neighbour.
            let lead_x = t.x - t.src_x;
            let tail_x = t.src_x + t.src_w - (t.x + t.w);
            let lead_y = t.y - t.src_y;
            let tail_y = t.src_y + t.src_h - (t.y + t.h);
            assert_eq!(lead_x, if t.x > 0 { TILE_OVERLAP } else { 0 }, "tile {t:?}");
            assert_eq!(
                tail_x,
                if t.x + t.w < 20000 { TILE_OVERLAP } else { 0 },
                "tile {t:?}"
            );
            assert_eq!(lead_y, if t.y > 0 { TILE_OVERLAP } else { 0 }, "tile {t:?}");
            assert_eq!(
                tail_y,
                if t.y + t.h < 17000 { TILE_OVERLAP } else { 0 },
                "tile {t:?}"
            );
        }
        // No gaps and no double ownership: every pixel belongs to exactly one tile.
        for (i, t) in plan.iter().enumerate() {
            for u in plan.iter().skip(i + 1) {
                let cols = t.x < u.x + u.w && u.x < t.x + t.w;
                let rows = t.y < u.y + u.h && u.y < t.y + t.h;
                assert!(
                    !(cols && rows),
                    "tiles {t:?} and {u:?} own overlapping pixels"
                );
            }
        }

        // Tiny limits: the overlap shrinks so a tile never exceeds the limit.
        let plan = plan_tiles(5, 3, 2, TILE_OVERLAP); // limit 2 → no room for overlap
        assert_eq!(plan.len(), 6);
        assert!(plan
            .iter()
            .all(|t| t.src_w <= 2 && t.src_h <= 2 && t.w <= 2 && t.h <= 2));
        assert_eq!(
            plan.iter().map(|t| t.w as u64 * t.h as u64).sum::<u64>(),
            15
        );
        let plan = plan_tiles(4, 4, 1, TILE_OVERLAP);
        assert_eq!(plan.len(), 16);
        assert!(plan
            .iter()
            .all(|t| t.src_w == 1 && t.src_h == 1 && t.w == 1 && t.h == 1));
        let plan = plan_tiles(5, 1, 3, TILE_OVERLAP); // limit 3 → 1 px overlap each side
        assert_eq!(plan.len(), 5);
        assert!(plan
            .iter()
            .all(|t| t.src_w <= 3 && t.w == 1 && t.src_h == 1));
        assert_eq!((plan[2].src_x, plan[2].src_w), (1, 3));
        // The real limit is used verbatim: a 16385 px tall frame becomes 2 tiles.
        let plan = plan_tiles(1, 16385, 16384, TILE_OVERLAP);
        assert_eq!(plan.len(), 2);
        assert_eq!(
            (plan[0].y, plan[0].h, plan[0].src_y, plan[0].src_h),
            (0, 16380, 0, 16382)
        );
        assert_eq!(
            (plan[1].y, plan[1].h, plan[1].src_y, plan[1].src_h),
            (16380, 5, 16378, 7)
        );
    }

    /// Deterministic opaque test pattern with hard edges on both axes: colour wedges, a
    /// 1-px checker diagonal and step blocks every 7/5 px — any gap, overlap or misplaced
    /// tile in a tiled draw shows up as a pixel difference against the single-bitmap
    /// reference.
    fn seam_probe_opaque(w: u32, h: u32) -> Vec<u8> {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (b, g, r) = match ((x / 7) + (y / 5)) % 4 {
                    0 => (((x * 9 + y * 3) % 256) as u8, 40u8, 230u8),
                    1 => (30u8, (((x + y) * 13) % 256) as u8, 60u8),
                    2 => (220u8, (((x * 5) % 256) as u8).wrapping_add(120), 20u8),
                    _ => (
                        (((x ^ y) * 17) % 256) as u8,
                        (250u32.saturating_sub(x * 3)) as u8,
                        10u8,
                    ),
                };
                px.extend_from_slice(&[b, g, r, 255]);
            }
        }
        px
    }

    /// Premultiplied BGRA pattern with translucent cells: every third column is 50%
    /// transparent and the last row is fully transparent — an overlap strip that were
    /// SOURCE_OVER-blended twice would show up here.
    fn seam_probe_alpha(w: u32, h: u32) -> Vec<u8> {
        let mut out = seam_probe_opaque(w, h);
        for y in 0..h {
            for x in 0..w {
                let o = ((y * w + x) * 4) as usize;
                let a: u16 = if y + 1 == h {
                    0
                } else if x % 3 == 1 {
                    128
                } else {
                    255
                };
                for c in 0..3 {
                    out[o + c] = ((out[o + c] as u16 * a + 127) / 255) as u8;
                }
                out[o + 3] = a as u8;
            }
        }
        out
    }

    struct TileRig {
        ctx: ID2D1DeviceContext,
        d3d_ctx: ID3D11DeviceContext,
        d3d: ID3D11Device,
        _d2d_device: ID2D1Device,
        _dxgi: IDXGIDevice,
    }

    struct TileTarget {
        bitmap: ID2D1Bitmap1,
        texture: ID3D11Texture2D,
        staging: ID3D11Texture2D,
    }

    impl TileRig {
        /// WARP-backed Direct2D device context (same setup as the renderer's software
        /// fallback). Returns None only when the host has no D3D11 at all.
        fn new() -> Option<Self> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let mut d3d: Option<ID3D11Device> = None;
                if D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    None,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d),
                    None,
                    None,
                )
                .is_err()
                {
                    return None;
                }
                let d3d = d3d?;
                let d3d_ctx = d3d.GetImmediateContext().ok()?;
                let dxgi: IDXGIDevice = d3d.cast().ok()?;
                let factory: ID2D1Factory1 =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
                let d2d_device = factory.CreateDevice(&dxgi).ok()?;
                let ctx = d2d_device
                    .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                    .ok()?;
                Some(Self {
                    ctx,
                    d3d_ctx,
                    d3d,
                    _d2d_device: d2d_device,
                    _dxgi: dxgi,
                })
            }
        }

        fn make_texture(&self, w: u32, h: u32, staging: bool) -> ID3D11Texture2D {
            unsafe {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: if staging {
                        D3D11_USAGE_STAGING
                    } else {
                        D3D11_USAGE_DEFAULT
                    },
                    BindFlags: if staging {
                        0
                    } else {
                        D3D11_BIND_RENDER_TARGET.0 as u32
                    },
                    CPUAccessFlags: if staging {
                        D3D11_CPU_ACCESS_READ.0 as u32
                    } else {
                        0
                    },
                    MiscFlags: 0,
                };
                let mut tex: Option<ID3D11Texture2D> = None;
                self.d3d
                    .CreateTexture2D(&desc, None, Some(&mut tex))
                    .expect("CreateTexture2D");
                tex.expect("target texture")
            }
        }

        /// A D3D11 texture render target the device context can draw into + its staging copy.
        fn target(&self, w: u32, h: u32) -> TileTarget {
            unsafe {
                let texture = self.make_texture(w, h, false);
                let staging = self.make_texture(w, h, true);
                let surface: IDXGISurface = texture.cast().expect("IDXGISurface");
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                };
                let bitmap = self
                    .ctx
                    .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                    .expect("d2d target bitmap");
                TileTarget {
                    bitmap,
                    texture,
                    staging,
                }
            }
        }

        /// Reads the target back as tightly packed premultiplied BGRA.
        fn read(&self, t: &TileTarget, w: u32, h: u32) -> Vec<u8> {
            unsafe {
                self.d3d_ctx.CopyResource(&t.staging, &t.texture);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.d3d_ctx
                    .Map(&t.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .expect("Map staging");
                let row = (w * 4) as usize;
                let pitch = mapped.RowPitch as usize;
                let src = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * h as usize);
                let mut out = vec![0u8; row * h as usize];
                for y in 0..h as usize {
                    out[y * row..(y + 1) * row].copy_from_slice(&src[y * pitch..y * pitch + row]);
                }
                self.d3d_ctx.Unmap(&t.staging, 0);
                out
            }
        }
    }

    /// The tiled draw must be pixel-for-pixel the same picture as the single-bitmap draw:
    /// same transform, same image-space coordinates, no seam, no gap, no double-blended
    /// overlap — for opaque and translucent pixels, at 100% and above where the tile grid
    /// is what the renderer draws. (Below 100% the renderer draws the prefiltered mip
    /// instead, see `downscaled_tiled_image_draws_a_single_mip_bitmap`: Direct2D's
    /// high-quality cubic downscale filters each bitmap on its own, so a minified picture
    /// has to be one bitmap to be resampled as a whole.)
    #[test]
    fn tiled_draw_is_pixel_identical_to_the_single_bitmap() {
        let Some(rig) = TileRig::new() else {
            eprintln!("skip tiled_draw_is_pixel_identical_to_the_single_bitmap: no WARP D2D");
            return;
        };
        unsafe {
            let (w, h) = (53u32, 41u32);
            let max = rig.ctx.GetMaximumBitmapSize();
            assert!(max >= 2048, "unexpected device max bitmap size {max}");
            // A deliberately tiny limit cuts the same 53×41 frame into a 9 × 7 grid
            // (stride 6, 2 px overlap on every interior side) so every seam is exercised.
            let limit = 10u32;
            let (out_w, out_h) = (64u32, 60u32);
            let target_whole = rig.target(out_w, out_h);
            let target_tiled = rig.target(out_w, out_h);

            // (scale, translate x, translate y, interpolation) — the transform is the
            // renderer's image→screen matrix with those zoom / pan values.
            let cases: [(f32, f32, f32, D2D1_INTERPOLATION_MODE, i32); 4] = [
                (1.0, 0.0, 0.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, 0),
                (1.0, 0.37, 0.61, D2D1_INTERPOLATION_MODE_LINEAR, 2),
                (2.3, -3.4, -2.2, D2D1_INTERPOLATION_MODE_LINEAR, 2),
                (3.0, 0.4, 0.25, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, 0),
            ];

            for alpha in [false, true] {
                let pixels = if alpha {
                    seam_probe_alpha(w, h)
                } else {
                    seam_probe_opaque(w, h)
                };
                let whole = create_image_upload(&rig.ctx, w, h, &pixels, max, TILE_OVERLAP)
                    .expect("single upload");
                assert!(whole.bitmap.is_some() && whole.tiles.is_empty());
                let tiled = create_image_upload(&rig.ctx, w, h, &pixels, limit, TILE_OVERLAP)
                    .expect("tiled upload");
                assert!(tiled.bitmap.is_none());
                let plan = plan_tiles(w, h, limit, TILE_OVERLAP);
                assert_eq!(tiled.tiles.len(), plan.len());
                assert!(
                    plan.len() >= 30,
                    "expected a multi-row, multi-column grid, got {}",
                    plan.len()
                );
                for (tile, p) in tiled.tiles.iter().zip(&plan) {
                    assert_eq!((tile.x, tile.y, tile.w, tile.h), (p.x, p.y, p.w, p.h));
                    assert_eq!((tile.src_x, tile.src_y), (p.src_x, p.src_y));
                }

                for &(s, tx, ty, interp, tol) in &cases {
                    let mat = Matrix3x2 {
                        M11: s,
                        M22: s,
                        M31: tx,
                        M32: ty,
                        ..Matrix3x2::identity()
                    };
                    let draw = |target: &TileTarget, upload: &ImageUpload| -> Vec<u8> {
                        rig.ctx.SetTarget(&target.bitmap);
                        rig.ctx.BeginDraw();
                        rig.ctx.SetTransform(&Matrix3x2::identity());
                        rig.ctx.Clear(Some(&D2D1_COLOR_F {
                            r: 0.2,
                            g: 0.35,
                            b: 0.5,
                            a: 1.0,
                        }));
                        rig.ctx.SetTransform(&mat);
                        draw_image_upload(&rig.ctx, upload, (w, h), interp);
                        rig.ctx.EndDraw(None, None).expect("tile test EndDraw");
                        rig.read(target, out_w, out_h)
                    };
                    let reference = draw(&target_whole, &whole);
                    let got = draw(&target_tiled, &tiled);

                    // The reference must really show the image (not just the clear colour).
                    let varied_pixels = reference
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|p| p[0] != 51 || p[1] != 89 || p[2] != 128)
                        .count();
                    assert!(
                        varied_pixels > 1000,
                        "reference draw covers too little: {varied_pixels}px"
                    );

                    // The image's screen-space rect (the transform is scale + translate).
                    // Pixels only partly covered by the image's own outer edge are left
                    // out of the comparison: there Direct2D's antialiasing gives the
                    // single-bitmap quad a slightly different partial coverage than the
                    // tiled quads (both are a 1 px soft edge over the backdrop; no seam
                    // or interior pixel is involved). Everything fully inside the image
                    // must match pixel-for-pixel.
                    let (rect_l, rect_t) = (tx, ty);
                    let (rect_r, rect_b) = (tx + s * w as f32, ty + s * h as f32);
                    let eps = 1e-3f32;
                    let mut worst = 0i32;
                    let mut worst_at = (0u32, 0u32);
                    let mut compared = 0usize;
                    for y in 0..out_h {
                        for x in 0..out_w {
                            let (fx, fy) = (x as f32, y as f32);
                            if fx < rect_l - eps
                                || fy < rect_t - eps
                                || fx + 1.0 > rect_r + eps
                                || fy + 1.0 > rect_b + eps
                            {
                                continue;
                            }
                            compared += 1;
                            let o = ((y * out_w + x) * 4) as usize;
                            for c in 0..4 {
                                let d = (reference[o + c] as i32 - got[o + c] as i32).abs();
                                if d > worst {
                                    worst = d;
                                    worst_at = (x, y);
                                }
                            }
                        }
                    }
                    assert!(
                        compared > 500,
                        "too few fully covered pixels compared: {compared} (scale {s}, pan {tx},{ty})"
                    );
                    eprintln!(
                        "P1-3 tile probe alpha={alpha} scale={s} pan=({tx},{ty}) interp={interp:?}: max diff {worst} at {:?}",
                        worst_at
                    );
                    if worst > tol {
                        let mut dump = String::new();
                        for yy in worst_at.1.saturating_sub(2)..=(worst_at.1 + 2).min(out_h - 1) {
                            for xx in worst_at.0.saturating_sub(2)..=(worst_at.0 + 2).min(out_w - 1)
                            {
                                let o = ((yy * out_w + xx) * 4) as usize;
                                dump.push_str(&format!(
                                    "({xx},{yy}) ref={:?} got={:?} | ",
                                    &reference[o..o + 4],
                                    &got[o..o + 4]
                                ));
                            }
                            dump.push('\n');
                        }
                        panic!(
                            "alpha={alpha} scale={s} pan=({tx},{ty}) interp={interp:?}: tiled draw differs from single-bitmap draw by {worst} at {:?} (tol {tol})\n{dump}",
                            worst_at
                        );
                    }
                }
            }
        }
    }

    /// P1-3 at the renderer level: a frame taller than the device's own
    /// GetMaximumBitmapSize() uploads as a tile grid (where a single CreateBitmap really
    /// fails), renders without reporting a device loss, and a normal frame afterwards goes
    /// back to the single-bitmap path. Uses the WARP backend on a hidden window.
    #[test]
    fn renderer_uploads_an_image_beyond_the_device_bitmap_limit_as_tiles() {
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, WNDCLASSEXW,
            WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
        };

        unsafe extern "system" fn tile_test_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: windows::Win32::Foundation::WPARAM,
            lparam: windows::Win32::Foundation::LPARAM,
        ) -> windows::Win32::Foundation::LRESULT {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        unsafe {
            let hinstance = GetModuleHandleW(None).expect("module handle");
            let class = w!("GlassViewP13TileTestClass");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(tile_test_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                class,
                w!("p1-3 tile test"),
                WS_POPUP,
                0,
                0,
                320,
                240,
                None,
                None,
                hinstance,
                None,
            )
            .expect("create hidden test window");

            let mut renderer = Renderer::with_backend(hwnd, false, 0.78, 22.0, RenderBackend::Warp)
                .expect("WARP renderer");
            let max = renderer.max_bitmap_size;
            assert!(
                max >= 2048,
                "WARP max bitmap size should be the FL11 limit, got {max}"
            );

            // Premise: this device really refuses a bitmap taller than its maximum size —
            // the very failure the tiled path exists to avoid.
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let too_big = renderer.d2d_ctx.CreateBitmap(
                D2D_SIZE_U {
                    width: 16,
                    height: max + 1,
                },
                None,
                0,
                &props,
            );
            assert!(
                too_big.is_err(),
                "Direct2D must reject a bitmap above GetMaximumBitmapSize() ({max})"
            );

            // A normal frame still becomes one bitmap.
            let small = DecodedFrame {
                width: 4,
                height: 3,
                pixels_pbgra: vec![0x80; 4 * 3 * 4],
                delay_ms: 0,
            };
            renderer.upload_frame(&small).expect("small upload");
            assert!(renderer.image.bitmap.is_some() && renderer.image.tiles.is_empty());
            assert_eq!(renderer.image_size, (4, 3));

            // A 12 × (max + 40) "long screenshot": taller than any single bitmap this
            // device can create.
            let (w, tall) = (12u32, max + 40);
            let pixels: Vec<u8> = (0..(w * tall * 4) as usize)
                .map(|i| {
                    if i % 4 == 3 {
                        255
                    } else {
                        ((i / 4) * 7 % 251) as u8
                    }
                })
                .collect();
            let big = DecodedFrame {
                width: w,
                height: tall,
                pixels_pbgra: pixels,
                delay_ms: 0,
            };
            renderer
                .upload_frame(&big)
                .expect("an oversized frame must upload as tiles, not fail");
            assert!(
                renderer.image.bitmap.is_none(),
                "oversized frame must not use one bitmap"
            );
            assert!(renderer.has_image());
            let expected = plan_tiles(w, tall, max, TILE_OVERLAP);
            assert_eq!(renderer.image.tiles.len(), expected.len());
            assert!(
                expected.len() >= 2,
                "a {w}x{tall} frame on a {max} px device needs tiling"
            );
            let mut owned = 0u64;
            for (tile, p) in renderer.image.tiles.iter().zip(&expected) {
                assert!(
                    p.src_w <= max && p.src_h <= max,
                    "tile bitmap {p:?} exceeds the device limit"
                );
                assert_eq!((tile.x, tile.y, tile.w, tile.h), (p.x, p.y, p.w, p.h));
                assert_eq!((tile.src_x, tile.src_y), (p.src_x, p.src_y));
                assert!(tile.x + tile.w <= w && tile.y + tile.h <= tall);
                owned += tile.w as u64 * tile.h as u64;
            }
            assert_eq!(
                owned,
                w as u64 * tall as u64,
                "tiles must own every pixel exactly once"
            );
            assert_eq!(renderer.image_size, (w, tall));
            assert!(!renderer.image_has_alpha);
            // The tiled upload also carries its prefiltered single-bitmap mip for < 100%:
            // 16424 px → one halving → 6 × 8212 px, a single bitmap within the limit.
            let mip = renderer
                .image
                .mip
                .as_ref()
                .expect("tiled upload carries a mip");
            assert_eq!(mip.scale, 2);
            let mip_size = mip.bitmap.GetSize();
            assert_eq!(
                (mip_size.width as u32, mip_size.height as u32),
                (6, tall.div_ceil(2))
            );
            assert!(renderer.image.mip_for_zoom(0.5).is_some());
            assert!(renderer.image.mip_for_zoom(1.0).is_none());

            // Rendering the tiled frame presents without reporting any device loss.
            let doc = AnnotationDocument::default();
            let mut view = ViewTransform::default();
            assert_eq!(
                renderer.render(&mut view, &doc, EditorMode::View, None, None, Some(&big)),
                None,
                "a tiled frame must render on the healthy WARP device"
            );

            // A normal frame afterwards replaces the grid and releases the tiles.
            renderer
                .upload_frame(&small)
                .expect("re-upload small frame");
            assert!(renderer.image.bitmap.is_some() && renderer.image.tiles.is_empty());
            assert_eq!(renderer.image_size, (4, 3));

            drop(renderer);
            let _ = DestroyWindow(hwnd);
        }
    }

    /// P2-5: `clear_image()` drops the uploaded frame so a later render paints only the
    /// substrate — the leftover GPU texture behind the welcome card after the last image of
    /// a folder is recycled. Covers both the single-bitmap and the tiled upload shapes.
    #[test]
    fn clear_image_drops_the_uploaded_frame_so_the_welcome_canvas_is_clean() {
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, WNDCLASSEXW,
            WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
        };

        unsafe extern "system" fn clear_test_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: windows::Win32::Foundation::WPARAM,
            lparam: windows::Win32::Foundation::LPARAM,
        ) -> windows::Win32::Foundation::LRESULT {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        unsafe {
            let hinstance = GetModuleHandleW(None).expect("module handle");
            let class = w!("GlassViewP25ClearTestClass");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(clear_test_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                class,
                w!("p2-5 clear test"),
                WS_POPUP,
                0,
                0,
                320,
                240,
                None,
                None,
                hinstance,
                None,
            )
            .expect("create hidden test window");

            let mut renderer = Renderer::with_backend(hwnd, false, 0.78, 22.0, RenderBackend::Warp)
                .expect("WARP renderer");
            let doc = AnnotationDocument::default();
            let mut view = ViewTransform::default();

            // A translucent 4×3 frame: single bitmap, alpha flag set.
            let translucent = DecodedFrame {
                width: 4,
                height: 3,
                pixels_pbgra: vec![0x80; 4 * 3 * 4],
                delay_ms: 0,
            };
            renderer.upload_frame(&translucent).expect("upload frame");
            assert!(renderer.has_image());
            assert_eq!(renderer.image_size, (4, 3));
            assert!(renderer.image_has_alpha);

            renderer.clear_image();
            assert!(
                !renderer.has_image(),
                "clear_image must drop the uploaded bitmap"
            );
            assert!(renderer.image.bitmap.is_none() && renderer.image.tiles.is_empty());
            assert!(renderer.image.mip.is_none());
            assert_eq!(renderer.image_size, (0, 0));
            assert!(!renderer.image_has_alpha);

            // Rendering after the clear (what show_welcome does) takes the no-image path:
            // no device loss, and the frame stays empty.
            assert_eq!(
                renderer.render(&mut view, &doc, EditorMode::View, None, None, None),
                None,
                "welcome render after clear_image must not report device loss"
            );
            assert!(!renderer.has_image());

            // A tiled upload (above the device limit) is dropped the same way.
            let max = renderer.max_bitmap_size;
            let (w, tall) = (12u32, max + 40);
            let pixels: Vec<u8> = (0..(w * tall * 4) as usize)
                .map(|i| {
                    if i % 4 == 3 {
                        255
                    } else {
                        ((i / 4) * 7 % 251) as u8
                    }
                })
                .collect();
            let big = DecodedFrame {
                width: w,
                height: tall,
                pixels_pbgra: pixels,
                delay_ms: 0,
            };
            renderer.upload_frame(&big).expect("tiled upload");
            assert!(renderer.image.bitmap.is_none() && !renderer.image.tiles.is_empty());
            assert!(renderer.image.mip.is_some());
            renderer.clear_image();
            assert!(!renderer.has_image());
            assert!(renderer.image.tiles.is_empty() && renderer.image.mip.is_none());
            assert_eq!(renderer.image_size, (0, 0));
            assert_eq!(
                renderer.render(&mut view, &doc, EditorMode::View, None, None, None),
                None
            );

            drop(renderer);
            let _ = DestroyWindow(hwnd);
        }
    }

    /// Below 100% a tiled image is drawn from its prefiltered mip: one bitmap (seam-free
    /// by construction), power-of-two box-filtered, mapped back onto the exact image
    /// extent.
    #[test]
    fn mip_downscale_maths_matches_ceil_halving() {
        // How many halvings to fit the device limit (ceil halving, matching the builder).
        assert_eq!(mip_levels_for(16384, 16384), 0);
        assert_eq!(mip_levels_for(20000, 16384), 1); // 20000 → 10000
        assert_eq!(mip_levels_for(32768, 16384), 1);
        assert_eq!(mip_levels_for(32769, 16384), 2); // 32769 → 16385 → 8193
        assert_eq!(mip_levels_for(100000, 16384), 3); // → 50000 → 25000 → 12500
        assert_eq!(mip_levels_for(1, 16384), 0);
        assert_eq!(mip_levels_for(20000, 0), 0);

        // 2×2 box average of premultiplied BGRA with ceil dimensions; odd edges clamp.
        // 3×3 image, one level: pixel value v(x,y) = x + 10y (alpha 255).
        let mut src = Vec::new();
        for y in 0..3u8 {
            for x in 0..3u8 {
                let v = x + 10 * y;
                src.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let (mip, mw, mh) = build_downscale_mip(&src, 3, 3, 1);
        assert_eq!((mw, mh), (2, 2));
        let at = |x: usize, y: usize| mip[(y * 2 + x) * 4];
        assert_eq!(at(0, 0), 6, "avg(0,1,10,11) = 5.5 → 6");
        assert_eq!(at(1, 0), 7, "odd column duplicated: avg(2,2,12,12) = 7");
        assert_eq!(
            at(0, 1),
            21,
            "odd row duplicated: avg(20,21,20,21) = 20.5 → 21"
        );
        assert_eq!(at(1, 1), 22);
        assert_eq!(mip[3], 255);
        // Two levels on 4×4 is the plain average of all 16 pixels.
        let flat: Vec<u8> = (0..4u32)
            .flat_map(|y| (0..4u32).flat_map(move |x| [(x * 16) as u8, (y * 16) as u8, 200, 255]))
            .collect();
        let (m, w2, h2) = build_downscale_mip(&flat, 4, 4, 2);
        assert_eq!((w2, h2), (1, 1));
        assert_eq!(&m[..], &[24, 24, 200, 255]);
        // Zero levels is the identity.
        let (same, sw, sh) = build_downscale_mip(&flat, 4, 4, 0);
        assert_eq!((sw, sh), (4, 4));
        assert_eq!(same, flat);
    }

    /// The mip a tiled upload carries is a single bitmap that lands exactly on the
    /// image's image-space rectangle: at zoom 0.5 one screen pixel is one mip pixel.
    #[test]
    fn downscaled_tiled_image_draws_a_single_mip_bitmap() {
        let Some(rig) = TileRig::new() else {
            eprintln!("skip downscaled_tiled_image_draws_a_single_mip_bitmap: no WARP D2D");
            return;
        };
        unsafe {
            let (w, h) = (16u32, 12u32);
            let pixels = seam_probe_opaque(w, h);
            let limit = 8u32; // 16 > 8 → tiled, one halving: mip 8 × 6
            let upload = create_image_upload(&rig.ctx, w, h, &pixels, limit, TILE_OVERLAP)
                .expect("tiled upload");
            assert!(upload.bitmap.is_none() && !upload.tiles.is_empty());
            let mip = upload
                .mip
                .as_ref()
                .expect("a tiled upload carries its prefiltered mip");
            assert_eq!(mip.scale, 2);
            // Only the minified view uses the mip; 100% and above draw the tile grid.
            assert!(upload.mip_for_zoom(0.99).is_some());
            assert!(upload.mip_for_zoom(1.0).is_none());
            assert!(upload.mip_for_zoom(2.0).is_none());
            assert!(upload.mip_for_zoom(3.0).is_none());

            let (mip_px, mw, mh) = build_downscale_mip(&pixels, w, h, 1);
            assert_eq!((mw, mh), (8, 6));

            // At zoom 0.5 the mip is drawn at its natural size (8×6 at 0,0). Every screen
            // pixel in that rect must be the CPU mip pixel: the scale-up by `mip.scale`
            // lands the mip exactly on the image's image-space rectangle.
            let (out_w, out_h) = (24u32, 20u32);
            let target = rig.target(out_w, out_h);
            rig.ctx.SetTarget(&target.bitmap);
            rig.ctx.BeginDraw();
            rig.ctx.SetTransform(&Matrix3x2::identity());
            rig.ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.2,
                g: 0.35,
                b: 0.5,
                a: 1.0,
            }));
            let mat = Matrix3x2 {
                M11: 0.5,
                M22: 0.5,
                M31: 0.0,
                M32: 0.0,
                ..Matrix3x2::identity()
            };
            draw_image_mip(&rig.ctx, mip, (w, h), &mat, D2D1_INTERPOLATION_MODE_LINEAR);
            rig.ctx.EndDraw(None, None).expect("mip EndDraw");
            let got = rig.read(&target, out_w, out_h);
            for y in 0..mh {
                for x in 0..mw {
                    let o = ((y * out_w + x) * 4) as usize;
                    let m = ((y * mw + x) * 4) as usize;
                    for c in 0..4 {
                        assert!(
                            (got[o + c] as i32 - mip_px[m + c] as i32).abs() <= 1,
                            "mip pixel ({x},{y}) channel {c}: screen {:?} vs mip {:?}",
                            &got[o..o + 4],
                            &mip_px[m..m + 4]
                        );
                    }
                }
            }
            // Outside the 8×6 image rect the canvas keeps the clear colour.
            for (x, y) in [(8u32, 0u32), (0, 6), (23, 19), (12, 10)] {
                let o = ((y * out_w + x) * 4) as usize;
                assert_eq!(
                    &got[o..o + 4],
                    &[128, 89, 51, 255],
                    "the mip draw must cover exactly the image rect, not ({x},{y})"
                );
            }
        }
    }

    // -----------------------------------------------------------------------
    // P3-1: high-zoom pixel grid
    // -----------------------------------------------------------------------

    /// P3-1: the grid only exists at ≥ 800%, only for the pixel boundaries inside the
    /// visible image-space rectangle, never for the image's own outer edge, and its size is
    /// bounded by the viewport rather than by the picture (no whole-image walk).
    #[test]
    fn pixel_grid_lines_are_clipped_to_the_visible_viewport() {
        // Below 800%: no lines at all, even for a big visible rect.
        let (xs, ys) = visible_pixel_grid_lines(0.0, 0.0, 400.0, 400.0, 1000, 1000, 7.99);
        assert!(
            xs.is_empty() && ys.is_empty(),
            "grid must stay hidden below 800%"
        );
        // 800% exactly turns it on.
        let (xs, ys) = visible_pixel_grid_lines(10.2, 5.0, 20.7, 9.4, 100, 100, 8.0);
        assert_eq!(xs, vec![11, 12, 13, 14, 15, 16, 17, 18, 19, 20]);
        assert_eq!(ys, vec![5, 6, 7, 8, 9]);
        // A boundary on the right/bottom edge (half-open span) is not drawn: [0, 2) → k = 1.
        assert_eq!(
            visible_pixel_grid_lines(0.0, 0.0, 2.0, 2.0, 4, 4, 8.0),
            (vec![1], vec![1])
        );
        // The image's outer edges are never grid lines (a 1-px image has no boundary).
        let (xs, ys) = visible_pixel_grid_lines(0.0, 0.0, 4.0, 3.0, 4, 3, 8.0);
        assert_eq!(xs, vec![1, 2, 3]);
        assert_eq!(ys, vec![1, 2]);
        assert_eq!(
            visible_pixel_grid_lines(0.0, 0.0, 1.0, 1.0, 1, 1, 16.0),
            (vec![], vec![])
        );
        // Visible rect partially outside the image: clamped to the image bounds.
        let (xs, ys) = visible_pixel_grid_lines(-5.0, -5.0, 3.5, 2.5, 10, 10, 8.0);
        assert_eq!(xs, vec![1, 2, 3]);
        assert_eq!(ys, vec![1, 2]);
        // Visible rect completely outside the image, empty rect, zero-size image, NaN: none.
        assert_eq!(
            visible_pixel_grid_lines(20.0, 20.0, 30.0, 30.0, 10, 10, 8.0),
            (vec![], vec![])
        );
        assert_eq!(
            visible_pixel_grid_lines(2.0, 2.0, 2.0, 5.0, 10, 10, 8.0),
            (vec![], vec![])
        );
        assert_eq!(
            visible_pixel_grid_lines(0.0, 0.0, 5.0, 5.0, 0, 10, 8.0),
            (vec![], vec![])
        );
        assert_eq!(
            visible_pixel_grid_lines(f32::NAN, 0.0, 5.0, 5.0, 10, 10, 8.0),
            (vec![], vec![])
        );

        // Huge picture, 400×600 viewport at 800%: the viewport shows 50 × 75 image pixels,
        // so only 50 + 75 lines exist — the generator never touches the 100000² image.
        let (xs, ys) =
            visible_pixel_grid_lines(50000.3, 20000.0, 50050.3, 20075.0, 100_000, 100_000, 8.0);
        assert_eq!(xs.len(), 50, "vertical lines bounded by the visible span");
        assert_eq!(ys.len(), 75, "horizontal lines bounded by the visible span");
        assert_eq!(*xs.first().unwrap(), 50001);
        assert_eq!(*xs.last().unwrap(), 50050);
        assert_eq!(*ys.first().unwrap(), 20000);
        assert_eq!(*ys.last().unwrap(), 20074);
        // Doubling the zoom halves the line count again (fewer image pixels on screen).
        let (xs2, ys2) =
            visible_pixel_grid_lines(50000.3, 20000.0, 50025.3, 20037.5, 100_000, 100_000, 16.0);
        assert_eq!(xs2.len(), 25);
        assert_eq!(ys2.len(), 38);
        assert!(xs2.len() + ys2.len() < xs.len() + ys.len());
    }

    /// P3-1: the grid line colour adapts to the pixels it marks — light lines over dark
    /// pixels, dark lines over bright pixels, stronger where the contrast gap is larger,
    /// always semi-transparent; no pixel data falls back to the theme polarity.
    #[test]
    fn pixel_grid_line_colour_adapts_to_the_visible_pixels() {
        let dark = pixel_grid_line_color(Some(8.0), false);
        assert_eq!((dark.r, dark.g, dark.b), (1.0, 1.0, 1.0));
        assert!(
            dark.a > 0.29 && dark.a <= 0.32 + 1e-6,
            "dark image → strong light line, a={}",
            dark.a
        );

        let bright = pixel_grid_line_color(Some(250.0), false);
        assert_eq!((bright.r, bright.g, bright.b), (0.0, 0.0, 0.0));
        assert!(
            bright.a > 0.29 && bright.a <= 0.32 + 1e-6,
            "bright image → strong dark line, a={}",
            bright.a
        );

        // Mid-grey sits at the minimum strength but still draws (a hairline, never 0).
        let mid = pixel_grid_line_color(Some(128.0), true);
        assert!(
            mid.a >= 0.16 - 1e-6 && mid.a < 0.2,
            "mid grey → faint line, a={}",
            mid.a
        );
        let mid_light = pixel_grid_line_color(Some(100.0), true);
        let mid_dark = pixel_grid_line_color(Some(20.0), true);
        assert!(mid_light.a > mid.a, "further from mid-grey → stronger line");
        assert!(
            mid_dark.a > mid_light.a,
            "further from mid-grey → stronger line"
        );
        assert!(mid_dark.a <= 0.32 + 1e-6);

        // No source pixels: theme fallback — light theme gets a dark line, dark theme a light one.
        let fallback_light = pixel_grid_line_color(None, true);
        assert_eq!(
            (fallback_light.r, fallback_light.g, fallback_light.b),
            (0.0, 0.0, 0.0)
        );
        assert!(fallback_light.a > 0.1 && fallback_light.a <= 0.3);
        let fallback_dark = pixel_grid_line_color(None, false);
        assert_eq!(
            (fallback_dark.r, fallback_dark.g, fallback_dark.b),
            (1.0, 1.0, 1.0)
        );
        assert!(fallback_dark.a > 0.1 && fallback_dark.a <= 0.3);
        // NaN luma is treated like "no data" instead of poisoning the colour.
        let nan = pixel_grid_line_color(Some(f32::NAN), false);
        assert_eq!((nan.r, nan.g, nan.b), (1.0, 1.0, 1.0));
    }

    /// P3-1: the snap offsets move each grid line half a device pixel past its boundary so
    /// the 1-device-px stroke lands on exactly one device pixel column/row — upright,
    /// rotated by 90°, and mirrored.
    #[test]
    fn pixel_grid_snap_offsets_centre_the_stroke_on_device_pixels() {
        let apply = |m: &Matrix3x2, x: f32, y: f32| -> (f32, f32) {
            (x * m.M11 + y * m.M21 + m.M31, x * m.M12 + y * m.M22 + m.M32)
        };
        // Upright at 800%, integer translation: vertical line x=1 lands on x = 8.5 (the
        // centre of device pixel column 8); horizontal line y=1 on y = 8.5 (row 8).
        let upright = Matrix3x2 {
            M11: 8.0,
            M12: 0.0,
            M21: 0.0,
            M22: 8.0,
            M31: 0.0,
            M32: 0.0,
        };
        let (ox, oy) = pixel_grid_snap_offsets(&upright);
        assert!(
            (ox - 0.0625).abs() < 1e-6 && (oy - 0.0625).abs() < 1e-6,
            "upright offsets {ox},{oy}"
        );
        let (sx, _) = apply(&upright, 1.0 + ox, 0.0);
        assert!(
            (sx - 8.5).abs() < 1e-4,
            "vertical boundary 1 → device x {sx}"
        );
        let (_, sy) = apply(&upright, 0.0, 1.0 + oy);
        assert!(
            (sy - 8.5).abs() < 1e-4,
            "horizontal boundary 1 → device y {sy}"
        );

        // Quarter turn (90° clockwise): the image x axis runs down the screen. A vertical
        // image line (x = k) is a horizontal device line — its shifted screen coordinate
        // must sit at +0.5 / -0.5 (a pixel centre), never on an integer boundary.
        let quarter = Matrix3x2 {
            M11: 0.0,
            M12: 8.0,
            M21: -8.0,
            M22: 0.0,
            M31: 100.0,
            M32: 50.0,
        };
        let (ox, oy) = pixel_grid_snap_offsets(&quarter);
        assert!(
            (ox.abs() - 0.0625).abs() < 1e-6 && (oy.abs() - 0.0625).abs() < 1e-6,
            "quarter offsets {ox},{oy}"
        );
        let (_, y0) = apply(&quarter, 2.0, 0.0);
        let (_, y1) = apply(&quarter, 2.0 + ox, 0.0);
        assert!(
            (y1 - y0).abs() - 0.5 < 1e-4,
            "rotated vertical boundary shift {}",
            (y1 - y0).abs()
        );
        let (x0, _) = apply(&quarter, 0.0, 3.0);
        let (x1, _) = apply(&quarter, 0.0, 3.0 + oy);
        assert!(
            (x1 - x0).abs() - 0.5 < 1e-4,
            "rotated horizontal boundary shift {}",
            (x1 - x0).abs()
        );

        // Horizontal flip keeps the offsets at ±0.5 device px.
        let flipped = Matrix3x2 {
            M11: -8.0,
            M12: 0.0,
            M21: 0.0,
            M22: 8.0,
            M31: 200.0,
            M32: 0.0,
        };
        let (ox, oy) = pixel_grid_snap_offsets(&flipped);
        let (sx0, _) = apply(&flipped, 2.0, 0.0);
        let (sx1, _) = apply(&flipped, 2.0 + ox, 0.0);
        assert!(
            ((sx1 - sx0).abs() - 0.5).abs() < 1e-4,
            "flipped vertical shift {}",
            (sx1 - sx0).abs()
        );
        let (_, sy1) = apply(&flipped, 0.0, 1.0 + oy);
        assert!(
            ((sy1 - 8.0).abs() - 0.5).abs() < 1e-4,
            "flipped horizontal lands on pixel centre {sy1}"
        );

        // Degenerate matrix: no NaN, no offset.
        let degenerate = Matrix3x2 {
            M11: 0.0,
            M12: 0.0,
            M21: 0.0,
            M22: 0.0,
            M31: 0.0,
            M32: 0.0,
        };
        assert_eq!(pixel_grid_snap_offsets(&degenerate), (0.0, 0.0));
    }

    /// P3-1: the grid's clip rectangle is the viewport's image-space rect ∩ the visible
    /// image rect ∩ the image bounds — for an upright view and for a 90° rotated one.
    #[test]
    fn pixel_grid_clip_rect_intersects_viewport_visible_rect_and_image() {
        let full = RectF {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
        };
        // Upright 800%, viewport 40×40 at origin: 5×5 image pixels visible.
        let upright = Matrix3x2 {
            M11: 8.0,
            M12: 0.0,
            M21: 0.0,
            M22: 8.0,
            M31: 0.0,
            M32: 0.0,
        };
        let r = pixel_grid_clip_rect(&upright, 40.0, 40.0, full, 100, 100);
        assert!(
            (r.x - 0.0).abs() < 1e-4
                && (r.y - 0.0).abs() < 1e-4
                && (r.w - 5.0).abs() < 1e-4
                && (r.h - 5.0).abs() < 1e-4
        );

        // Panned so the viewport straddles the image's right edge: clipped to the image.
        let panned = Matrix3x2 {
            M11: 8.0,
            M12: 0.0,
            M21: 0.0,
            M22: 8.0,
            M31: -760.0,
            M32: -760.0,
        };
        let r = pixel_grid_clip_rect(&panned, 80.0, 80.0, full, 100, 100);
        // Viewport shows image x 95..105 → clamped to 95..100.
        assert!(
            (r.x - 95.0).abs() < 1e-4 && (r.w - 5.0).abs() < 1e-4,
            "panned clip rect {:?}",
            (r.x, r.w)
        );
        assert!((r.y - 95.0).abs() < 1e-4 && (r.h - 5.0).abs() < 1e-4);

        // A non-destructive crop (visible rect smaller than the image) narrows the grid too.
        let crop = RectF {
            x: 20.0,
            y: 30.0,
            w: 10.0,
            h: 10.0,
        };
        let r = pixel_grid_clip_rect(&upright, 400.0, 400.0, crop, 100, 100);
        assert!(
            (r.x - 20.0).abs() < 1e-4
                && (r.y - 30.0).abs() < 1e-4
                && (r.w - 10.0).abs() < 1e-4
                && (r.h - 10.0).abs() < 1e-4
        );

        // Quarter turn: image x maps down the screen, image y maps left. Viewport 80×160.
        let quarter = Matrix3x2 {
            M11: 0.0,
            M12: 8.0,
            M21: -8.0,
            M22: 0.0,
            M31: 100.0,
            M32: 50.0,
        };
        let r = pixel_grid_clip_rect(&quarter, 80.0, 160.0, full, 100, 100);
        // From the corner mapping: image x ∈ [-6.25, 13.75] → [0, 13.75]; y ∈ [2.5, 12.5].
        assert!(
            (r.x - 0.0).abs() < 1e-4 && (r.w - 13.75).abs() < 1e-4,
            "rotated clip x/w {:?}",
            (r.x, r.w)
        );
        assert!(
            (r.y - 2.5).abs() < 1e-4 && (r.h - 10.0).abs() < 1e-4,
            "rotated clip y/h {:?}",
            (r.y, r.h)
        );

        // Viewport completely outside the image → empty rect (nothing to draw).
        let off = Matrix3x2 {
            M11: 8.0,
            M12: 0.0,
            M21: 0.0,
            M22: 8.0,
            M31: 2000.0,
            M32: 2000.0,
        };
        let r = pixel_grid_clip_rect(&off, 40.0, 40.0, full, 100, 100);
        assert!(
            r.w == 0.0 && r.h == 0.0,
            "off-image clip rect must be empty, got {:?}",
            (r.x, r.y, r.w, r.h)
        );
    }

    /// P3-1: the adaptive line colour is fed from the visible source pixels only, sampled
    /// on a bounded grid (constant cost regardless of image size).
    #[test]
    fn visible_average_luma_samples_only_the_visible_rect() {
        // 8×2 frame: left 4 columns black, right 4 columns white (opaque).
        let mut pixels = Vec::new();
        for _y in 0..2 {
            for x in 0..8 {
                if x < 4 {
                    pixels.extend_from_slice(&[0, 0, 0, 255]);
                } else {
                    pixels.extend_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        let frame = DecodedFrame {
            width: 8,
            height: 2,
            pixels_pbgra: pixels,
            delay_ms: 0,
        };
        let left = visible_average_luma(
            &frame,
            RectF {
                x: 0.0,
                y: 0.0,
                w: 4.0,
                h: 2.0,
            },
        )
        .unwrap();
        let right = visible_average_luma(
            &frame,
            RectF {
                x: 4.0,
                y: 0.0,
                w: 4.0,
                h: 2.0,
            },
        )
        .unwrap();
        let all = visible_average_luma(
            &frame,
            RectF {
                x: 0.0,
                y: 0.0,
                w: 8.0,
                h: 2.0,
            },
        )
        .unwrap();
        assert!(left < 1.0, "black half luma {left}");
        assert!(right > 254.0, "white half luma {right}");
        assert!((all - 127.5).abs() < 1.0, "whole frame luma {all}");
        // Outside the frame / empty rect → None.
        assert_eq!(
            visible_average_luma(
                &frame,
                RectF {
                    x: 20.0,
                    y: 0.0,
                    w: 4.0,
                    h: 2.0
                }
            ),
            None
        );
        assert_eq!(
            visible_average_luma(
                &frame,
                RectF {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 2.0
                }
            ),
            None
        );
        // Fully transparent pixels contribute no luma.
        let clear = DecodedFrame {
            width: 2,
            height: 2,
            pixels_pbgra: vec![0; 16],
            delay_ms: 0,
        };
        assert_eq!(
            visible_average_luma(
                &clear,
                RectF {
                    x: 0.0,
                    y: 0.0,
                    w: 2.0,
                    h: 2.0
                }
            ),
            None
        );
        // A 3000×2000 frame is still sampled on the bounded grid and gives the right mean.
        let big = DecodedFrame {
            width: 3000,
            height: 2000,
            pixels_pbgra: vec![255; 3000 * 2000 * 4],
            delay_ms: 0,
        };
        let l = visible_average_luma(
            &big,
            RectF {
                x: 0.0,
                y: 0.0,
                w: 3000.0,
                h: 2000.0,
            },
        )
        .unwrap();
        assert!((l - 255.0).abs() < 0.5, "big white frame luma {l}");
    }

    /// P3-1 at the WARP device level: the grid draws crisp 1-device-pixel semi-transparent
    /// lines exactly on the visible pixel boundaries, never outside the clip rect, and
    /// draws nothing at all below 800%.
    #[test]
    fn pixel_grid_draws_one_device_pixel_lines_only_inside_the_clip() {
        let Some(rig) = TileRig::new() else {
            eprintln!(
                "skip pixel_grid_draws_one_device_pixel_lines_only_inside_the_clip: no WARP D2D"
            );
            return;
        };
        unsafe {
            // 4×4 mid-grey (128,128,128) image at 800% → 32×32 device pixels. Luma 128 picks
            // the faint white line (alpha 0.16): 128·0.84 + 255·0.16 ≈ 148.
            let (img_w, img_h) = (4u32, 4u32);
            let (out_w, out_h) = (32u32, 32u32);
            let mat = Matrix3x2 {
                M11: 8.0,
                M12: 0.0,
                M21: 0.0,
                M22: 8.0,
                M31: 0.0,
                M32: 0.0,
            };
            let frame = DecodedFrame {
                width: img_w,
                height: img_h,
                pixels_pbgra: [128, 128, 128, 255].repeat((img_w * img_h) as usize),
                delay_ms: 0,
            };
            let target = rig.target(out_w, out_h);
            let render = |grid_rect: RectF, zoom: f32| -> Vec<u8> {
                let vis = RectF {
                    x: 0.0,
                    y: 0.0,
                    w: img_w as f32,
                    h: img_h as f32,
                };
                let clip =
                    pixel_grid_clip_rect(&mat, out_w as f32, out_h as f32, vis, img_w, img_h);
                let luma = visible_average_luma(&frame, clip);
                let color = pixel_grid_line_color(luma, false);
                rig.ctx.SetTarget(&target.bitmap);
                rig.ctx.BeginDraw();
                rig.ctx.SetTransform(&Matrix3x2::identity());
                rig.ctx.Clear(Some(&D2D1_COLOR_F {
                    r: 0.5,
                    g: 0.5,
                    b: 0.5,
                    a: 1.0,
                }));
                rig.ctx.SetTransform(&mat);
                let rt: ID2D1RenderTarget = rig.ctx.cast().expect("ID2D1RenderTarget");
                draw_pixel_grid_lines(&rt, grid_rect, img_w, img_h, &mat, zoom, color);
                rig.ctx.EndDraw(None, None).expect("grid test EndDraw");
                rig.read(&target, out_w, out_h)
            };
            let lum = |buf: &[u8], x: u32, y: u32| -> i32 {
                let o = ((y * out_w + x) * 4) as usize;
                buf[o] as i32
            };

            // 1) Whole image visible: boundaries at image 1, 2, 3 → device columns/rows 8, 16, 24.
            let full = RectF {
                x: 0.0,
                y: 0.0,
                w: 4.0,
                h: 4.0,
            };
            let buf = render(full, 8.0);
            for k in 1..=3u32 {
                let p = k * 8;
                assert!(
                    lum(&buf, p, 4) >= 140,
                    "vertical grid line at device column {p} (got {})",
                    lum(&buf, p, 4)
                );
                assert!(
                    lum(&buf, p, 20) >= 140,
                    "vertical grid line at device column {p} row 20"
                );
                assert!(
                    lum(&buf, 4, p) >= 140,
                    "horizontal grid line at device row {p} (got {})",
                    lum(&buf, 4, p)
                );
                assert!(
                    lum(&buf, 28, p) >= 140,
                    "horizontal grid line at device row {p} col 28"
                );
                // Crisp 1-px line: the neighbouring columns keep the untouched pixel colour.
                assert_eq!(
                    lum(&buf, p - 1, 4),
                    128,
                    "column {} must stay untouched (line is 1px)",
                    p - 1
                );
                assert_eq!(
                    lum(&buf, p + 1, 4),
                    128,
                    "column {} must stay untouched (line is 1px)",
                    p + 1
                );
                assert_eq!(
                    lum(&buf, 4, p - 1),
                    128,
                    "row {} must stay untouched (line is 1px)",
                    p - 1
                );
                assert_eq!(
                    lum(&buf, 4, p + 1),
                    128,
                    "row {} must stay untouched (line is 1px)",
                    p + 1
                );
            }
            // A pixel cell interior is never touched.
            assert_eq!(lum(&buf, 4, 4), 128);
            assert_eq!(lum(&buf, 12, 12), 128);
            // The line is semi-transparent: the pixel still shows through (not pure white).
            assert!(
                lum(&buf, 8, 4) < 200,
                "grid line must stay semi-transparent (got {})",
                lum(&buf, 8, 4)
            );

            // 2) Clip rect covers image x ∈ [0, 2) only: the boundary at x = 2 (column 16)
            //    is not drawn, and the horizontal lines stop at device x = 16.
            let half = RectF {
                x: 0.0,
                y: 0.0,
                w: 2.0,
                h: 4.0,
            };
            let buf = render(half, 8.0);
            assert!(
                lum(&buf, 8, 4) >= 140,
                "k=1 vertical line is inside the clip"
            );
            assert_eq!(
                lum(&buf, 16, 4),
                128,
                "k=2 boundary lies outside the clip → not drawn"
            );
            assert_eq!(
                lum(&buf, 24, 4),
                128,
                "k=3 boundary lies outside the clip → not drawn"
            );
            assert!(
                lum(&buf, 4, 8) >= 140,
                "horizontal line k=1 inside the clip"
            );
            assert!(
                lum(&buf, 14, 8) >= 140,
                "horizontal line k=1 reaches the clip edge (col 14)"
            );
            assert_eq!(
                lum(&buf, 18, 8),
                128,
                "horizontal line stops at the clip edge (col 18 untouched)"
            );
            assert_eq!(lum(&buf, 4, 4), 128);

            // 3) Below 800%: nothing is drawn, every pixel keeps the untouched image colour.
            let buf = render(full, 7.99);
            assert!(
                buf.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|px| px[0] == 128 && px[1] == 128 && px[2] == 128),
                "no grid line may be drawn below 800%"
            );

            // 4) Empty clip rect (viewport off the image): nothing drawn.
            let buf = render(
                RectF {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                },
                8.0,
            );
            assert!(buf.as_chunks::<4>().0.iter().all(|px| px[0] == 128));
        }
    }
    /// P3-3 at the WARP device level: the compare scene draws picture A left of the
    /// divider and picture B right of it through one shared coordinate system (split-wipe),
    /// clips both panes of the side-by-side layout, paints the 2px divider line + round
    /// handle, and shifts both panes by the same pan delta.
    #[test]
    fn compare_scene_draws_split_wipe_and_side_by_side_with_warp() {
        let Some(rig) = TileRig::new() else {
            eprintln!(
                "skip compare_scene_draws_split_wipe_and_side_by_side_with_warp: no WARP D2D"
            );
            return;
        };
        unsafe {
            let (vw, vh) = (128u32, 120u32);
            let (iw, ih) = (32u32, 20u32);
            let max = rig.ctx.GetMaximumBitmapSize();
            // A: opaque red; B: opaque blue — both 32x20.
            let red = DecodedFrame {
                width: iw,
                height: ih,
                pixels_pbgra: [0, 0, 255, 255].repeat((iw * ih) as usize),
                delay_ms: 0,
            };
            let blue = DecodedFrame {
                width: iw,
                height: ih,
                pixels_pbgra: [255, 0, 0, 255].repeat((iw * ih) as usize),
                delay_ms: 0,
            };
            let up_a = create_image_upload(&rig.ctx, iw, ih, &red.pixels_pbgra, max, TILE_OVERLAP)
                .expect("upload A");
            let up_b = create_image_upload(&rig.ctx, iw, ih, &blue.pixels_pbgra, max, TILE_OVERLAP)
                .expect("upload B");
            let pa = ComparePicture {
                upload: &up_a,
                size: (iw, ih),
                has_alpha: false,
            };
            let pb = ComparePicture {
                upload: &up_b,
                size: (iw, ih),
                has_alpha: false,
            };
            let target = rig.target(vw, vh);
            let render = |spec: CompareSpec, zoom: f32, pan_x: f32| -> Vec<u8> {
                rig.ctx.SetTarget(&target.bitmap);
                rig.ctx.BeginDraw();
                rig.ctx.SetTransform(&Matrix3x2::identity());
                rig.ctx.Clear(Some(&D2D1_COLOR_F {
                    r: 0.2,
                    g: 0.2,
                    b: 0.2,
                    a: 1.0,
                }));
                draw_compare_pictures(
                    &rig.ctx,
                    &pa,
                    &pb,
                    spec,
                    zoom,
                    pan_x,
                    0.0,
                    vw as f32,
                    vh as f32,
                    false,
                    BgPlate::Dark,
                    None,
                );
                rig.ctx.EndDraw(None, None).expect("compare test EndDraw");
                rig.read(&target, vw, vh)
            };
            let px = |buf: &[u8], x: u32, y: u32| -> [i32; 3] {
                let o = ((y * vw + x) * 4) as usize;
                [buf[o + 2] as i32, buf[o + 1] as i32, buf[o] as i32] // R, G, B
            };
            let is_red = |c: [i32; 3]| c[0] >= 235 && c[1] <= 20 && c[2] <= 20;
            let is_blue = |c: [i32; 3]| c[2] >= 235 && c[0] <= 20 && c[1] <= 20;
            let is_white = |c: [i32; 3]| c[0] >= 235 && c[1] >= 235 && c[2] >= 235;
            let is_grey = |c: [i32; 3]| {
                (c[0] - 51).abs() <= 4 && (c[1] - 51).abs() <= 4 && (c[2] - 51).abs() <= 4
            };

            // 1) Split-wipe at 400%: the 32x20 pair spans x 0..128, y 20..100 (centred in
            //    the 128x120 viewport), divider at x = 64, handle at (64, 60).
            let split = CompareSpec {
                mode: CompareMode::Split,
                split: 0.5,
            };
            let buf = render(split, 4.0, 0.0);
            assert!(
                is_red(px(&buf, 40, 30)),
                "left of the divider shows A: {:?}",
                px(&buf, 40, 30)
            );
            assert!(
                is_blue(px(&buf, 90, 30)),
                "right of the divider shows B: {:?}",
                px(&buf, 90, 30)
            );
            assert!(
                is_grey(px(&buf, 10, 10)),
                "outside the shared bounds is the substrate: {:?}",
                px(&buf, 10, 10)
            );
            // Divider at x = 64: 2px white line on columns 63..64, soft under-stroke beside it.
            assert!(
                is_white(px(&buf, 63, 30)),
                "divider column 63: {:?}",
                px(&buf, 63, 30)
            );
            assert!(
                is_white(px(&buf, 64, 30)),
                "divider column 64: {:?}",
                px(&buf, 64, 30)
            );
            assert!(
                is_red(px(&buf, 61, 30)),
                "column 61 is still picture A: {:?}",
                px(&buf, 61, 30)
            );
            assert!(
                is_blue(px(&buf, 67, 30)),
                "column 67 is still picture B: {:?}",
                px(&buf, 67, 30)
            );
            let c62 = px(&buf, 62, 30);
            assert!(
                c62[0] > 110 && c62[0] < 210 && c62[1] < 40 && c62[2] < 40,
                "column 62 is picture A under the soft under-stroke: {c62:?}"
            );
            let c65 = px(&buf, 65, 30);
            assert!(
                c65[2] > 110 && c65[2] < 210 && c65[0] < 40,
                "column 65 is picture B under the soft under-stroke: {c65:?}"
            );
            assert!(
                is_blue(px(&buf, 66, 30)),
                "column 66 is still picture B: {:?}",
                px(&buf, 66, 30)
            );
            // The round handle sits at the vertical centre (64, 60): white disc there.
            assert!(
                is_white(px(&buf, 64, 60)),
                "handle centre is the white disc: {:?}",
                px(&buf, 64, 60)
            );
            assert!(
                is_white(px(&buf, 74, 60)),
                "handle disc at +10px: {:?}",
                px(&buf, 74, 60)
            );
            // Far from the handle the line is still white (over the substrate below the picture).
            assert!(
                is_white(px(&buf, 63, 118)),
                "divider near the bottom edge: {:?}",
                px(&buf, 63, 118)
            );

            // 2) Drag the divider to 25% (x = 32): A now owns columns < 32, B the rest.
            let dragged = CompareSpec {
                mode: CompareMode::Split,
                split: 0.25,
            };
            let buf = render(dragged, 4.0, 0.0);
            assert!(
                is_red(px(&buf, 14, 30)),
                "after drag, column 14 shows A: {:?}",
                px(&buf, 14, 30)
            );
            assert!(
                is_blue(px(&buf, 56, 30)),
                "after drag, column 56 shows B: {:?}",
                px(&buf, 56, 30)
            );
            assert!(
                is_white(px(&buf, 31, 30)) && is_white(px(&buf, 32, 30)),
                "divider moved to x=32"
            );

            // 3) Side-by-side at 100%: panes 0..56 and 72..128, 16px gutter with the hairline.
            let side = CompareSpec {
                mode: CompareMode::SideBySide,
                split: 0.5,
            };
            let buf = render(side, 1.0, 0.0);
            assert!(
                is_red(px(&buf, 20, 60)),
                "left pane shows A: {:?}",
                px(&buf, 20, 60)
            );
            assert!(
                is_blue(px(&buf, 100, 60)),
                "right pane shows B: {:?}",
                px(&buf, 100, 60)
            );
            assert!(
                is_grey(px(&buf, 60, 60)),
                "gutter between the panes is the substrate: {:?}",
                px(&buf, 60, 60)
            );
            assert!(
                is_grey(px(&buf, 76, 60)),
                "inside the right pane before the picture starts: {:?}",
                px(&buf, 76, 60)
            );
            let mid = px(&buf, 64, 60);
            assert!(
                mid[0] > 51 && mid[0] < 120,
                "gutter hairline is a subtle lift, not a picture: {mid:?}"
            );
            // Pan +10px: BOTH panes shift right by 10 — the pictures start at 22 and 94.
            let buf = render(side, 1.0, 10.0);
            assert!(
                is_grey(px(&buf, 16, 60)),
                "left pane panned: column 16 is substrate: {:?}",
                px(&buf, 16, 60)
            );
            assert!(
                is_red(px(&buf, 30, 60)),
                "left pane panned: column 30 shows A: {:?}",
                px(&buf, 30, 60)
            );
            assert!(
                is_grey(px(&buf, 88, 60)),
                "right pane panned by the same 10px: column 88 is substrate: {:?}",
                px(&buf, 88, 60)
            );
            assert!(
                is_blue(px(&buf, 100, 60)),
                "right pane panned: column 100 shows B: {:?}",
                px(&buf, 100, 60)
            );
            assert!(
                is_red(px(&buf, 40, 60)),
                "no split divider in side-by-side: {:?}",
                px(&buf, 40, 60)
            );
        }
    }
}

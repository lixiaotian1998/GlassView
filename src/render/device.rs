use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_COMPOSITE_MODE_SOURCE_COPY,
    D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES,
    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_EXTEND_MODE_WRAP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_ANTIALIAS_MODE_ALIASED,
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

use crate::app::config::BgPlate;
use crate::render::glass::{GlassCompositor, GlassRect};
use crate::decode::DecodedFrame;
use crate::editor::document::{AnnotationDocument, AnnotationItem, EditorMode, PointF, RectF};
use crate::render::annotations::{
    create_dwrite_factory, draw_annotation_item, draw_crop_overlay, draw_selection_handles,
    rgb_to_d2d,
};

/// Checkerboard cell size in device pixels (kept screen-sized by scaling with `1 / zoom`).
const CHECKER_CELL_PX: u32 = 8;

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
            (rgb & 0xFF) as u8,        // B
            ((rgb >> 8) & 0xFF) as u8, // G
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
pub(crate) fn interpolation_mode_for_zoom(zoom: f32) -> windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE {
    if zoom >= 3.0 {
        D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
    } else if zoom < 1.0 {
        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
    } else {
        D2D1_INTERPOLATION_MODE_LINEAR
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
        dim = (dim + 1) / 2;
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
        let next_w = (cur_w + 1) / 2;
        let next_h = (cur_h + 1) / 2;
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
        return Err(("D2D upload: frame has zero width or height".to_string(), None));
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
            return Err(("D2D upload: pixel buffer is smaller than its dimensions".to_string(), None));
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
            return Err(("D2D tiled upload: pixel buffer is smaller than its dimensions".to_string(), None));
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
                    format!("D2D CreateBitmap failed ({mip_w}x{mip_h} mip, 1/{} of {width}x{height})", 1u32 << levels),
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
        let pad_r = if tile.x + tile.w >= img_w { TILE_OVERLAP } else { 0 };
        let pad_b = if tile.y + tile.h >= img_h { TILE_OVERLAP } else { 0 };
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

pub struct ViewTransform {
    pub zoom: f32,
    pub fit_mode: bool,
    pub pan_x: f32,
    pub pan_y: f32,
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
    /// Cached 2×2-cell checkerboard tile: `(light_theme, bitmap)`.
    checker_tile: Option<(bool, ID2D1Bitmap1)>,
    viewport: (u32, u32),
    pub light_theme: bool,
    pub bg_plate: BgPlate,
    pub window_opacity: f32,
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
    pub fn new(hwnd: HWND, light_theme: bool, window_opacity: f32, blur_px: f32) -> Result<Self, String> {
        let force_warp = env_flag_set(std::env::var("GLASSVIEW_FORCE_WARP").ok().as_deref());
        let mut last_err = String::new();
        for backend in render_backend_plan() {
            if backend == RenderBackend::Hardware && force_warp {
                last_err = "GLASSVIEW_FORCE_WARP: simulated hardware D3D11 device failure".to_string();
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
                if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
            };
            let glass = match GlassCompositor::try_new(&d2d_ctx, width, height, blur_px, dpi_scale) {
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
                checker_tile: None,
                viewport: (width, height),
                light_theme,
                bg_plate: BgPlate::Checker,
                window_opacity: window_opacity.clamp(0.05, 1.0),
                backend,
                render_count: 0,
                simulate_loss_at: parse_simulate_device_lost(
                    std::env::var("GLASSVIEW_SIMULATE_DEVICE_LOST").ok().as_deref(),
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
                .ResizeBuffers(
                    2,
                    w,
                    h,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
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

    /// True when an image is currently uploaded, as one bitmap or as a tile grid.
    fn has_image(&self) -> bool {
        !self.image.is_empty()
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
        (vw / eff_w).min(vh / eff_h).min(1.0).max(0.05)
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

                // Transparency plate: an 8px device-pixel checkerboard (or a solid dark/light plate)
                // drawn strictly inside the image bounds, only when the frame actually carries alpha.
                // 1/zoom converts image-space lengths to device pixels; zoom ∈ [0.05, 16] keeps this
                // in [1/16, 20], so checker cells stay exactly 8 device px even at 1600%.
                let inv_zoom = (1.0 / view.zoom.max(0.05)).clamp(1.0 / 16.0, 20.0);
                let img_rect = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: self.image_size.0 as f32,
                    bottom: self.image_size.1 as f32,
                };
                if self.image_has_alpha {
                    let tile = if self.bg_plate == BgPlate::Checker {
                        self.ensure_checker_tile(self.light_theme)
                    } else {
                        None
                    };
                    self.d2d_ctx.PushAxisAlignedClip(
                        &img_rect,
                        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    );
                    if let Ok(rt) = self.d2d_ctx.cast::<ID2D1RenderTarget>() {
                        match self.bg_plate {
                            BgPlate::Checker => {
                                if let Some(tile) = &tile {
                                    let brush_props = D2D1_BITMAP_BRUSH_PROPERTIES {
                                        extendModeX: D2D1_EXTEND_MODE_WRAP,
                                        extendModeY: D2D1_EXTEND_MODE_WRAP,
                                        interpolationMode:
                                            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                                    };
                                    if let Ok(brush) = rt.CreateBitmapBrush(
                                        tile,
                                        Some(&brush_props as *const _),
                                        None,
                                    ) {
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
                    self.d2d_ctx.PopAxisAlignedClip();
                }
                if let Ok(rt) = self.d2d_ctx.cast::<ID2D1RenderTarget>() {
                    // Delicate 1px hairline border framing the image so white screenshots separate cleanly from the backdrop
                    let edge_col = if self.light_theme {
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
                let interp = interpolation_mode_for_zoom(view.zoom);
                // P1-3: an oversized image at < 100% is drawn from its prefiltered mip —
                // one bitmap, so the high-quality cubic downscale resamples the picture as
                // a whole — and at 100% and above from the full-resolution tile grid (the
                // single full-frame bitmap otherwise). Everything stays in image space.
                if let Some(mip) = self.image.mip_for_zoom(view.zoom) {
                    draw_image_mip(&self.d2d_ctx, mip, self.image_size, &mat, interp);
                } else {
                    draw_image_upload(&self.d2d_ctx, &self.image, self.image_size, interp);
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
            }

        }
    }
}

/// Cheap alpha probe over premultiplied BGRA pixels: returns true as soon as one pixel is not
/// fully opaque, so the checkerboard plate is only drawn behind images that really need it.
fn frame_has_transparency(pixels_pbgra: &[u8]) -> bool {
    pixels_pbgra
        .chunks_exact(4)
        .any(|px| px[3] != 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;
    // P1-3 tile-rendering rig (WARP device + D3D11 texture target for pixel readback).
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, ID3D11DeviceContext,
        ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

    fn pixel(pixels: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let off = ((y * size + x) * 4) as usize;
        [pixels[off], pixels[off + 1], pixels[off + 2], pixels[off + 3]]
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
        assert!(dark.chunks_exact(4).all(|px| px[3] == 0xff));

        // #f1f5f9 -> B=0xf9 G=0xf5 R=0xf1; #e2e8f0 -> B=0xf0 G=0xe8 R=0xe2
        let light = build_checker_tile_pixels(true);
        assert_eq!(pixel(&light, size, 0, 0), [0xf9, 0xf5, 0xf1, 0xff]);
        assert_eq!(pixel(&light, size, 8, 0), [0xf0, 0xe8, 0xe2, 0xff]);
        assert_eq!(pixel(&light, size, 0, 8), [0xf0, 0xe8, 0xe2, 0xff]);
        assert_eq!(pixel(&light, size, 8, 8), [0xf9, 0xf5, 0xf1, 0xff]);
        assert!(light.chunks_exact(4).all(|px| px[3] == 0xff));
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
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                    .expect("WIC factory");
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("D2D factory");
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
            CoUninitialize();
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
        assert_eq!(interpolation_mode_for_zoom(1.0), D2D1_INTERPOLATION_MODE_LINEAR);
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
        assert_eq!(DeviceLossKind::RecreateTarget.label(), "D2DERR_RECREATE_TARGET");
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
            D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, ID2D1Factory1,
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
            assert!(glass.is_ok(), "glass compositor on WARP failed: {:?}", glass.err());
        }
    }

    /// P1-2 recovery contract at the device level: the renderer can be dropped and rebuilt
    /// on the SAME HWND (DirectComposition allows one target per window, so recovery must
    /// release the dead tree first), and the rebuilt renderer uploads + presents the image
    /// again. Uses a hidden top-level window, never shown.
    #[test]
    fn renderer_can_be_rebuilt_on_the_same_hwnd_and_redraws_the_image() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, WNDCLASSEXW,
            WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
        };
        use windows::core::w;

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
            first.upload_frame(&frame).expect("upload to first renderer");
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
            second.upload_frame(&frame).expect("re-upload after rebuild");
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
            assert!(t.src_w <= 16384 && t.src_h <= 16384, "tile {t:?} exceeds the device limit");
            assert!(t.src_x + t.src_w <= 1080 && t.src_y + t.src_h <= 20000, "tile {t:?} leaves the image");
            assert!(t.src_x <= t.x && t.src_y <= t.y);
            assert!(t.x + t.w <= t.src_x + t.src_w && t.y + t.h <= t.src_y + t.src_h);
        }

        // A 20000×17000 panorama exceeds the limit on both axes → 2×2 grid.
        let plan = plan_tiles(20000, 17000, 16384, TILE_OVERLAP);
        assert_eq!(plan.len(), 4);
        let owned: u64 = plan.iter().map(|t| t.w as u64 * t.h as u64).sum();
        assert_eq!(owned, 20000u64 * 17000);
        for t in &plan {
            assert!(t.src_w <= 16384 && t.src_h <= 16384, "tile {t:?} exceeds the device limit");
            assert!(t.src_x + t.src_w <= 20000 && t.src_y + t.src_h <= 17000);
            assert!(t.w >= 1 && t.h >= 1);
            // Overlap on each side exactly when that side has a neighbour.
            let lead_x = t.x - t.src_x;
            let tail_x = t.src_x + t.src_w - (t.x + t.w);
            let lead_y = t.y - t.src_y;
            let tail_y = t.src_y + t.src_h - (t.y + t.h);
            assert_eq!(lead_x, if t.x > 0 { TILE_OVERLAP } else { 0 }, "tile {t:?}");
            assert_eq!(tail_x, if t.x + t.w < 20000 { TILE_OVERLAP } else { 0 }, "tile {t:?}");
            assert_eq!(lead_y, if t.y > 0 { TILE_OVERLAP } else { 0 }, "tile {t:?}");
            assert_eq!(tail_y, if t.y + t.h < 17000 { TILE_OVERLAP } else { 0 }, "tile {t:?}");
        }
        // No gaps and no double ownership: every pixel belongs to exactly one tile.
        for (i, t) in plan.iter().enumerate() {
            for u in plan.iter().skip(i + 1) {
                let cols = t.x < u.x + u.w && u.x < t.x + t.w;
                let rows = t.y < u.y + u.h && u.y < t.y + t.h;
                assert!(!(cols && rows), "tiles {t:?} and {u:?} own overlapping pixels");
            }
        }

        // Tiny limits: the overlap shrinks so a tile never exceeds the limit.
        let plan = plan_tiles(5, 3, 2, TILE_OVERLAP); // limit 2 → no room for overlap
        assert_eq!(plan.len(), 6);
        assert!(plan.iter().all(|t| t.src_w <= 2 && t.src_h <= 2 && t.w <= 2 && t.h <= 2));
        assert_eq!(plan.iter().map(|t| t.w as u64 * t.h as u64).sum::<u64>(), 15);
        let plan = plan_tiles(4, 4, 1, TILE_OVERLAP);
        assert_eq!(plan.len(), 16);
        assert!(plan.iter().all(|t| t.src_w == 1 && t.src_h == 1 && t.w == 1 && t.h == 1));
        let plan = plan_tiles(5, 1, 3, TILE_OVERLAP); // limit 3 → 1 px overlap each side
        assert_eq!(plan.len(), 5);
        assert!(plan.iter().all(|t| t.src_w <= 3 && t.w == 1 && t.src_h == 1));
        assert_eq!((plan[2].src_x, plan[2].src_w), (1, 3));
        // The real limit is used verbatim: a 16385 px tall frame becomes 2 tiles.
        let plan = plan_tiles(1, 16385, 16384, TILE_OVERLAP);
        assert_eq!(plan.len(), 2);
        assert_eq!((plan[0].y, plan[0].h, plan[0].src_y, plan[0].src_h), (0, 16380, 0, 16382));
        assert_eq!((plan[1].y, plan[1].h, plan[1].src_y, plan[1].src_h), (16380, 5, 16378, 7));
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
                    _ => ((((x ^ y) * 17) % 256) as u8, (250u32.saturating_sub(x * 3)) as u8, 10u8),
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
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
                    BindFlags: if staging { 0 } else { D3D11_BIND_RENDER_TARGET.0 as u32 },
                    CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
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
                let whole =
                    create_image_upload(&rig.ctx, w, h, &pixels, max, TILE_OVERLAP).expect("single upload");
                assert!(whole.bitmap.is_some() && whole.tiles.is_empty());
                let tiled = create_image_upload(&rig.ctx, w, h, &pixels, limit, TILE_OVERLAP)
                    .expect("tiled upload");
                assert!(tiled.bitmap.is_none());
                let plan = plan_tiles(w, h, limit, TILE_OVERLAP);
                assert_eq!(tiled.tiles.len(), plan.len());
                assert!(plan.len() >= 30, "expected a multi-row, multi-column grid, got {}", plan.len());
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
                        .chunks_exact(4)
                        .filter(|p| p[0] != 51 || p[1] != 89 || p[2] != 128)
                        .count();
                    assert!(varied_pixels > 1000, "reference draw covers too little: {varied_pixels}px");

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
                            for xx in worst_at.0.saturating_sub(2)..=(worst_at.0 + 2).min(out_w - 1) {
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
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, WNDCLASSEXW,
            WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
        };
        use windows::core::w;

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

            let mut renderer =
                Renderer::with_backend(hwnd, false, 0.78, 22.0, RenderBackend::Warp)
                    .expect("WARP renderer");
            let max = renderer.max_bitmap_size;
            assert!(max >= 2048, "WARP max bitmap size should be the FL11 limit, got {max}");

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
                .map(|i| if i % 4 == 3 { 255 } else { ((i / 4) * 7 % 251) as u8 })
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
            assert!(renderer.image.bitmap.is_none(), "oversized frame must not use one bitmap");
            assert!(renderer.has_image());
            let expected = plan_tiles(w, tall, max, TILE_OVERLAP);
            assert_eq!(renderer.image.tiles.len(), expected.len());
            assert!(expected.len() >= 2, "a {w}x{tall} frame on a {max} px device needs tiling");
            let mut owned = 0u64;
            for (tile, p) in renderer.image.tiles.iter().zip(&expected) {
                assert!(p.src_w <= max && p.src_h <= max, "tile bitmap {p:?} exceeds the device limit");
                assert_eq!((tile.x, tile.y, tile.w, tile.h), (p.x, p.y, p.w, p.h));
                assert_eq!((tile.src_x, tile.src_y), (p.src_x, p.src_y));
                assert!(tile.x + tile.w <= w && tile.y + tile.h <= tall);
                owned += tile.w as u64 * tile.h as u64;
            }
            assert_eq!(owned, w as u64 * tall as u64, "tiles must own every pixel exactly once");
            assert_eq!(renderer.image_size, (w, tall));
            assert!(!renderer.image_has_alpha);
            // The tiled upload also carries its prefiltered single-bitmap mip for < 100%:
            // 16424 px → one halving → 6 × 8212 px, a single bitmap within the limit.
            let mip = renderer.image.mip.as_ref().expect("tiled upload carries a mip");
            assert_eq!(mip.scale, 2);
            let mip_size = mip.bitmap.GetSize();
            assert_eq!((mip_size.width as u32, mip_size.height as u32), (6, (tall + 1) / 2));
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
            renderer.upload_frame(&small).expect("re-upload small frame");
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
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, WNDCLASSEXW,
            WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
        };
        use windows::core::w;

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

            let mut renderer =
                Renderer::with_backend(hwnd, false, 0.78, 22.0, RenderBackend::Warp)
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
            assert!(!renderer.has_image(), "clear_image must drop the uploaded bitmap");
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
                .map(|i| if i % 4 == 3 { 255 } else { ((i / 4) * 7 % 251) as u8 })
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
        assert_eq!(at(0, 1), 21, "odd row duplicated: avg(20,21,20,21) = 20.5 → 21");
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
}

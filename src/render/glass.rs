//! M1b-4: In-canvas Direct2D GPU frosted-glass compositing.
//!
//! The M1b-1/M1b-2 attempts built the frosted glass from DirectComposition
//! `IDCompositionGaussianBlurEffect` slots that each referenced the canvas swap chain. On
//! Windows 10 26H1 (build 28000) DWM's effect texture cache proved unreliable with several
//! visuals sharing one swap chain: slots replayed stale content from closed processes, a
//! settled window flipped its slots to old pictures by itself, and single slots (nav-prev,
//! earlier the meta pill) intermittently dropped their blur. Those were DWM defects, not
//! something the app could configure away, so M1b-4 drops the compositor effect entirely.
//!
//! Glass is now composited inside the canvas frame itself, before `Present`:
//!
//! 1. The sharp scene (substrate + image + annotations) is drawn into a window-sized
//!    offscreen `ID2D1Bitmap1` (the *backdrop*).
//! 2. The backdrop is copied to the swap-chain backbuffer (`SOURCE_COPY`, alpha included).
//! 3. ONE `CLSID_D2D1GaussianBlur` effect (HARD border, true sigma = slider CSS px × DPI)
//!    runs over the backdrop, and its output is drawn back over the backbuffer once per
//!    glass rect through a layer whose mask is the rect's rounded-rectangle geometry.
//!
//! Inside each rounded rect the backbuffer therefore holds
//! `blur(backdrop) source-over backdrop` — pixel-for-pixel the same compositing DWM used to
//! do when it drew a blur slot over the canvas — and outside it is the untouched sharp
//! scene. Everything happens in one D2D frame on one device: there is no cross-process
//! cache, no stale slot, no slot that can miss its blur, every frame is atomically in sync
//! with the canvas, and the blur no longer depends on `IDCompositionDevice3` (the
//! DirectComposition tree is back to the plain two-visual `canvas → webview` layout).

use std::mem::ManuallyDrop;

use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_HARD, D2D1_COMPOSITE_MODE_SOURCE_OVER,
    D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Effect, ID2D1Factory1,
    ID2D1Geometry, ID2D1Image, ID2D1Layer, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_PROPERTY_TYPE_ENUM,
    D2D1_PROPERTY_TYPE_FLOAT, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

/// Slider range of the "液态磨砂模糊度" setting, in CSS pixels (`ui/index.html` #sl-blur).
pub const SLIDER_MIN_PX: f32 = 8.0;
pub const SLIDER_MAX_PX: f32 = 36.0;
/// Slider value used when a non-finite blur is supplied (the shipped default, 22 px).
pub const DEFAULT_SIGMA_PX: f32 = 22.0;

/// A glass surface in window client coordinates (physical pixels, y down).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct GlassRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Corner radius for all four corners; clamped to half of the shorter side.
    pub radius: f32,
}

/// Rounds a requested rect to device pixels, clamps its corner radius and rejects
/// non-finite / degenerate rects (anything smaller than 1x1 after rounding).
pub fn sanitize_glass_rect(rect: GlassRect) -> Option<GlassRect> {
    let values = [rect.x, rect.y, rect.w, rect.h, rect.radius];
    if !values.iter().all(|v| v.is_finite()) {
        return None;
    }
    let x = rect.x.round();
    let y = rect.y.round();
    let w = rect.w.round();
    let h = rect.h.round();
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let radius = rect.radius.max(0.0).min(w.min(h) * 0.5);
    Some(GlassRect { x, y, w, h, radius })
}

/// Sanitizes a whole rect list, preserving report order. There is no slot pool any more,
/// so every valid surface is kept — no artificial ceiling on how many glass surfaces a
/// frame can show.
pub fn sanitize_glass_rects(rects: &[GlassRect]) -> Vec<GlassRect> {
    rects
        .iter()
        .filter_map(|r| sanitize_glass_rect(*r))
        .collect()
}

/// Scales CSS-pixel glass rects (as reported by the WebView UI) into physical client
/// pixels: `physical = css × dpi_scale`. A non-finite or non-positive DPI factor falls back
/// to 1.0 instead of poisoning every rect. Non-finite rect fields pass through untouched so
/// [`sanitize_glass_rect`] drops them the same way as any other invalid rect.
pub fn scale_glass_rects_css(rects: &[GlassRect], dpi_scale: f32) -> Vec<GlassRect> {
    let s = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    rects
        .iter()
        .map(|r| GlassRect {
            x: r.x * s,
            y: r.y * s,
            w: r.w * s,
            h: r.h * s,
            radius: r.radius * s,
        })
        .collect()
}

fn normalize_blur_px(blur_px: f32) -> f32 {
    if blur_px.is_finite() {
        blur_px.clamp(SLIDER_MIN_PX, SLIDER_MAX_PX)
    } else {
        DEFAULT_SIGMA_PX
    }
}

fn normalize_dpi_scale(dpi_scale: f32) -> f32 {
    if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale.clamp(0.5, 4.0)
    } else {
        1.0
    }
}

/// Converts the UI "liquid glass blur" slider value (CSS px) into the Direct2D gaussian
/// standard deviation (physical px).
///
/// M1b-4: this is the TRUE sigma of the slider value — `sigma_css = blur_px` across the
/// whole 8..=36 px travel, scaled by the window DPI factor because Direct2D works in
/// physical pixels. The M1b-2 workaround that squeezed the slider onto 8..=26 px (the range
/// DWM's effect cache tolerated before dropping a slot) is gone: the in-canvas effect has no
/// such ceiling. Non-finite input falls back to the 22 px default; invalid DPI to 1.0.
pub fn blur_sigma(blur_px: f32, dpi_scale: f32) -> f32 {
    normalize_blur_px(blur_px) * normalize_dpi_scale(dpi_scale)
}

/// Formats an HRESULT error as `0xXXXXXXXX message` for diagnostics.
pub fn err_text(err: &windows::core::Error) -> String {
    format!("0x{:08X} {}", err.code().0 as u32, err.message())
}

/// One glass surface ready to composite: the sanitized rect and the rounded-rectangle
/// geometry used as the layer mask. Rebuilt only when the rect set changes, so a steady
/// layout allocates nothing per frame.
struct GlassMask {
    rect: GlassRect,
    geometry: ID2D1Geometry,
}

/// The in-canvas glass compositor. One instance per renderer:
///
/// * `backdrop` — window-sized premultiplied target the sharp scene is drawn into on every
///   frame that shows glass;
/// * `effect` — the single `CLSID_D2D1GaussianBlur` effect shared by every rect. It is a
///   D2D effect (not a compositor effect), evaluated on our own device context inside the
///   same frame, so it can never show another process's or another frame's texture;
/// * `masks` — rounded-rectangle mask geometries in report order.
pub struct GlassCompositor {
    backdrop: ID2D1Bitmap1,
    size: (u32, u32),
    effect: ID2D1Effect,
    output: ID2D1Image,
    sigma_applied: f32,
    blur_px: f32,
    dpi_scale: f32,
    masks: Vec<GlassMask>,
    rects: Vec<GlassRect>,
}

impl GlassCompositor {
    /// Creates the compositor: backdrop bitmap, gaussian blur effect (HARD border, true
    /// sigma for `blur_px` at `dpi_scale`). Returns a readable error when D2D refuses any
    /// step; the caller then renders the sharp scene without glass (never crashes).
    pub fn try_new(
        ctx: &ID2D1DeviceContext,
        width: u32,
        height: u32,
        blur_px: f32,
        dpi_scale: f32,
    ) -> Result<Self, String> {
        unsafe {
            let (w, h) = (width.max(1), height.max(1));
            let backdrop = create_backdrop(ctx, w, h)?;
            let effect = ctx
                .CreateEffect(&CLSID_D2D1GaussianBlur)
                .map_err(|e| format!("CreateEffect(D2D1GaussianBlur) failed: {}", err_text(&e)))?;
            // HARD border: the blur does not sample beyond the backdrop; samples outside it
            // fade to transparent, which source-over leaves as the sharp canvas underneath —
            // no dark fringe at the window edges (same border mode M1b-1 verified for DComp).
            effect
                .SetValue(
                    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                    D2D1_PROPERTY_TYPE_ENUM,
                    &D2D1_BORDER_MODE_HARD.0.to_ne_bytes(),
                )
                .map_err(|e| format!("GaussianBlur.SetBorderMode failed: {}", err_text(&e)))?;
            let blur_px = normalize_blur_px(blur_px);
            let dpi_scale = normalize_dpi_scale(dpi_scale);
            let sigma = blur_sigma(blur_px, dpi_scale);
            set_sigma(&effect, sigma)?;
            let output = effect
                .GetOutput()
                .map_err(|e| format!("GaussianBlur.GetOutput failed: {}", err_text(&e)))?;
            Ok(Self {
                backdrop,
                size: (w, h),
                effect,
                output,
                sigma_applied: sigma,
                blur_px,
                dpi_scale,
                masks: Vec::new(),
                rects: Vec::new(),
            })
        }
    }

    /// Window-sized offscreen target holding the sharp scene of the current frame.
    pub fn backdrop(&self) -> &ID2D1Bitmap1 {
        &self.backdrop
    }

    #[cfg(test)]
    pub fn backdrop_size(&self) -> (u32, u32) {
        self.size
    }

    /// Recreates the backdrop after the window was resized. The blur effect is kept.
    pub fn resize(
        &mut self,
        ctx: &ID2D1DeviceContext,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let (w, h) = (width.max(1), height.max(1));
        if self.size == (w, h) {
            return Ok(());
        }
        self.backdrop = create_backdrop(ctx, w, h)?;
        self.size = (w, h);
        Ok(())
    }

    /// Updates the blur slider value (CSS px, clamped to 8..=36). Applied to the effect on
    /// the next [`GlassCompositor::composite`].
    pub fn set_blur_px(&mut self, blur_px: f32) {
        self.blur_px = normalize_blur_px(blur_px);
    }

    /// Re-scales the blur when the window moves to a monitor with a different DPI factor.
    pub fn set_dpi_scale(&mut self, dpi_scale: f32) {
        self.dpi_scale = normalize_dpi_scale(dpi_scale);
    }

    /// Current gaussian standard deviation in physical pixels.
    pub fn sigma(&self) -> f32 {
        blur_sigma(self.blur_px, self.dpi_scale)
    }

    /// Sanitized rects currently configured (report order).
    #[cfg(test)]
    pub fn rects(&self) -> &[GlassRect] {
        &self.rects
    }

    /// Replaces the glass surfaces. Rounded-rect mask geometries are rebuilt only when the
    /// sanitized rect list actually changed.
    pub fn set_rects(
        &mut self,
        factory: &ID2D1Factory1,
        rects: &[GlassRect],
    ) -> Result<(), String> {
        let sanitized = sanitize_glass_rects(rects);
        if sanitized == self.rects {
            return Ok(());
        }
        let mut masks = Vec::with_capacity(sanitized.len());
        for r in &sanitized {
            masks.push(GlassMask {
                rect: *r,
                geometry: rounded_rect_geometry(factory, r)?,
            });
        }
        self.masks = masks;
        self.rects = sanitized;
        Ok(())
    }

    /// Composites the blurred backdrop through every glass rect onto the current target.
    ///
    /// Preconditions: the backdrop already holds this frame's sharp scene, and the device
    /// context's current target is the frame buffer the glass is drawn over (with an
    /// identity transform). The single blur effect is re-pointed at the backdrop and
    /// invalidated on every call, because the bitmap object is reused across frames and
    /// D2D cannot see that its pixels changed.
    pub fn composite(&mut self, ctx: &ID2D1DeviceContext) -> Result<(), String> {
        if self.masks.is_empty() {
            return Ok(());
        }
        unsafe {
            self.effect.SetInput(0, &self.backdrop, BOOL::from(true));
            let sigma = self.sigma();
            if (sigma - self.sigma_applied).abs() > 1e-4 {
                set_sigma(&self.effect, sigma)?;
                self.sigma_applied = sigma;
            }
            for mask in &self.masks {
                let r = &mask.rect;
                let mut params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: r.x,
                        top: r.y,
                        right: r.x + r.w,
                        bottom: r.y + r.h,
                    },
                    geometricMask: ManuallyDrop::new(Some(mask.geometry.clone())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                // PushLayer / PopLayer are infallible in the Win32 projection (they return
                // void); D2D reports a failed layer through EndDraw instead.
                ctx.PushLayer(&params, None::<&ID2D1Layer>);
                // D2D1_LAYER_PARAMETERS1 holds its COM members in ManuallyDrop; release the
                // references we put in so the geometry is not leaked once per rect per frame.
                ManuallyDrop::drop(&mut params.geometricMask);
                ManuallyDrop::drop(&mut params.opacityBrush);
                ctx.DrawImage(
                    &self.output,
                    None,
                    None,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
                ctx.PopLayer();
            }
        }
        Ok(())
    }
}

unsafe fn set_sigma(effect: &ID2D1Effect, sigma: f32) -> Result<(), String> {
    effect
        .SetValue(
            D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
            D2D1_PROPERTY_TYPE_FLOAT,
            &sigma.to_ne_bytes(),
        )
        .map_err(|e| format!("GaussianBlur.SetStandardDeviation failed: {}", err_text(&e)))
}

/// Window-sized premultiplied offscreen target for the sharp scene. Created without
/// `CANNOT_DRAW` so it can serve as the blur effect's input while another target is bound.
fn create_backdrop(
    ctx: &ID2D1DeviceContext,
    width: u32,
    height: u32,
) -> Result<ID2D1Bitmap1, String> {
    unsafe {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        ctx.CreateBitmap(
            D2D_SIZE_U {
                width: width.max(1),
                height: height.max(1),
            },
            None,
            0,
            &props,
        )
        .map_err(|e| format!("CreateBitmap(glass backdrop) failed: {}", err_text(&e)))
    }
}

fn rounded_rect_geometry(factory: &ID2D1Factory1, r: &GlassRect) -> Result<ID2D1Geometry, String> {
    unsafe {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: r.x,
                top: r.y,
                right: r.x + r.w,
                bottom: r.y + r.h,
            },
            radiusX: r.radius,
            radiusY: r.radius,
        };
        let geo = factory
            .CreateRoundedRectangleGeometry(&rr)
            .map_err(|e| format!("CreateRoundedRectangleGeometry failed: {}", err_text(&e)))?;
        geo.cast::<ID2D1Geometry>()
            .map_err(|e| format!("cast ID2D1Geometry failed: {}", err_text(&e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32, radius: f32) -> GlassRect {
        GlassRect { x, y, w, h, radius }
    }

    #[test]
    fn sanitize_rounds_to_device_pixels_and_clamps_radius() {
        let r = sanitize_glass_rect(rect(10.4, 20.6, 100.2, 49.7, 999.0)).unwrap();
        assert_eq!((r.x, r.y), (10.0, 21.0));
        assert_eq!((r.w, r.h), (100.0, 50.0));
        // Radius can never exceed half of the shorter side (a pill on a 50px-high dock is 25).
        assert_eq!(r.radius, 25.0);
        let negative = sanitize_glass_rect(rect(0.0, 0.0, 40.0, 40.0, -12.0)).unwrap();
        assert_eq!(negative.radius, 0.0);
    }

    #[test]
    fn sanitize_drops_degenerate_and_non_finite_rects_in_order() {
        let rects = [
            rect(f32::NAN, 0.0, 40.0, 40.0, 8.0),
            rect(0.0, f32::INFINITY, 40.0, 40.0, 8.0),
            rect(0.0, 0.0, 0.4, 40.0, 8.0),  // rounds to 0 wide
            rect(0.0, 0.0, 40.0, -5.0, 8.0), // negative height
            rect(0.0, 0.0, f32::NAN, 40.0, 8.0),
            rect(5.0, 6.0, 30.0, 20.0, 6.0), // the only valid one
            rect(250.0, 10.0, 220.0, 40.0, 20.0),
        ];
        let out = sanitize_glass_rects(&rects);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], rect(5.0, 6.0, 30.0, 20.0, 6.0));
        assert_eq!(out[1], rect(250.0, 10.0, 220.0, 40.0, 20.0));
        assert!(sanitize_glass_rects(&[]).is_empty());
    }

    #[test]
    fn every_valid_surface_is_kept_without_any_slot_cap() {
        // The old DComp design capped a frame at 12 slots; the in-canvas compositor has no
        // pool, so even a pathological list of 40 surfaces is kept in full.
        let many: Vec<GlassRect> = (0..40)
            .map(|i| {
                rect(
                    4.0 + 12.0 * (i % 20) as f32,
                    4.0 + 20.0 * (i / 20) as f32,
                    10.0,
                    10.0,
                    3.0,
                )
            })
            .collect();
        assert_eq!(sanitize_glass_rects(&many).len(), 40);
    }

    #[test]
    fn css_regions_scale_to_physical_pixels_for_each_dpi() {
        // 400x600 layout at 100% DPI: CSS px == physical px.
        let css = [
            rect(12.5, 12.0, 218.25, 36.0, 18.0),  // top meta pill
            rect(96.0, 542.0, 208.0, 44.0, 999.0), // bottom dock (pill radius)
        ];
        let at_100 = scale_glass_rects_css(&css, 1.0);
        assert_eq!(at_100, css.to_vec());

        // 150% DPI: every field, including the radius, scales by 1.5; the pill radius still
        // collapses to half the shorter side once sanitized.
        let at_150 = scale_glass_rects_css(&css, 1.5);
        assert_eq!(at_150[0], rect(18.75, 18.0, 327.375, 54.0, 27.0));
        assert_eq!(at_150[1], rect(144.0, 813.0, 312.0, 66.0, 1498.5));
        let plans = sanitize_glass_rects(&at_150);
        assert_eq!(plans.len(), 2);
        assert_eq!(
            (plans[0].x, plans[0].y, plans[0].w, plans[0].h),
            (19.0, 18.0, 327.0, 54.0)
        );
        assert_eq!(plans[0].radius, 27.0);
        assert_eq!(plans[1].radius, 33.0);

        // 200% DPI doubles the rect.
        let at_200 = scale_glass_rects_css(&[rect(14.0, 10.0, 100.0, 44.0, 22.0)], 2.0);
        assert_eq!(at_200[0], rect(28.0, 20.0, 200.0, 88.0, 44.0));

        // Invalid DPI factors never poison the rects, and invalid rect fields stay invalid.
        assert_eq!(scale_glass_rects_css(&css, f32::NAN), css.to_vec());
        assert_eq!(scale_glass_rects_css(&css, 0.0), css.to_vec());
        let bad = scale_glass_rects_css(&[rect(f32::NAN, 0.0, 40.0, 40.0, 8.0)], 1.5);
        assert!(sanitize_glass_rect(bad[0]).is_none());
        assert!(scale_glass_rects_css(&[], 1.5).is_empty());
    }

    #[test]
    fn blur_sigma_is_true_sigma_with_no_dwm_ceiling() {
        // Slider px == CSS sigma, scaled by DPI to physical pixels.
        assert_eq!(blur_sigma(8.0, 1.0), 8.0);
        assert_eq!(blur_sigma(22.0, 1.0), 22.0);
        assert_eq!(blur_sigma(36.0, 1.0), 36.0);
        assert!((blur_sigma(22.0, 1.5) - 33.0).abs() < 1e-4);
        assert_eq!(blur_sigma(36.0, 2.0), 72.0);
        // The M1b-2 26 px DWM ceiling is gone: the heaviest step really is sigma 36.
        assert!(blur_sigma(36.0, 1.0) > 26.0);
        // Out-of-range / non-finite input clamps to the ends of the slider (NaN -> default).
        assert_eq!(blur_sigma(500.0, 1.0), SLIDER_MAX_PX);
        assert_eq!(blur_sigma(-5.0, 1.0), SLIDER_MIN_PX);
        assert_eq!(blur_sigma(f32::NAN, 1.0), DEFAULT_SIGMA_PX);
        assert_eq!(blur_sigma(22.0, f32::NAN), 22.0);
        assert_eq!(blur_sigma(22.0, 0.0), 22.0); // invalid DPI falls back to 1.0
        assert!((blur_sigma(22.0, 0.2) - 11.0).abs() < 1e-4); // tiny DPI clamped to 0.5
        assert_eq!(blur_sigma(22.0, 100.0), 88.0); // huge DPI clamped to 4.0
    }

    #[test]
    fn blur_sigma_grows_strictly_across_the_whole_slider() {
        let mut prev = 0.0;
        for step in 8..=36 {
            let s = blur_sigma(step as f32, 1.0);
            assert_eq!(s, step as f32);
            assert!(s > prev, "step {step} -> sigma {s} is not above {prev}");
            prev = s;
        }
    }

    // -------------------------------------------------------------------------------------
    // Software Direct2D pixel tests (WARP device context + WIC bitmap targets).
    //
    // These drive the production `GlassCompositor` through the same sequence the renderer
    // uses — sharp scene → backdrop, backdrop → target (SOURCE_COPY), effect composite —
    // and read the pixels back to verify blur strength, registration, rounded masking,
    // edge behaviour and multi-rect alpha accumulation.
    // -------------------------------------------------------------------------------------

    use windows::Win32::Graphics::Direct2D::Common::D2D1_COMPOSITE_MODE_SOURCE_COPY;
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F};
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Device, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    };
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

    struct Rig {
        ctx: ID2D1DeviceContext,
        factory: ID2D1Factory1,
        d3d_ctx: ID3D11DeviceContext,
        d3d: ID3D11Device,
        // Kept alive for the device context; dropped after it (fields drop top-to-bottom).
        _d2d_device: ID2D1Device,
        _dxgi: IDXGIDevice,
    }

    /// A window-sized render target backed by a real D3D11 texture (same B8G8R8A8 UNORM
    /// premultiplied surface type the swap-chain buffer uses) plus a staging texture for
    /// CPU readback. WIC bitmap targets do not receive device-context drawing on WARP.
    struct TestTarget {
        bitmap: ID2D1Bitmap1,
        texture: ID3D11Texture2D,
        staging: ID3D11Texture2D,
    }

    impl Rig {
        /// WARP-backed Direct2D device context. Returns None only when the host has no
        /// D3D11 at all, so the pixel tests skip instead of failing on exotic hosts.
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
                    factory,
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

        /// A WARP-side stand-in for the swap-chain backbuffer + its CPU readback staging.
        fn new_target(&self, w: u32, h: u32) -> TestTarget {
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
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET
                        | windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                };
                let bitmap = self
                    .ctx
                    .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                    .expect("d2d target bitmap");
                TestTarget {
                    bitmap,
                    texture,
                    staging,
                }
            }
        }

        /// Copies the target texture to its staging texture and reads the pixels back as
        /// tightly packed BGRA rows.
        fn read_target(&self, t: &TestTarget, w: u32, h: u32) -> Vec<u8> {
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

        /// An ordinary (non-target) premultiplied bitmap holding the scene pixels.
        fn bitmap(&self, w: u32, h: u32, pixels: &[u8]) -> ID2D1Bitmap1 {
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
                self.ctx
                    .CreateBitmap(
                        D2D_SIZE_U {
                            width: w,
                            height: h,
                        },
                        Some(pixels.as_ptr() as *const _),
                        w * 4,
                        &props,
                    )
                    .expect("scene bitmap")
            }
        }
    }

    /// BGRA pixel at (x, y).
    fn px(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let o = ((y * w + x) * 4) as usize;
        [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
    }

    fn assert_close(actual: [u8; 4], expected: [u8; 4], tol: i32, what: &str) {
        for c in 0..4 {
            assert!(
                (actual[c] as i32 - expected[c] as i32).abs() <= tol,
                "{what}: got {actual:?}, expected ~{expected:?} (tol {tol})"
            );
        }
    }

    /// Signed distance from a pixel centre to the rounded rect: > 0 outside.
    fn rounded_rect_outside_distance(x: f32, y: f32, r: &GlassRect) -> f32 {
        let cx = x.clamp(r.x + r.radius, r.x + r.w - r.radius);
        let cy = y.clamp(r.y + r.radius, r.y + r.h - r.radius);
        let dx = x - cx;
        let dy = y - cy;
        if dx == 0.0 && dy == 0.0 {
            -r.radius
        } else {
            (dx * dx + dy * dy).sqrt() - r.radius
        }
    }

    /// Draws the sharp scene straight onto a target (the no-glass path of the renderer).
    fn draw_scene(
        rig: &Rig,
        target: &ID2D1Bitmap1,
        clear: D2D1_COLOR_F,
        scene: Option<&ID2D1Bitmap1>,
    ) {
        unsafe {
            rig.ctx.SetTarget(target);
            rig.ctx.BeginDraw();
            rig.ctx.SetTransform(&Matrix3x2::identity());
            rig.ctx.Clear(Some(&clear));
            if let Some(scene) = scene {
                rig.ctx.DrawImage(
                    scene,
                    Some(&D2D_POINT_2F { x: 0.0, y: 0.0 }),
                    None,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
            }
            rig.ctx.EndDraw(None, None).expect("sharp EndDraw");
        }
    }

    /// Mirrors `Renderer::render` with glass active: scene → backdrop, backdrop → target
    /// (SOURCE_COPY), then the single-effect blur composite.
    fn draw_glass_frame(
        rig: &Rig,
        comp: &mut GlassCompositor,
        target: &ID2D1Bitmap1,
        clear: D2D1_COLOR_F,
        scene: Option<&ID2D1Bitmap1>,
    ) {
        unsafe {
            let backdrop = comp.backdrop().clone();
            rig.ctx.BeginDraw();
            rig.ctx.SetTarget(&backdrop);
            rig.ctx.SetTransform(&Matrix3x2::identity());
            rig.ctx.Clear(Some(&clear));
            if let Some(scene) = scene {
                rig.ctx.DrawImage(
                    scene,
                    Some(&D2D_POINT_2F { x: 0.0, y: 0.0 }),
                    None,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
            }
            rig.ctx.SetTarget(target);
            rig.ctx.SetTransform(&Matrix3x2::identity());
            rig.ctx.DrawImage(
                &backdrop,
                Some(&D2D_POINT_2F { x: 0.0, y: 0.0 }),
                None,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                D2D1_COMPOSITE_MODE_SOURCE_COPY,
            );
            comp.composite(&rig.ctx).expect("glass composite");
            rig.ctx.EndDraw(None, None).expect("glass EndDraw");
        }
    }

    /// Left half light gray (220), right half dark gray (30), opaque.
    fn split_scene(w: u32, h: u32) -> Vec<u8> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v: u8 = if x < w / 2 { 220 } else { 30 };
                let o = ((y * w + x) * 4) as usize;
                px[o] = v;
                px[o + 1] = v;
                px[o + 2] = v;
                px[o + 3] = 255;
            }
        }
        px
    }

    /// 48px-period vertical stripes (24px warm R=230 / 24px cool R=30), opaque.
    fn wide_stripes(w: u32, h: u32) -> Vec<u8> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let warm = (x / 24) % 2 == 0;
                let o = ((y * w + x) * 4) as usize;
                if warm {
                    px[o] = 30;
                    px[o + 1] = 50;
                    px[o + 2] = 230;
                } else {
                    px[o] = 220;
                    px[o + 1] = 60;
                    px[o + 2] = 30;
                }
                px[o + 3] = 255;
            }
        }
        px
    }

    #[test]
    fn glass_blur_is_registered_rounded_and_leaves_outside_sharp() {
        let Some(rig) = Rig::new() else {
            eprintln!(
                "skip glass_blur_is_registered_rounded_and_leaves_outside_sharp: no WARP D2D"
            );
            return;
        };
        let (w, h) = (200u32, 140u32);
        let scene_bmp = rig.bitmap(w, h, &split_scene(w, h));
        let clear = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let r = rect(20.0, 25.0, 160.0, 90.0, 16.0);

        let mut comp = GlassCompositor::try_new(&rig.ctx, w, h, 8.0, 1.0).expect("compositor");
        comp.set_rects(&rig.factory, &[r]).expect("set_rects");
        assert_eq!(comp.sigma(), 8.0);
        assert_eq!(comp.rects(), &[r]);
        assert_eq!(comp.backdrop_size(), (w, h));

        let sharp_t = rig.new_target(w, h);
        draw_scene(&rig, &sharp_t.bitmap, clear, Some(&scene_bmp));
        let sharp = rig.read_target(&sharp_t, w, h);

        let glass_t = rig.new_target(w, h);
        draw_glass_frame(&rig, &mut comp, &glass_t.bitmap, clear, Some(&scene_bmp));
        let glass = rig.read_target(&glass_t, w, h);

        // 1. Outside the rounded rect (1px margin for the antialiased mask fringe) the frame
        //    is pixel-identical to the sharp reference — SOURCE_COPY is lossless (alpha too).
        let mut outside_checked = 0;
        for y in 0..h {
            for x in 0..w {
                if rounded_rect_outside_distance(x as f32 + 0.5, y as f32 + 0.5, &r) > 1.0 {
                    assert_eq!(
                        px(&glass, w, x, y),
                        px(&sharp, w, x, y),
                        "outside rect pixel ({x},{y}) changed"
                    );
                    outside_checked += 1;
                }
            }
        }
        assert!(
            outside_checked > 5000,
            "only {outside_checked} outside pixels checked"
        );

        // 2. The bounding-box corner is outside the rounded mask: exact sharp value.
        assert_eq!(px(&glass, w, 20, 25), px(&sharp, w, 20, 25));
        assert_eq!(px(&glass, w, 22, 27), px(&sharp, w, 22, 27));
        assert_eq!(px(&glass, w, 20, 25), [220, 220, 220, 255]);

        // 3. Inside the straight part of the top edge the mask is active: the scene boundary
        //    at x=100 is blurred there, so the pixel is a mid gray instead of the sharp 30.
        let top_mid = px(&glass, w, 100, 27)[0];
        assert!(
            top_mid > 70 && top_mid < 190,
            "top edge inside rect should be blurred, got {top_mid}"
        );

        // 4. Registration: on row y=70 the 220/30 transition stays centred at x=100.
        let row = |x: u32| px(&glass, w, x, 70)[0] as f32;
        let light_plateau: f32 = (50..56).map(row).sum::<f32>() / 6.0;
        let dark_plateau: f32 = (144..150).map(row).sum::<f32>() / 6.0;
        assert!(
            (light_plateau - 220.0).abs() < 6.0,
            "light plateau {light_plateau}"
        );
        assert!(
            (dark_plateau - 30.0).abs() < 6.0,
            "dark plateau {dark_plateau}"
        );
        let mid = row(100);
        assert!(
            (mid - 125.0).abs() < 10.0,
            "blur must stay registered: x=100 -> {mid}, expected ~125"
        );

        // 5. The hard edge is gone: the 10–90% transition takes many pixels instead of zero.
        let lo = 30.0 + 0.1 * 190.0;
        let hi = 30.0 + 0.9 * 190.0;
        let blurred_width = (20..180)
            .filter(|&x| {
                let v = row(x);
                v > lo && v < hi
            })
            .count();
        let sharp_width = (20..180)
            .filter(|&x| {
                let v = px(&sharp, w, x, 70)[0] as f32;
                v > lo && v < hi
            })
            .count();
        assert_eq!(sharp_width, 0, "sharp reference snaps in one pixel");
        assert!(
            blurred_width >= 8,
            "blurred transition width {blurred_width} px"
        );
    }

    #[test]
    fn glass_at_window_edge_has_no_dark_fringe() {
        let Some(rig) = Rig::new() else { return };
        let (w, h) = (120u32, 80u32);
        let mut gray = vec![0u8; (w * h * 4) as usize];
        for i in 0..(w * h) as usize {
            gray[i * 4] = 128;
            gray[i * 4 + 1] = 128;
            gray[i * 4 + 2] = 128;
            gray[i * 4 + 3] = 255;
        }
        let scene = rig.bitmap(w, h, &gray);
        let clear = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let r = rect(0.0, 0.0, 60.0, 36.0, 12.0);
        let mut comp = GlassCompositor::try_new(&rig.ctx, w, h, 12.0, 1.0).expect("compositor");
        comp.set_rects(&rig.factory, &[r]).expect("set_rects");
        let target = rig.new_target(w, h);
        draw_glass_frame(&rig, &mut comp, &target.bitmap, clear, Some(&scene));
        let glass = rig.read_target(&target, w, h);

        // Inside the straight edges that touch the window border, the HARD-border blur fades
        // to transparent and source-over leaves the sharp gray underneath: never darker,
        // never black (opaque window → alpha stays 255).
        for (x, y) in [
            (30u32, 0u32),
            (30, 1),
            (30, 2),
            (0, 18),
            (1, 18),
            (2, 18),
            (30, 34),
            (58, 18),
        ] {
            let p = px(&glass, w, x, y);
            assert!(
                (p[0] as i32 - 128).abs() <= 3
                    && (p[1] as i32 - 128).abs() <= 3
                    && (p[2] as i32 - 128).abs() <= 3
                    && p[3] == 255,
                "edge pixel ({x},{y}) must stay neutral gray, got {p:?}"
            );
        }
        // Bounding-box corner of the rounded mask: outside → untouched sharp gray.
        assert_eq!(px(&glass, w, 0, 0), [128, 128, 128, 255]);
        assert_eq!(px(&glass, w, 2, 2), [128, 128, 128, 255]);
    }

    #[test]
    fn slider_sigma_drives_blur_from_8px_to_36px() {
        let Some(rig) = Rig::new() else { return };
        let (w, h) = (480u32, 320u32);
        let scene = rig.bitmap(w, h, &wide_stripes(w, h));
        let clear = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        // Whole-window glass (radius 0 also exercises the square mask path); the 80×60
        // centre patch is >= 130 px away from every edge, so even sigma 36 HARD-border
        // edge fades cannot leak the sharp stripes back into the measurement.
        let r = rect(0.0, 0.0, 480.0, 320.0, 0.0);
        let run = |blur_px: f32| -> f32 {
            let mut comp =
                GlassCompositor::try_new(&rig.ctx, w, h, blur_px, 1.0).expect("compositor");
            assert_eq!(comp.sigma(), blur_px);
            comp.set_rects(&rig.factory, &[r]).expect("set_rects");
            let target = rig.new_target(w, h);
            draw_glass_frame(&rig, &mut comp, &target.bitmap, clear, Some(&scene));
            let out = rig.read_target(&target, w, h);
            let (mut lo, mut hi) = (u8::MAX, 0u8);
            for y in 130..190 {
                for x in 200..280 {
                    let v = px(&out, w, x, y)[2]; // R channel
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            (hi - lo) as f32
        };
        // Sharp reference contrast in the same patch (no glass at all).
        let sharp_t = rig.new_target(w, h);
        draw_scene(&rig, &sharp_t.bitmap, clear, Some(&scene));
        let sharp_out = rig.read_target(&sharp_t, w, h);
        let (mut slo, mut shi) = (u8::MAX, 0u8);
        for y in 130..190 {
            for x in 200..280 {
                let v = px(&sharp_out, w, x, y)[2];
                slo = slo.min(v);
                shi = shi.max(v);
            }
        }
        let sharp_contrast = (shi - slo) as f32;
        assert!(
            sharp_contrast >= 190.0,
            "sharp stripes contrast {sharp_contrast}"
        );

        let c8 = run(8.0);
        let c16 = run(16.0);
        let c26 = run(26.0);
        let c36 = run(36.0);
        assert!(
            c8 < sharp_contrast - 20.0,
            "sigma 8 must already soften: {c8} vs sharp {sharp_contrast}"
        );
        assert!(c8 > 20.0, "sigma 8 keeps some stripe structure: {c8}");
        assert!(c8 > c16 + 8.0, "sigma 8 vs 16: {c8} vs {c16}");
        assert!(c16 > 5.0, "sigma 16 still visible blur: {c16}");
        assert!(c16 > c26 + 5.0, "sigma 16 vs 26: {c16} vs {c26}");
        // sigma 36 is a real 36 px blur now (no 26 px ceiling) and flattens the stripes.
        assert!(
            c36 <= 2.0,
            "sigma 36 should flatten the 48px stripes in the core, got {c36}"
        );
    }

    #[test]
    fn multiple_glass_rects_composite_in_order_and_accumulate_alpha() {
        let Some(rig) = Rig::new() else { return };
        let (w, h) = (320u32, 220u32);
        // Transparent substrate, alpha 0.5, straight colour (0.4, 0.6, 0.8). D2D Clear
        // premultiplies the colour it is given, so the backdrop holds premultiplied
        // (R 0.2, G 0.3, B 0.4, A 0.5) = bytes [B 102, G 77, R 51, A 128].
        let clear = D2D1_COLOR_F {
            r: 0.4,
            g: 0.6,
            b: 0.8,
            a: 0.5,
        };
        let r1 = rect(10.0, 10.0, 180.0, 140.0, 8.0);
        let r2 = rect(110.0, 70.0, 180.0, 130.0, 8.0);
        let mut comp = GlassCompositor::try_new(&rig.ctx, w, h, 8.0, 1.0).expect("compositor");
        comp.set_rects(&rig.factory, &[r1, r2]).expect("set_rects");
        let target = rig.new_target(w, h);
        draw_glass_frame(&rig, &mut comp, &target.bitmap, clear, None);
        let out = rig.read_target(&target, w, h);

        // Outside every rect: the untouched substrate (also proves alpha survives the copy).
        assert_close(px(&out, w, 300, 20), [102, 77, 51, 128], 3, "outside");
        // r1 only: one glass layer over the substrate → alpha 0.5 + 0.5·0.5 = 0.75, premult ×1.5.
        assert_close(px(&out, w, 60, 60), [153, 115, 77, 191], 4, "r1 only");
        // Overlap (r2 drawn over r1, report order): alpha 0.5 + 0.75·0.5 = 0.875, premult ×1.75.
        assert_close(
            px(&out, w, 150, 120),
            [179, 134, 89, 223],
            4,
            "r1+r2 overlap",
        );
        // r2 only: identical to r1 only.
        assert_close(px(&out, w, 250, 165), [153, 115, 77, 191], 4, "r2 only");
        // A corner pixel of r1's bounding box is outside the rounded mask → untouched.
        assert_close(
            px(&out, w, 10, 10),
            [102, 77, 51, 128],
            1,
            "r1 rounded corner outside",
        );
    }

    #[test]
    fn glass_tracks_backdrop_changes_between_frames() {
        let Some(rig) = Rig::new() else { return };
        let (w, h) = (160u32, 120u32);
        let solid = |b: u8, g: u8, r: u8| {
            let mut v = vec![0u8; (w * h * 4) as usize];
            for i in 0..(w * h) as usize {
                v[i * 4] = b;
                v[i * 4 + 1] = g;
                v[i * 4 + 2] = r;
                v[i * 4 + 3] = 255;
            }
            v
        };
        let red = rig.bitmap(w, h, &solid(30, 30, 220));
        let blue = rig.bitmap(w, h, &solid(220, 60, 30));
        let clear = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let r = rect(30.0, 30.0, 100.0, 60.0, 10.0);
        let mut comp = GlassCompositor::try_new(&rig.ctx, w, h, 8.0, 1.0).expect("compositor");
        comp.set_rects(&rig.factory, &[r]).expect("set_rects");
        let target = rig.new_target(w, h);

        // Frame 1: red backdrop.
        draw_glass_frame(&rig, &mut comp, &target.bitmap, clear, Some(&red));
        let f1 = rig.read_target(&target, w, h);
        assert_close(
            px(&f1, w, 80, 60),
            [30, 30, 220, 255],
            3,
            "frame 1 centre (red)",
        );
        assert_close(
            px(&f1, w, 5, 5),
            [30, 30, 220, 255],
            1,
            "frame 1 outside (red)",
        );

        // Frame 2: blue — SAME compositor, same effect, same backdrop bitmap object. The
        // effect must be re-evaluated from the new backdrop pixels, not replay a cached image.
        draw_glass_frame(&rig, &mut comp, &target.bitmap, clear, Some(&blue));
        let f2 = rig.read_target(&target, w, h);
        assert_close(
            px(&f2, w, 80, 60),
            [220, 60, 30, 255],
            3,
            "frame 2 centre must follow the new backdrop (blue)",
        );
        assert_close(
            px(&f2, w, 5, 5),
            [220, 60, 30, 255],
            1,
            "frame 2 outside (blue)",
        );

        // Frame 3: slider moved between frames — sigma updates in place and still tracks.
        comp.set_blur_px(30.0);
        assert_eq!(comp.sigma(), 30.0);
        draw_glass_frame(&rig, &mut comp, &target.bitmap, clear, Some(&red));
        let f3 = rig.read_target(&target, w, h);
        assert_close(
            px(&f3, w, 80, 60),
            [30, 30, 220, 255],
            3,
            "frame 3 centre (red again, sigma 30)",
        );
    }

    #[test]
    fn resize_rebuilds_backdrop_and_keeps_compositing() {
        let Some(rig) = Rig::new() else { return };
        let r = rect(20.0, 20.0, 80.0, 50.0, 10.0);
        let mut comp = GlassCompositor::try_new(&rig.ctx, 120, 90, 8.0, 1.0).expect("compositor");
        comp.set_rects(&rig.factory, &[r]).expect("set_rects");

        // Grow to 180×130: backdrop is recreated at the new size, sigma and rects stay.
        comp.resize(&rig.ctx, 180, 130).expect("resize");
        assert_eq!(comp.backdrop_size(), (180, 130));
        assert_eq!(comp.sigma(), 8.0);
        assert_eq!(comp.rects(), &[r]);

        let (w, h) = (180u32, 130u32);
        // Scene boundary at x=90 falls inside the rect (20..100): it must read blurred there.
        let mut bytes = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let c: u8 = if x < 90 { 200 } else { 40 };
                let o = ((y * w + x) * 4) as usize;
                bytes[o] = c;
                bytes[o + 1] = c;
                bytes[o + 2] = c;
                bytes[o + 3] = 255;
            }
        }
        let scene = rig.bitmap(w, h, &bytes);
        let clear = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let target = rig.new_target(w, h);
        draw_glass_frame(&rig, &mut comp, &target.bitmap, clear, Some(&scene));
        let out = rig.read_target(&target, w, h);
        let mid = px(&out, w, 89, 45)[0];
        assert!(
            mid > 70 && mid < 170,
            "blurred boundary inside the resized rect, got {mid}"
        );
        assert_eq!(px(&out, w, 5, 5)[0], 200, "outside left stays sharp");
        assert_eq!(px(&out, w, 170, 120)[0], 40, "outside right stays sharp");
    }
}

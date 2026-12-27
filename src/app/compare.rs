//! P3-3: dual-image compare geometry (View mode).
//!
//! Two pictures are compared either as a **split-wipe** (one shared image coordinate
//! system, picture A clipped to the left of a draggable divider and picture B to the
//! right) or **side-by-side** (two panes, each picture centred in its own pane, both
//! driven by the same zoom and the same pan delta so they zoom / drag in lockstep).
//!
//! Everything in this module is pure geometry — no Direct2D, no window — so the
//! coordinate systems, clip rects, hit tests and fit zoom are unit tested directly and
//! the renderer / window code only consumes the results.

use windows::Foundation::Numerics::Matrix3x2;

use crate::editor::document::RectF;

/// How the two pictures are laid out on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareMode {
    /// Split-wipe: A left of the divider, B right of it, same coordinate system.
    Split,
    /// Side-by-side: left pane A, right pane B, shared zoom / pan.
    SideBySide,
}

impl CompareMode {
    pub fn as_str(self) -> &'static str {
        match self {
            CompareMode::Split => "split",
            CompareMode::SideBySide => "side",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "side" | "side_by_side" | "sidebyside" => CompareMode::SideBySide,
            _ => CompareMode::Split,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CompareMode::Split => "卷帘对比",
            CompareMode::SideBySide => "并排对比",
        }
    }
}

/// What the renderer needs to paint the compare scene (stored on the renderer so every
/// frame — including device-loss rebuilds — draws the same layout).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompareSpec {
    pub mode: CompareMode,
    /// Divider position as a fraction of the viewport width (split-wipe only).
    pub split: f32,
}

impl Default for CompareSpec {
    fn default() -> Self {
        Self {
            mode: CompareMode::Split,
            split: SPLIT_DEFAULT,
        }
    }
}

/// The divider can be dragged almost to either edge, but never fully out of reach.
pub const SPLIT_MIN: f32 = 0.04;
pub const SPLIT_MAX: f32 = 0.96;
/// Where the divider sits when a compare session starts.
pub const SPLIT_DEFAULT: f32 = 0.5;
/// Pointer distance (device px) around the divider that grabs the handle.
pub const SPLIT_HANDLE_HIT_RADIUS: f32 = 24.0;
/// Drawn radius (device px) of the round divider handle.
pub const SPLIT_HANDLE_DRAW_RADIUS: f32 = 18.0;
/// Width (device px) of the empty strip between the two side-by-side panes.
pub const SIDE_BY_SIDE_GUTTER: f32 = 16.0;
/// App-wide zoom limits (mirrors `zoom_by` / `compute_fit_zoom`).
pub const COMPARE_ZOOM_MIN: f32 = 0.05;
pub const COMPARE_ZOOM_MAX: f32 = 16.0;

/// Clamps a divider fraction into the reachable range; non-finite values fall back to 50%.
pub fn clamp_split(fraction: f32) -> f32 {
    if fraction.is_finite() {
        fraction.clamp(SPLIT_MIN, SPLIT_MAX)
    } else {
        SPLIT_DEFAULT
    }
}

/// The divider's x in device pixels: the integer pixel boundary between the left (A) and
/// right (B) clips. Always inside `1..=width-1` so both sides keep at least one pixel.
pub fn split_divider_x(viewport_w: f32, split: f32) -> f32 {
    let w = viewport_w.max(2.0);
    (clamp_split(split) * w).round().clamp(1.0, w - 1.0)
}

/// Pointer x (device px) → divider fraction (clamped to the reachable range).
pub fn split_from_pointer_x(pointer_x: f32, viewport_w: f32) -> f32 {
    let w = viewport_w.max(2.0);
    if !pointer_x.is_finite() {
        return SPLIT_DEFAULT;
    }
    clamp_split(pointer_x / w)
}

/// True when a pointer at `pointer_x` grabs the divider handle (a band of `radius`
/// device px on both sides of the divider).
pub fn split_hit(pointer_x: f32, viewport_w: f32, split: f32, radius: f32) -> bool {
    (pointer_x - split_divider_x(viewport_w, split)).abs() <= radius.max(0.0)
}

/// The two hard clip rectangles of the split-wipe in device pixels: the left rect shows
/// picture A, the right rect shows picture B. They share the divider edge exactly (no gap,
/// no overlap), so the same image pixel lands on the same screen pixel on either side.
pub fn split_clip_rects(viewport_w: f32, viewport_h: f32, split: f32) -> (RectF, RectF) {
    let w = viewport_w.max(2.0);
    let h = viewport_h.max(1.0);
    let dx = split_divider_x(w, split);
    (
        RectF {
            x: 0.0,
            y: 0.0,
            w: dx,
            h,
        },
        RectF {
            x: dx,
            y: 0.0,
            w: (w - dx).max(0.0),
            h,
        },
    )
}

/// The two panes of the side-by-side layout: equal width, symmetric, separated by a
/// `gutter`-wide strip in the middle. A degenerate viewport never produces a negative or
/// zero-width pane.
pub fn side_by_side_panes(viewport_w: f32, viewport_h: f32, gutter: f32) -> (RectF, RectF) {
    let w = viewport_w.max(2.0);
    let h = viewport_h.max(1.0);
    let g = if gutter.is_finite() {
        gutter.clamp(0.0, (w - 2.0).max(0.0))
    } else {
        0.0
    };
    let pane_w = ((w - g) * 0.5).max(1.0);
    (
        RectF {
            x: 0.0,
            y: 0.0,
            w: pane_w,
            h,
        },
        RectF {
            x: w - pane_w,
            y: 0.0,
            w: pane_w,
            h,
        },
    )
}

/// Union image-space extent of both pictures: in the shared split-wipe coordinate system
/// both frames start at (0, 0), so the larger width / height defines the centred bounds.
pub fn compare_bounds(size_a: (u32, u32), size_b: (u32, u32)) -> (f32, f32) {
    (
        size_a.0.max(size_b.0).max(1) as f32,
        size_a.1.max(size_b.1).max(1) as f32,
    )
}

/// Fit zoom for the compare layout (never upscales past 1:1, clamped to 5%..1600%):
/// * split-wipe — the union bounds of both pictures fit the whole viewport;
/// * side-by-side — both pictures fit their own (half-width) pane at the same scale.
pub fn compare_fit_zoom(
    mode: CompareMode,
    viewport_w: f32,
    viewport_h: f32,
    size_a: (u32, u32),
    size_b: (u32, u32),
) -> f32 {
    let vw = viewport_w.max(1.0);
    let vh = viewport_h.max(1.0);
    let (bw, bh) = compare_bounds(size_a, size_b);
    let raw = match mode {
        CompareMode::Split => (vw / bw).min(vh / bh),
        CompareMode::SideBySide => {
            let (left, _) = side_by_side_panes(vw, vh, SIDE_BY_SIDE_GUTTER);
            (left.w / bw).min(left.h / bh)
        }
    };
    raw.min(1.0).clamp(COMPARE_ZOOM_MIN, COMPARE_ZOOM_MAX)
}

/// Image→screen matrix of one picture in the split-wipe: the picture's own centre lands on
/// the shared viewport centre `(viewport_w/2 + pan_x, viewport_h/2 + pan_y)` at the shared
/// zoom. Both pictures get the same zoom and the same pan, so for two pictures of equal
/// size the matrices are identical — image pixel `(x, y)` of A and of B map to the very
/// same screen point and the divider is a true wipe (the pixel under the handle on the
/// left of A is the same pixel coordinate under it on the right of B).
///
/// P3-4 fix: for pictures of different sizes each picture is centred on its own, instead
/// of both sharing a union-bounds origin. A small picture B then stays visible right of
/// the 50% divider (it used to sit entirely in the left half and be clipped away), while
/// equal-size pairs stay mathematically identical to the old shared matrix.
pub fn split_matrix_for(
    viewport_w: f32,
    viewport_h: f32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    size: (u32, u32),
) -> Matrix3x2 {
    let cx = size.0.max(1) as f32 * 0.5;
    let cy = size.1.max(1) as f32 * 0.5;
    Matrix3x2 {
        M11: zoom,
        M12: 0.0,
        M21: 0.0,
        M22: zoom,
        M31: viewport_w * 0.5 + pan_x - cx * zoom,
        M32: viewport_h * 0.5 + pan_y - cy * zoom,
    }
}

/// Image→screen matrix for one side-by-side pane: the picture is centred in its own pane
/// at the shared zoom and shifted by the shared pan. Both panes receive the same `zoom`,
/// `pan_x`, `pan_y`, so a zoom step or a drag moves both pictures by the same amount.
pub fn pane_matrix(pane: &RectF, size: (u32, u32), zoom: f32, pan_x: f32, pan_y: f32) -> Matrix3x2 {
    let cx = size.0.max(1) as f32 * 0.5;
    let cy = size.1.max(1) as f32 * 0.5;
    Matrix3x2 {
        M11: zoom,
        M12: 0.0,
        M21: 0.0,
        M22: zoom,
        M31: pane.x + pane.w * 0.5 + pan_x - cx * zoom,
        M32: pane.y + pane.h * 0.5 + pan_y - cy * zoom,
    }
}

/// The screen point a zoom step is anchored around (`zoom_by` replaces the viewport
/// centre with this): split-wipe → viewport centre; side-by-side → centre of the pane
/// under the cursor, so the pixel under the wheel stays put in that pane.
pub fn zoom_center(
    viewport_w: f32,
    viewport_h: f32,
    mode: CompareMode,
    pointer_x: f32,
) -> (f32, f32) {
    match mode {
        CompareMode::Split => (viewport_w * 0.5, viewport_h * 0.5),
        CompareMode::SideBySide => {
            let (left, right) = side_by_side_panes(viewport_w, viewport_h, SIDE_BY_SIDE_GUTTER);
            let pane = if pointer_x < viewport_w * 0.5 {
                left
            } else {
                right
            };
            (pane.x + pane.w * 0.5, pane.y + pane.h * 0.5)
        }
    }
}

/// Folder index of the "next" picture for 与下一张对比: steps one forward and wraps around
/// at the end. `None` when there is no other picture (fewer than two files, or an index
/// outside the folder).
pub fn next_compare_index(current_index: usize, folder_len: usize) -> Option<usize> {
    if folder_len < 2 || current_index >= folder_len {
        return None;
    }
    Some((current_index + 1) % folder_len)
}

/// After swapping A and B: which folder index the new A (old B) has, if B came from the
/// same folder listing. Pure helper for the window's swap bookkeeping.
pub fn index_after_swap(
    files: &[std::path::PathBuf],
    new_a: Option<&std::path::Path>,
) -> Option<usize> {
    let new_a = new_a?;
    files.iter().position(|p| p == new_a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-4
    }

    #[test]
    fn split_fraction_clamps_and_survives_bad_values() {
        assert_eq!(clamp_split(0.5), 0.5);
        assert_eq!(clamp_split(0.0), SPLIT_MIN);
        assert_eq!(clamp_split(1.0), SPLIT_MAX);
        assert_eq!(clamp_split(-3.0), SPLIT_MIN);
        assert_eq!(clamp_split(9.0), SPLIT_MAX);
        assert_eq!(clamp_split(f32::NAN), SPLIT_DEFAULT);
        assert_eq!(clamp_split(f32::INFINITY), SPLIT_DEFAULT);
        // Pointer → fraction → pointer round-trips inside the reachable band.
        for x in [40.0f32, 100.0, 200.0, 300.0, 360.0] {
            let f = split_from_pointer_x(x, 400.0);
            assert!(close(f * 400.0, x), "x={x} f={f}");
        }
        // Beyond the edges the fraction saturates.
        assert_eq!(split_from_pointer_x(-50.0, 400.0), SPLIT_MIN);
        assert_eq!(split_from_pointer_x(500.0, 400.0), SPLIT_MAX);
        assert_eq!(split_from_pointer_x(f32::NAN, 400.0), SPLIT_DEFAULT);
    }

    #[test]
    fn split_divider_sits_on_an_integer_pixel_boundary_inside_the_viewport() {
        assert_eq!(split_divider_x(400.0, 0.5), 200.0);
        assert_eq!(split_divider_x(400.0, 0.25), 100.0);
        assert_eq!(split_divider_x(401.0, 0.5), 201.0); // 200.5 rounds to 201
                                                        // Even at the extreme fractions the divider keeps ≥1px on both sides.
        assert_eq!(split_divider_x(400.0, 0.0), 16.0);
        assert_eq!(split_divider_x(400.0, 1.0), 384.0);
        assert_eq!(split_divider_x(2.0, 0.04), 1.0);
        assert_eq!(split_divider_x(2.0, 0.96), 1.0);
        assert_eq!(split_divider_x(0.0, 0.5), 1.0);
        // Divider is always an integer device pixel column.
        for w in [64.0f32, 400.0, 900.0, 1920.0, 2561.0] {
            for s in [0.04f32, 0.1, 0.33, 0.5, 0.77, 0.96] {
                let dx = split_divider_x(w, s);
                assert_eq!(dx, dx.round());
                assert!(dx >= 1.0 && dx <= w.max(2.0) - 1.0);
            }
        }
    }

    #[test]
    fn split_hit_test_grabs_only_a_band_around_the_divider() {
        // 400px viewport, divider at 200, 24px grab radius.
        assert!(split_hit(200.0, 400.0, 0.5, SPLIT_HANDLE_HIT_RADIUS));
        assert!(split_hit(224.0, 400.0, 0.5, SPLIT_HANDLE_HIT_RADIUS));
        assert!(split_hit(176.0, 400.0, 0.5, SPLIT_HANDLE_HIT_RADIUS));
        assert!(!split_hit(225.0, 400.0, 0.5, SPLIT_HANDLE_HIT_RADIUS));
        assert!(!split_hit(175.0, 400.0, 0.5, SPLIT_HANDLE_HIT_RADIUS));
        // The band follows the divider after a drag.
        assert!(split_hit(100.0, 400.0, 0.25, SPLIT_HANDLE_HIT_RADIUS));
        assert!(!split_hit(200.0, 400.0, 0.25, SPLIT_HANDLE_HIT_RADIUS));
        // A zero radius only hits the exact divider column.
        assert!(split_hit(200.0, 400.0, 0.5, 0.0));
        assert!(!split_hit(201.0, 400.0, 0.5, 0.0));
    }

    #[test]
    fn split_clip_rects_butt_together_at_the_divider_without_gap_or_overlap() {
        let (left, right) = split_clip_rects(400.0, 600.0, 0.5);
        assert_eq!(
            left,
            RectF {
                x: 0.0,
                y: 0.0,
                w: 200.0,
                h: 600.0
            }
        );
        assert_eq!(
            right,
            RectF {
                x: 200.0,
                y: 0.0,
                w: 200.0,
                h: 600.0
            }
        );
        // Shared edge: left.right() == right.x, widths sum to the viewport, full height.
        assert_eq!(left.right(), right.x);
        assert_eq!(left.w + right.w, 400.0);
        assert_eq!(left.h, 600.0);
        assert_eq!(right.h, 600.0);
        // Off-centre divider.
        let (l, r) = split_clip_rects(400.0, 600.0, 0.25);
        assert_eq!(l.w, 100.0);
        assert_eq!(r.x, 100.0);
        assert_eq!(r.w, 300.0);
        // Sweep: for any fraction both sides stay inside the viewport and tile it exactly.
        for s in [0.0f32, 0.04, 0.3, 0.5, 0.71, 0.96, 1.0] {
            let (l, r) = split_clip_rects(913.0, 517.0, s);
            assert_eq!(l.x, 0.0);
            assert_eq!(l.right(), r.x);
            assert!(close(l.right() + r.w, 913.0));
            assert!(l.w >= 1.0 && r.w >= 1.0);
        }
    }

    #[test]
    fn side_by_side_panes_are_symmetric_and_leave_the_gutter_between_them() {
        let (left, right) = side_by_side_panes(900.0, 700.0, SIDE_BY_SIDE_GUTTER);
        assert_eq!(
            left,
            RectF {
                x: 0.0,
                y: 0.0,
                w: 442.0,
                h: 700.0
            }
        );
        assert_eq!(
            right,
            RectF {
                x: 458.0,
                y: 0.0,
                w: 442.0,
                h: 700.0
            }
        );
        // Equal width, same height, symmetric about the viewport centre, gutter between.
        assert_eq!(left.w, right.w);
        assert_eq!(left.h, right.h);
        assert!(close(left.w + right.w + SIDE_BY_SIDE_GUTTER, 900.0));
        assert!(close(right.x - left.right(), SIDE_BY_SIDE_GUTTER));
        assert!(close(left.w * 0.5 + right.x + right.w * 0.5, 900.0));
        // 400px window: panes 192px each, 16px gutter — still two usable panes.
        let (l4, r4) = side_by_side_panes(400.0, 600.0, SIDE_BY_SIDE_GUTTER);
        assert_eq!(l4.w, 192.0);
        assert_eq!(r4.x, 208.0);
        assert_eq!(r4.w, 192.0);
        // Degenerate viewports never panic or produce non-positive panes.
        for w in [0.0f32, 1.0, 2.0, 10.0] {
            let (l, r) = side_by_side_panes(w, 1.0, SIDE_BY_SIDE_GUTTER);
            assert!(l.w >= 1.0 && r.w >= 1.0);
            assert!(r.x >= l.right());
        }
        // An over-wide gutter is clamped so the panes keep at least one pixel each.
        let (l, r) = side_by_side_panes(20.0, 10.0, 500.0);
        assert!(l.w >= 1.0 && r.w >= 1.0);
        assert!(r.x >= l.right());
    }

    #[test]
    fn compare_fit_zoom_fits_split_bounds_or_half_width_panes_without_upscaling() {
        // 800x600 pair in an 800x600 viewport: split fits at 1:1 (capped), side-by-side at 0.24.
        assert_eq!(
            compare_fit_zoom(CompareMode::Split, 800.0, 600.0, (800, 600), (800, 600)),
            1.0
        );
        let side = compare_fit_zoom(
            CompareMode::SideBySide,
            800.0,
            600.0,
            (800, 600),
            (800, 600),
        );
        assert!(close(side, 392.0 / 800.0), "side={side}");
        // A 1600x1200 pair in an 800x600 viewport: split halves it to 0.5.
        assert_eq!(
            compare_fit_zoom(CompareMode::Split, 800.0, 600.0, (1600, 1200), (1600, 1200)),
            0.5
        );
        // Different sizes: the larger extent (union bounds) decides — 1200x600 vs 400x300 → 800/1200.
        let z = compare_fit_zoom(CompareMode::Split, 800.0, 600.0, (400, 300), (1200, 600));
        assert!(close(z, 800.0 / 1200.0), "z={z}");
        // Tiny pictures are never upscaled past 100% (same rule as the single-image fit).
        assert_eq!(
            compare_fit_zoom(CompareMode::Split, 1920.0, 1080.0, (32, 32), (32, 32)),
            1.0
        );
        assert_eq!(
            compare_fit_zoom(CompareMode::SideBySide, 1920.0, 1080.0, (32, 32), (32, 32)),
            1.0
        );
        // Side-by-side is always ≤ split for the same pair (each picture gets half the width).
        for (wa, ha, wb, hb) in [
            (800u32, 600u32, 800u32, 600u32),
            (1600, 900, 1200, 1600),
            (100, 2000, 3000, 100),
        ] {
            let split = compare_fit_zoom(CompareMode::Split, 900.0, 700.0, (wa, ha), (wb, hb));
            let side = compare_fit_zoom(CompareMode::SideBySide, 900.0, 700.0, (wa, ha), (wb, hb));
            assert!(side <= split + 1e-6);
            assert!(split <= 1.0 && side >= COMPARE_ZOOM_MIN);
        }
        // Absurdly large images clamp to the 5% minimum zoom instead of collapsing to zero.
        assert_eq!(
            compare_fit_zoom(
                CompareMode::Split,
                400.0,
                600.0,
                (100_000, 100_000),
                (100_000, 100_000)
            ),
            0.05
        );
    }

    #[test]
    fn split_matrix_for_centres_each_picture_on_the_shared_viewport_centre() {
        // 400x600 viewport, two 800x600 pictures, zoom 0.5: equal sizes → identical matrices.
        let a = split_matrix_for(400.0, 600.0, 0.5, 0.0, 0.0, (800, 600));
        let b = split_matrix_for(400.0, 600.0, 0.5, 0.0, 0.0, (800, 600));
        assert_eq!(a, b, "same-size pair shares one coordinate system");
        assert_eq!((a.M11, a.M22, a.M12, a.M21), (0.5, 0.5, 0.0, 0.0));
        // Image centre (400, 300) → viewport centre (200, 300).
        let sx = 400.0 * a.M11 + 300.0 * a.M21 + a.M31;
        let sy = 400.0 * a.M12 + 300.0 * a.M22 + a.M32;
        assert!(close(sx, 200.0) && close(sy, 300.0));
        // Image origin → (200 - 400*0.5, 300 - 300*0.5) = (0, 150).
        assert!(close(a.M31, 0.0) && close(a.M32, 150.0));
        // Same matrix for A and B: screen x of image column 199.5 vs 200.5 differs by exactly
        // one image pixel × zoom, so the wipe is continuous across the divider at x = 200.
        let screen = |ix: f32| ix * a.M11 + a.M31;
        assert!(close(screen(200.0) - screen(199.0), 0.5));
        let dx = split_divider_x(400.0, 0.5);
        assert!(close(dx, 200.0));
        // Left of the divider is image x < 400, right of it image x > 400 (both pictures).
        let inv = |sx: f32| (sx - a.M31) / a.M11;
        assert!(close(inv(dx - 0.5), 399.0));
        assert!(close(inv(dx + 0.5), 401.0));
        // Pan shifts the shared system by exactly the pan delta.
        let p = split_matrix_for(400.0, 600.0, 0.5, 30.0, -20.0, (800, 600));
        assert!(close(p.M31 - a.M31, 30.0) && close(p.M32 - a.M32, -20.0));
    }

    /// P3-4 fix: a split-wipe between pictures of different sizes centres each picture on
    /// the viewport centre, so a picture B narrower than half of A is still visible to the
    /// right of the default 50% divider (before the fix it was clipped away completely).
    #[test]
    fn split_matrix_for_keeps_a_small_picture_b_visible_right_of_the_divider() {
        // 400x600 viewport, A 640x480, B 240x180, fit zoom from the union bounds (640x480):
        // zoom = min(400/640, 600/480) = 0.625.
        let (vw, vh) = (400.0f32, 600.0f32);
        let size_a = (640u32, 480u32);
        let size_b = (240u32, 180u32);
        let zoom = compare_fit_zoom(CompareMode::Split, vw, vh, size_a, size_b);
        assert!(close(zoom, 0.625), "zoom={zoom}");
        let ma = split_matrix_for(vw, vh, zoom, 0.0, 0.0, size_a);
        let mb = split_matrix_for(vw, vh, zoom, 0.0, 0.0, size_b);
        // Both picture centres land on the viewport centre (200, 300).
        assert!(close(320.0 * ma.M11 + ma.M31, 200.0) && close(240.0 * ma.M22 + ma.M32, 300.0));
        assert!(close(120.0 * mb.M11 + mb.M31, 200.0) && close(90.0 * mb.M22 + mb.M32, 300.0));
        // B spans screen x = 200 ± 120*0.625 = [125, 275] → pixels just right of the
        // divider (x = 200) belong to B: inverse maps them into B's own image columns.
        let (_, right) = split_clip_rects(vw, vh, 0.5);
        assert!(close(right.x, 200.0));
        let inv_b = |sx: f32| (sx - mb.M31) / mb.M11;
        let bx = inv_b(right.x + 0.5);
        assert!(
            bx > 0.0 && bx < size_b.0 as f32,
            "right of the divider shows B, got B x={bx}"
        );
        // …and B is not clipped at the viewport's right edge either: 275 < 400.
        let b_right = size_b.0 as f32 * mb.M11 + mb.M31;
        assert!(
            b_right > right.x && b_right <= vw,
            "B visible width right of divider = {b_right}"
        );
        // A still spans the whole viewport width: 640*0.625 = 400 → [0, 400].
        assert!(close(ma.M31, 0.0) && close(size_a.0 as f32 * ma.M11 + ma.M31, 400.0));
        // Pan moves both by the same screen delta.
        let mb_pan = split_matrix_for(vw, vh, zoom, 25.0, -40.0, size_b);
        assert!(close(mb_pan.M31 - mb.M31, 25.0) && close(mb_pan.M32 - mb.M32, -40.0));
    }

    #[test]
    fn pane_matrix_centres_each_picture_in_its_pane_with_shared_zoom_and_pan() {
        let (left, right) = side_by_side_panes(900.0, 700.0, SIDE_BY_SIDE_GUTTER);
        let a = pane_matrix(&left, (800, 600), 0.5, 0.0, 0.0);
        let b = pane_matrix(&right, (800, 600), 0.5, 0.0, 0.0);
        // Same zoom in both panes.
        assert_eq!((a.M11, a.M22), (b.M11, b.M22));
        // Picture centre lands on each pane's centre: left (221, 350), right (679, 350).
        let cx_a = 400.0 * a.M11 + a.M31;
        let cy_a = 300.0 * a.M22 + a.M32;
        assert!(close(cx_a, left.x + left.w * 0.5) && close(cy_a, 350.0));
        let cx_b = 400.0 * b.M11 + b.M31;
        assert!(close(cx_b, right.x + right.w * 0.5));
        // A pan shifts both panes by the same screen delta (synchronised drag).
        let a2 = pane_matrix(&left, (800, 600), 0.5, 25.0, -40.0);
        let b2 = pane_matrix(&right, (800, 600), 0.5, 25.0, -40.0);
        assert!(close(a2.M31 - a.M31, 25.0) && close(b2.M31 - b.M31, 25.0));
        assert!(close(a2.M32 - a.M32, -40.0) && close(b2.M32 - b.M32, -40.0));
        // Different picture sizes keep their own centre in their own pane.
        let small = pane_matrix(&right, (200, 100), 0.5, 0.0, 0.0);
        let scx = 100.0 * small.M11 + small.M31;
        let scy = 50.0 * small.M22 + small.M32;
        assert!(close(scx, right.x + right.w * 0.5) && close(scy, 350.0));
    }

    #[test]
    fn zoom_center_uses_the_pane_under_the_cursor_for_side_by_side() {
        // Split-wipe zooms around the viewport centre (the shared system's centre).
        assert_eq!(
            zoom_center(900.0, 700.0, CompareMode::Split, 10.0),
            (450.0, 350.0)
        );
        assert_eq!(
            zoom_center(900.0, 700.0, CompareMode::Split, 890.0),
            (450.0, 350.0)
        );
        // Side-by-side: cursor in the left pane → left pane centre; right → right pane centre.
        let (left, right) = side_by_side_panes(900.0, 700.0, SIDE_BY_SIDE_GUTTER);
        assert_eq!(
            zoom_center(900.0, 700.0, CompareMode::SideBySide, 100.0),
            (left.x + left.w * 0.5, 350.0)
        );
        assert_eq!(
            zoom_center(900.0, 700.0, CompareMode::SideBySide, 800.0),
            (right.x + right.w * 0.5, 350.0)
        );
        // Exactly on the centre line counts as the right pane; both centres share the y.
        let (cx, cy) = zoom_center(900.0, 700.0, CompareMode::SideBySide, 450.0);
        assert!(close(cx, right.x + right.w * 0.5) && close(cy, 350.0));
    }

    #[test]
    fn next_compare_index_wraps_and_refuses_single_picture_folders() {
        assert_eq!(next_compare_index(0, 3), Some(1));
        assert_eq!(next_compare_index(1, 3), Some(2));
        // Last picture wraps around to the first.
        assert_eq!(next_compare_index(2, 3), Some(0));
        assert_eq!(next_compare_index(0, 2), Some(1));
        assert_eq!(next_compare_index(1, 2), Some(0));
        // Nothing to compare with: empty folder, one picture, or an index outside the list.
        assert_eq!(next_compare_index(0, 0), None);
        assert_eq!(next_compare_index(0, 1), None);
        assert_eq!(next_compare_index(5, 3), None);
    }

    #[test]
    fn swap_index_and_mode_strings_round_trip() {
        use std::path::PathBuf;
        let files: Vec<PathBuf> = vec![
            PathBuf::from("a.png"),
            PathBuf::from("b.png"),
            PathBuf::from("c.png"),
        ];
        assert_eq!(
            index_after_swap(&files, Some(std::path::Path::new("b.png"))),
            Some(1)
        );
        assert_eq!(
            index_after_swap(&files, Some(std::path::Path::new("zzz.png"))),
            None
        );
        assert_eq!(index_after_swap(&files, None), None);
        assert_eq!(CompareMode::from_str("split"), CompareMode::Split);
        assert_eq!(CompareMode::from_str("side"), CompareMode::SideBySide);
        assert_eq!(
            CompareMode::from_str("side_by_side"),
            CompareMode::SideBySide
        );
        assert_eq!(CompareMode::from_str("weird"), CompareMode::Split);
        assert_eq!(CompareMode::Split.as_str(), "split");
        assert_eq!(CompareMode::SideBySide.as_str(), "side");
    }
}

//! P3-1: canvas colour eyedropper — the pure pixel math behind the View-mode picker.
//!
//! The picker reads the **original** decoded frame (`DecodedFrame::pixels_pbgra`, the
//! premultiplied BGRA buffer the decoder produced), never the zoomed/resampled canvas, so
//! the reported colour is the exact source pixel under the cursor at any zoom, rotation or
//! flip. Everything here is pure so the un-premultiplication, the `#RRGGBB` / `RGBA(...)`
//! formatting, the bounds check and the 7×7 magnifier patch are unit tested without a
//! window.

use crate::decode::DecodedFrame;

/// Number of pixels per side of the HUD magnifier patch (odd, so the sampled pixel is the
/// centre cell).
pub const MAGNIFIER_SIDE: u32 = 7;
/// Half-extent of the magnifier patch around the sampled pixel.
pub const MAGNIFIER_HALF: i32 = (MAGNIFIER_SIDE as i32 - 1) / 2;

/// A straight (non-premultiplied) RGBA colour read from one source pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StraightRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl StraightRgba {
    /// `#RRGGBB` — the exact text the eyedropper copies on click (uppercase, as the rest of
    /// the UI formats colours).
    pub fn hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// `RGBA(r, g, b, a)` — shown next to the hex so the alpha channel is visible too.
    pub fn rgba_text(&self) -> String {
        format!("RGBA({}, {}, {}, {})", self.r, self.g, self.b, self.a)
    }
}

/// P3-1: un-premultiplies one premultiplied BGRA pixel (`pixels_pbgra` layout: B, G, R, A).
///
/// The decoders store `round(c * a / 255)` (see `decode::rgba_to_pbgra`), so the inverse is
/// `round(p * 255 / a)`, clamped to 255. A fully transparent pixel carries no colour and
/// yields `(0, 0, 0, 0)`; an opaque pixel is returned unchanged.
pub fn unpremultiply_pbgra(px: [u8; 4]) -> StraightRgba {
    let a = px[3] as u32;
    if a == 0 {
        return StraightRgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
    }
    let inv = |p: u8| -> u8 { (((p as u32 * 255) + (a / 2)) / a).min(255) as u8 };
    StraightRgba {
        r: inv(px[2]),
        g: inv(px[1]),
        b: inv(px[0]),
        a: px[3],
    }
}

/// P3-1: samples the original source pixel under an image-space point. `floor` maps a point
/// inside pixel `(i, j)` to that pixel (the top-left corner belongs to the pixel, the
/// bottom/right edge does not); points outside `[0, width) × [0, height)` — or non-finite
/// ones — return `None`.
pub fn sample_frame(
    frame: &DecodedFrame,
    img_x: f32,
    img_y: f32,
) -> Option<(u32, u32, StraightRgba)> {
    if !img_x.is_finite() || !img_y.is_finite() || img_x < 0.0 || img_y < 0.0 {
        return None;
    }
    let fx = img_x.floor();
    let fy = img_y.floor();
    if fx >= frame.width as f32 || fy >= frame.height as f32 {
        return None;
    }
    let ix = fx as u32;
    let iy = fy as u32;
    let off = (iy as usize)
        .checked_mul(frame.width as usize)?
        .checked_add(ix as usize)?
        .checked_mul(4)?;
    let px = frame.pixels_pbgra.get(off..off + 4)?;
    Some((ix, iy, unpremultiply_pbgra([px[0], px[1], px[2], px[3]])))
}

/// P3-1: straight RGBA pixels around `(ix, iy)` for the HUD magnifier — `MAGNIFIER_SIDE²`
/// entries, row-major from `(ix - 3, iy - 3)` to `(ix + 3, iy + 3)`. Cells outside the
/// frame (or without backing bytes) are `None`.
pub fn magnifier_patch(frame: &DecodedFrame, ix: u32, iy: u32) -> Vec<Option<[u8; 4]>> {
    let mut out = Vec::with_capacity((MAGNIFIER_SIDE * MAGNIFIER_SIDE) as usize);
    let w = frame.width as i64;
    let h = frame.height as i64;
    for dy in -MAGNIFIER_HALF..=MAGNIFIER_HALF {
        for dx in -MAGNIFIER_HALF..=MAGNIFIER_HALF {
            let x = ix as i64 + dx as i64;
            let y = iy as i64 + dy as i64;
            if x < 0 || y < 0 || x >= w || y >= h {
                out.push(None);
                continue;
            }
            let off = ((y as usize) * (frame.width as usize) + x as usize) * 4;
            match frame.pixels_pbgra.get(off..off + 4) {
                Some(px) => {
                    let c = unpremultiply_pbgra([px[0], px[1], px[2], px[3]]);
                    out.push(Some([c.r, c.g, c.b, c.a]));
                }
                None => out.push(None),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_from_pbgra(w: u32, h: u32, pixels: Vec<u8>) -> DecodedFrame {
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: pixels,
            delay_ms: 0,
        }
    }

    /// The decoder's premultiply step, mirrored here so the inverse can be checked against
    /// every alpha value.
    fn premultiply(c: u8, a: u8) -> u8 {
        ((c as u16 * a as u16 + 127) / 255) as u8
    }

    #[test]
    fn unpremultiply_recovers_straight_colour_for_every_alpha() {
        // Opaque pixels come back bit-exact (B, G, R, A layout → r, g, b, a).
        assert_eq!(
            unpremultiply_pbgra([0xF8, 0xBD, 0x38, 0xFF]),
            StraightRgba {
                r: 0x38,
                g: 0xBD,
                b: 0xF8,
                a: 0xFF
            }
        );
        assert_eq!(
            unpremultiply_pbgra([0, 0, 0, 255]),
            StraightRgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255
            }
        );
        // Fully transparent carries no colour.
        assert_eq!(
            unpremultiply_pbgra([0, 0, 0, 0]),
            StraightRgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            }
        );
        // Half-transparent red: premultiplied (0, 0, 128, 128) un-premultiplies back to 255.
        assert_eq!(
            unpremultiply_pbgra([0, 0, 128, 128]),
            StraightRgba {
                r: 255,
                g: 0,
                b: 0,
                a: 128
            }
        );
        // A dark translucent pixel: straight (200, 100, 50) at alpha 128 premultiplies to
        // (100, 50, 25) and un-premultiplies back to 199/100/50 (8-bit premultiplication
        // loses at most one step).
        assert_eq!(
            unpremultiply_pbgra([25, 50, 100, 128]),
            StraightRgba {
                r: 199,
                g: 100,
                b: 50,
                a: 128
            }
        );
        // Round-trip through the decoder's premultiply for every (channel, alpha) pair.
        // 8-bit premultiplication quantises: the recovered straight value is exact for
        // opaque pixels, within ±1 for a ≥ 128, and the error grows as 128 / alpha for
        // very translucent pixels (at alpha 1 a channel value rounds to 0 or 1).
        for a in 1..=255u8 {
            let tol = (128 / a as i32) + 1;
            for c in 0..=255u8 {
                let p = premultiply(c, a);
                let got = unpremultiply_pbgra([p, p, p, a]);
                assert_eq!(got.a, a);
                let diff = (got.r as i32 - c as i32).abs();
                assert!(
                    diff <= tol,
                    "alpha {a} channel {c}: premultiplied {p} recovered {}",
                    got.r
                );
                if a >= 128 {
                    assert!(
                        diff <= 1,
                        "alpha {a} channel {c}: premultiplied {p} recovered {}",
                        got.r
                    );
                }
                if a == 255 {
                    assert_eq!(got.r, c, "opaque pixels must round-trip bit-exact");
                }
            }
        }
    }

    #[test]
    fn hex_and_rgba_text_are_uppercase_and_exact() {
        let c = StraightRgba {
            r: 0x38,
            g: 0xBD,
            b: 0xF8,
            a: 255,
        };
        assert_eq!(c.hex(), "#38BDF8");
        assert_eq!(c.rgba_text(), "RGBA(56, 189, 248, 255)");
        let t = StraightRgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        assert_eq!(t.hex(), "#000000");
        assert_eq!(t.rgba_text(), "RGBA(0, 0, 0, 0)");
        let w = StraightRgba {
            r: 0xAB,
            g: 0xCD,
            b: 0xEF,
            a: 0x80,
        };
        assert_eq!(w.hex(), "#ABCDEF");
        assert_eq!(w.rgba_text(), "RGBA(171, 205, 239, 128)");
    }

    #[test]
    fn sample_frame_reads_the_original_pixel_and_rejects_out_of_bounds_points() {
        // 3×2 frame, row-major, premultiplied BGRA:
        //   (0,0) opaque red   (1,0) opaque green  (2,0) opaque blue
        //   (0,1) opaque white (1,1) 50% black     (2,1) transparent
        let pixels = vec![
            0, 0, 255, 255, /* (0,0) */ 0, 255, 0, 255, /* (1,0) */ 255, 0, 0,
            255, /* (2,0) */
            255, 255, 255, 255, /* (0,1) */ 0, 0, 0, 128, /* (1,1) */ 0, 0, 0,
            0, /* (2,1) */
        ];
        let frame = frame_from_pbgra(3, 2, pixels);
        // A point anywhere inside a pixel resolves to that pixel — the bottom-right edge
        // belongs to the next pixel (or is outside the frame).
        assert_eq!(
            sample_frame(&frame, 0.0, 0.0),
            Some((
                0,
                0,
                StraightRgba {
                    r: 255,
                    g: 0,
                    b: 0,
                    a: 255
                }
            ))
        );
        assert_eq!(
            sample_frame(&frame, 1.99, 0.01),
            Some((
                1,
                0,
                StraightRgba {
                    r: 0,
                    g: 255,
                    b: 0,
                    a: 255
                }
            ))
        );
        assert_eq!(
            sample_frame(&frame, 2.0, 0.5),
            Some((
                2,
                0,
                StraightRgba {
                    r: 0,
                    g: 0,
                    b: 255,
                    a: 255
                }
            ))
        );
        assert_eq!(
            sample_frame(&frame, 1.5, 1.5),
            Some((
                1,
                1,
                StraightRgba {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 128
                }
            ))
        );
        assert_eq!(
            sample_frame(&frame, 2.5, 1.5),
            Some((
                2,
                1,
                StraightRgba {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0
                }
            ))
        );
        // Outside the frame: negative, at the right/bottom edge, or non-finite.
        assert_eq!(sample_frame(&frame, -0.01, 0.0), None);
        assert_eq!(sample_frame(&frame, 0.0, -0.01), None);
        assert_eq!(sample_frame(&frame, 3.0, 0.0), None);
        assert_eq!(sample_frame(&frame, 0.0, 2.0), None);
        assert_eq!(sample_frame(&frame, f32::NAN, 0.0), None);
        assert_eq!(sample_frame(&frame, 0.0, f32::INFINITY), None);
        // A frame whose pixel buffer is shorter than its declared size never panics.
        let short = DecodedFrame {
            width: 4,
            height: 4,
            pixels_pbgra: vec![0; 16],
            delay_ms: 0,
        };
        assert_eq!(sample_frame(&short, 2.0, 2.0), None);
    }

    #[test]
    fn magnifier_patch_is_7x7_centred_with_none_outside_the_frame() {
        // 5×5 frame whose pixel (x, y) has straight colour (x*40, y*40, 10, 255).
        let mut pixels = Vec::new();
        for y in 0..5u32 {
            for x in 0..5u32 {
                pixels.extend_from_slice(&[10, (y * 40) as u8, (x * 40) as u8, 255]);
            }
        }
        let frame = frame_from_pbgra(5, 5, pixels);
        let patch = magnifier_patch(&frame, 2, 2);
        assert_eq!(patch.len(), (MAGNIFIER_SIDE * MAGNIFIER_SIDE) as usize);
        // Centre cell = the sampled pixel itself.
        assert_eq!(patch[24], Some([80, 80, 10, 255]));
        // Top-left cell is (ix-3, iy-3) = (-1, -1) → outside the frame.
        assert_eq!(patch[0], None);
        // One step right of the centre is (3, 2).
        assert_eq!(patch[25], Some([120, 80, 10, 255]));
        // One step above the centre is (2, 1).
        assert_eq!(patch[17], Some([80, 40, 10, 255]));
        // Corners of the patch on a 5×5 frame: (2±3) is always outside.
        assert_eq!(patch[6], None);
        assert_eq!(patch[42], None);
        // The patch is exactly the 5×5 frame's pixels when centred on a 5×5 image at (2,2).
        let inside = patch.iter().filter(|c| c.is_some()).count();
        assert_eq!(inside, 25);
        // Sampling a corner pixel keeps the centre and clips the rest.
        let corner = magnifier_patch(&frame, 0, 0);
        assert_eq!(corner[24], Some([0, 0, 10, 255]));
        assert_eq!(corner[25], Some([40, 0, 10, 255]));
        assert_eq!(corner[17], None);
    }
}

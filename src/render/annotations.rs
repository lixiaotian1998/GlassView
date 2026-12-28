use windows::core::w;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1Factory, ID2D1Factory1, ID2D1RenderTarget,
    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND,
    D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::decode::DecodedFrame;
use crate::editor::document::{
    callout_number_font_size, callout_outline, AnnotationItem, AnnotationKind, BoxShape,
    MosaicMode, PointF, RectF,
};

pub fn create_dwrite_factory() -> Option<IDWriteFactory> {
    unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED).ok() }
}

pub fn rgb_to_d2d(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r, g, b, a: alpha }
}

/// Inner padding (image px) of a text annotation: 2px for transparent text, or a padded
/// pill for the background states. Shared with the IME overlay (`window.rs` passes the
/// same values × zoom as CSS padding) so the live input box sits exactly where the D2D
/// text lands at any zoom.
pub fn text_pad(font_size: f32, has_bg: bool) -> (f32, f32) {
    if has_bg {
        (
            (font_size * 0.42).clamp(8.0, 18.0),
            (font_size * 0.24).clamp(5.0, 12.0),
        )
    } else {
        (2.0, 2.0)
    }
}

/// Brush alpha and stroke width for a freehand stroke: highlighters are 3.2× wider and
/// semi-transparent (alpha 0.46); pen strokes are opaque at their nominal width.
pub(crate) fn stroke_style_params(stroke_width: f32, highlighter: bool) -> (f32, f32) {
    if highlighter {
        (0.46, stroke_width * 3.2)
    } else {
        (1.0, stroke_width)
    }
}

/// How a freehand stroke's sample points map onto Direct2D drawing.
pub(crate) enum StrokePath {
    /// No sample points — nothing to draw.
    Empty,
    /// One unique sample — rendered as a round dot.
    Dot(D2D_POINT_2F),
    /// Two or more distinct samples — ONE open figure stroked exactly once.
    Polyline(Vec<D2D_POINT_2F>),
}

/// Collapses consecutive duplicate samples and decides how the stroke is drawn. Both pen and
/// highlighter strokes go through a single `ID2D1PathGeometry` + `DrawGeometry` call, so there
/// is never a chain of per-segment `DrawLine` primitives that could double-blend at joints.
pub(crate) fn build_stroke_path(points: &[PointF]) -> StrokePath {
    let mut pts: Vec<D2D_POINT_2F> = Vec::with_capacity(points.len());
    for p in points {
        let next = D2D_POINT_2F { x: p.x, y: p.y };
        if let Some(last) = pts.last() {
            if last.x == next.x && last.y == next.y {
                continue;
            }
        }
        pts.push(next);
    }
    match pts.len() {
        0 => StrokePath::Empty,
        1 => StrokePath::Dot(pts[0]),
        _ => StrokePath::Polyline(pts),
    }
}

/// Draws a single vector annotation item onto ANY Direct2D `ID2D1RenderTarget`
/// (shared by both the live 120fps GPU viewport AND the offscreen atomic export target!).
pub unsafe fn draw_annotation_item(
    rt: &ID2D1RenderTarget,
    d2d_factory: &ID2D1Factory1,
    dwrite: Option<&IDWriteFactory>,
    source_frame: Option<&DecodedFrame>,
    item: &AnnotationItem,
) {
    let round_stroke = ID2D1Factory::CreateStrokeStyle(
        d2d_factory,
        &D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 4.0,
            ..Default::default()
        },
        None,
    )
    .ok();

    match &item.kind {
        AnnotationKind::Mosaic {
            rect,
            mode,
            block_size,
        } => {
            if let Some(frame) = source_frame {
                draw_mosaic_region(rt, frame, *rect, *mode, *block_size);
            }
        }
        AnnotationKind::RectBox {
            rect,
            shape,
            color_rgb,
            stroke_width,
        } => {
            let Ok(brush) = rt.CreateSolidColorBrush(&rgb_to_d2d(*color_rgb, 1.0), None) else {
                return;
            };
            let r = rect.normalized();
            let d2d_rect = D2D_RECT_F {
                left: r.x,
                top: r.y,
                right: r.right(),
                bottom: r.bottom(),
            };
            match shape {
                BoxShape::Rounded => {
                    let rad = (r.w.min(r.h) * 0.14).clamp(6.0, 18.0);
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: d2d_rect,
                            radiusX: rad,
                            radiusY: rad,
                        },
                        &brush,
                        *stroke_width,
                        round_stroke.as_ref(),
                    );
                }
                BoxShape::Sharp => {
                    rt.DrawRectangle(&d2d_rect, &brush, *stroke_width, round_stroke.as_ref());
                }
                BoxShape::Ellipse => {
                    rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: r.x + r.w * 0.5,
                                y: r.y + r.h * 0.5,
                            },
                            radiusX: r.w * 0.5,
                            radiusY: r.h * 0.5,
                        },
                        &brush,
                        *stroke_width,
                        round_stroke.as_ref(),
                    );
                }
            }
        }
        AnnotationKind::Arrow {
            start,
            end,
            color_rgb,
            stroke_width,
        } => {
            let Ok(brush) = rt.CreateSolidColorBrush(&rgb_to_d2d(*color_rgb, 1.0), None) else {
                return;
            };
            let dx = end.x - start.x;
            let dy = end.y - start.y;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 2.0 {
                return;
            }
            let ux = dx / len;
            let uy = dy / len;
            let head_len = (*stroke_width * 4.2).clamp(14.0, 38.0).min(len * 0.6);
            let head_w = head_len * 0.55;

            // Shaft ends slightly inside arrow head for crisp tip
            let shaft_end = D2D_POINT_2F {
                x: end.x - ux * (head_len * 0.65),
                y: end.y - uy * (head_len * 0.65),
            };
            rt.DrawLine(
                D2D_POINT_2F {
                    x: start.x,
                    y: start.y,
                },
                shaft_end,
                &brush,
                *stroke_width,
                round_stroke.as_ref(),
            );

            // Crisp filled vector arrowhead
            if let Ok(path) = d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = path.Open() {
                    let base_x = end.x - ux * head_len;
                    let base_y = end.y - uy * head_len;
                    let notch_x = end.x - ux * (head_len * 0.72);
                    let notch_y = end.y - uy * (head_len * 0.72);
                    let px = -uy;
                    let py = ux;

                    sink.BeginFigure(
                        D2D_POINT_2F { x: end.x, y: end.y },
                        D2D1_FIGURE_BEGIN_FILLED,
                    );
                    sink.AddLine(D2D_POINT_2F {
                        x: base_x + px * head_w,
                        y: base_y + py * head_w,
                    });
                    sink.AddLine(D2D_POINT_2F {
                        x: notch_x,
                        y: notch_y,
                    });
                    sink.AddLine(D2D_POINT_2F {
                        x: base_x - px * head_w,
                        y: base_y - py * head_w,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    rt.FillGeometry(&path, &brush, None);
                }
            }
        }
        AnnotationKind::Stroke {
            points,
            color_rgb,
            stroke_width,
            highlighter,
        } => {
            let (alpha, width) = stroke_style_params(*stroke_width, *highlighter);
            let Ok(brush) = rt.CreateSolidColorBrush(&rgb_to_d2d(*color_rgb, alpha), None) else {
                return;
            };
            match build_stroke_path(points) {
                StrokePath::Empty => {}
                StrokePath::Dot(pt) => {
                    // Single sample: draw a round dot so the stroke is still visible
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: pt,
                            radiusX: width * 0.5,
                            radiusY: width * 0.5,
                        },
                        &brush,
                    );
                }
                StrokePath::Polyline(path_pts) => {
                    // Pen AND highlighter share one path: a single ID2D1PathGeometry stroked
                    // exactly once. D2D rasterises one DrawGeometry primitive as a whole, so
                    // joints are never composited twice — semi-transparent highlighter shows no
                    // dark beads at corners and opaque pen shows no double-blended AA seams.
                    if let Ok(path) = d2d_factory.CreatePathGeometry() {
                        if let Ok(sink) = path.Open() {
                            sink.BeginFigure(path_pts[0], D2D1_FIGURE_BEGIN_FILLED);
                            sink.AddLines(&path_pts[1..]);
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            rt.DrawGeometry(&path, &brush, width, round_stroke.as_ref());
                        }
                    }
                }
            }
        }
        AnnotationKind::Text {
            pos,
            content,
            color_rgb,
            font_size,
            bg_rgb,
        } => {
            if content.is_empty() {
                return;
            }
            let Some(dw) = dwrite else {
                return;
            };
            let Ok(format) = dw.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                *font_size,
                w!("zh-CN"),
            ) else {
                return;
            };

            let wide: Vec<u16> = content.encode_utf16().collect();
            let Ok(layout) = dw.CreateTextLayout(&wide, &format, 1800.0, 1200.0) else {
                return;
            };
            let mut metrics = Default::default();
            let _ = layout.GetMetrics(&mut metrics);

            let (pad_x, pad_y) = text_pad(*font_size, bg_rgb.is_some());

            if let Some(bg_color) = *bg_rgb {
                let box_rect = D2D_RECT_F {
                    left: pos.x,
                    top: pos.y,
                    right: pos.x + metrics.widthIncludingTrailingWhitespace.max(16.0) + pad_x * 2.0,
                    bottom: pos.y + metrics.height.max(*font_size) + pad_y * 2.0,
                };
                if let Ok(bg) = rt.CreateSolidColorBrush(&rgb_to_d2d(bg_color, 0.88), None) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: box_rect,
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    rt.FillRoundedRectangle(&rr, &bg);
                    if let Ok(border) = rt.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.5,
                            g: 0.5,
                            b: 0.55,
                            a: 0.30,
                        },
                        None,
                    ) {
                        rt.DrawRoundedRectangle(&rr, &border, 1.0, None);
                    }
                }
            }

            if let Ok(fg) = rt.CreateSolidColorBrush(&rgb_to_d2d(*color_rgb, 1.0), None) {
                rt.DrawTextLayout(
                    D2D_POINT_2F {
                        x: pos.x + pad_x,
                        y: pos.y + pad_y,
                    },
                    &layout,
                    &fg,
                    Default::default(),
                );
            }
        }
        AnnotationKind::Callout {
            center,
            radius,
            color_rgb,
            number,
        } => {
            // P2-2: numbered badge — a solid colored disc wrapped in a contrasting white
            // ring, with the number centered in white. Rendered through this same function
            // for the live viewport AND the offscreen export target, so what you see is
            // exactly what gets saved.
            let radius = radius.max(1.0);
            let outline = callout_outline(radius);
            let point = D2D_POINT_2F {
                x: center.x,
                y: center.y,
            };
            // Contrast ring first (outer white disc), colored disc on top of it.
            if let Ok(white) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 1.0), None) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point,
                        radiusX: radius + outline,
                        radiusY: radius + outline,
                    },
                    &white,
                );
            }
            if let Ok(fill) = rt.CreateSolidColorBrush(&rgb_to_d2d(*color_rgb, 1.0), None) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point,
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &fill,
                );
            }
            let Some(dw) = dwrite else {
                return;
            };
            let font_size = callout_number_font_size(radius, *number);
            let Ok(format) = dw.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                w!("zh-CN"),
            ) else {
                return;
            };
            let wide: Vec<u16> = number.to_string().encode_utf16().collect();
            // Lay the number out in the square that circumscribes the disc and center it on
            // both axes, so the glyph sits in the middle of the circle for any digit count.
            let box_side = (radius + outline) * 2.0;
            let Ok(layout) = dw.CreateTextLayout(&wide, &format, box_side, box_side) else {
                return;
            };
            let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(fg) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 1.0), None) {
                rt.DrawTextLayout(
                    D2D_POINT_2F {
                        x: center.x - radius - outline,
                        y: center.y - radius - outline,
                    },
                    &layout,
                    &fg,
                    Default::default(),
                );
            }
        }
    }
}

/// Renders dual-contrast selection outline + crisp Apple-style circular corner/endpoint handles
/// (high legibility on both pure white screenshots and pitch-black photos).
pub unsafe fn draw_selection_handles(rt: &ID2D1RenderTarget, item: &AnnotationItem, inv_zoom: f32) {
    let bb = item.bounding_box();
    let pad = 4.0 * inv_zoom;
    let stroke_w = 1.4 * inv_zoom;
    let handle_r = 5.2 * inv_zoom;

    if let Ok(accent) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x0EA5E9, 0.96), None) {
        if !matches!(item.kind, AnnotationKind::Arrow { .. }) {
            let rect = D2D_RECT_F {
                left: bb.x - pad,
                top: bb.y - pad,
                right: bb.right() + pad,
                bottom: bb.bottom() + pad,
            };
            if let Ok(halo) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 0.80), None) {
                rt.DrawRectangle(&rect, &halo, stroke_w * 2.1, None);
            }
            rt.DrawRectangle(&rect, &accent, stroke_w, None);
        }

        if let Ok(white) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 1.0), None) {
            let shadow = rt
                .CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.28,
                    },
                    None,
                )
                .ok();
            for (hk, pt) in item.handles() {
                let r = if matches!(
                    hk,
                    crate::editor::document::HandleKind::Top
                        | crate::editor::document::HandleKind::Bottom
                        | crate::editor::document::HandleKind::Left
                        | crate::editor::document::HandleKind::Right
                ) {
                    handle_r * 0.78
                } else {
                    handle_r
                };
                if let Some(sh) = &shadow {
                    let sh_ell = D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: pt.x,
                            y: pt.y + 1.0 * inv_zoom,
                        },
                        radiusX: r + 1.2 * inv_zoom,
                        radiusY: r + 1.2 * inv_zoom,
                    };
                    rt.FillEllipse(&sh_ell, sh);
                }
                let ell = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: pt.x, y: pt.y },
                    radiusX: r,
                    radiusY: r,
                };
                rt.FillEllipse(&ell, &white);
                rt.DrawEllipse(&ell, &accent, 1.8 * inv_zoom, None);
            }
        }
    }
}

/// Draws darkened outer mask + luminous rule-of-thirds crop frame in image space.
pub unsafe fn draw_crop_overlay(
    rt: &ID2D1RenderTarget,
    img_w: f32,
    img_h: f32,
    crop: RectF,
    inv_zoom: f32,
) {
    let c = crop.clamp_to_image(img_w, img_h);
    if let Ok(mask) = rt.CreateSolidColorBrush(
        &D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.58,
        },
        None,
    ) {
        // 4 outer mask slabs
        rt.FillRectangle(
            &D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: img_w,
                bottom: c.y,
            },
            &mask,
        );
        rt.FillRectangle(
            &D2D_RECT_F {
                left: 0.0,
                top: c.bottom(),
                right: img_w,
                bottom: img_h,
            },
            &mask,
        );
        rt.FillRectangle(
            &D2D_RECT_F {
                left: 0.0,
                top: c.y,
                right: c.x,
                bottom: c.bottom(),
            },
            &mask,
        );
        rt.FillRectangle(
            &D2D_RECT_F {
                left: c.right(),
                top: c.y,
                right: img_w,
                bottom: c.bottom(),
            },
            &mask,
        );
    }

    if let Ok(grid) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 0.34), None) {
        let gw = 1.0 * inv_zoom;
        for frac in [1.0 / 3.0, 2.0 / 3.0] {
            let vx = c.x + c.w * frac;
            rt.DrawLine(
                D2D_POINT_2F { x: vx, y: c.y },
                D2D_POINT_2F {
                    x: vx,
                    y: c.bottom(),
                },
                &grid,
                gw,
                None,
            );
            let hy = c.y + c.h * frac;
            rt.DrawLine(
                D2D_POINT_2F { x: c.x, y: hy },
                D2D_POINT_2F {
                    x: c.right(),
                    y: hy,
                },
                &grid,
                gw,
                None,
            );
        }
    }

    if let Ok(border) = rt.CreateSolidColorBrush(&rgb_to_d2d(0xFFFFFF, 0.94), None) {
        rt.DrawRectangle(
            &D2D_RECT_F {
                left: c.x,
                top: c.y,
                right: c.right(),
                bottom: c.bottom(),
            },
            &border,
            1.6 * inv_zoom,
            None,
        );
    }

    // Luminous corner L-handles
    if let Ok(corner) = rt.CreateSolidColorBrush(&rgb_to_d2d(0x38BDF8, 1.0), None) {
        let arm = (20.0 * inv_zoom).min(c.w * 0.3).min(c.h * 0.3);
        let cw = 3.5 * inv_zoom;
        let corners = [
            (PointF { x: c.x, y: c.y }, 1.0f32, 1.0f32),
            (
                PointF {
                    x: c.right(),
                    y: c.y,
                },
                -1.0,
                1.0,
            ),
            (
                PointF {
                    x: c.x,
                    y: c.bottom(),
                },
                1.0,
                -1.0,
            ),
            (
                PointF {
                    x: c.right(),
                    y: c.bottom(),
                },
                -1.0,
                -1.0,
            ),
        ];
        for (p, sx, sy) in corners {
            rt.DrawLine(
                D2D_POINT_2F { x: p.x, y: p.y },
                D2D_POINT_2F {
                    x: p.x + sx * arm,
                    y: p.y,
                },
                &corner,
                cw,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: p.x, y: p.y },
                D2D_POINT_2F {
                    x: p.x,
                    y: p.y + sy * arm,
                },
                &corner,
                cw,
                None,
            );
        }
        // Mid-edge luminous grab bars for 4-edge crop resizing (top / bottom / left / right)
        let edge_arm = (14.0 * inv_zoom).min(c.w * 0.22).min(c.h * 0.22);
        if edge_arm >= 2.0 * inv_zoom {
            let mx = c.x + c.w * 0.5;
            let my = c.y + c.h * 0.5;
            rt.DrawLine(
                D2D_POINT_2F {
                    x: mx - edge_arm,
                    y: c.y,
                },
                D2D_POINT_2F {
                    x: mx + edge_arm,
                    y: c.y,
                },
                &corner,
                cw,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F {
                    x: mx - edge_arm,
                    y: c.bottom(),
                },
                D2D_POINT_2F {
                    x: mx + edge_arm,
                    y: c.bottom(),
                },
                &corner,
                cw,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F {
                    x: c.x,
                    y: my - edge_arm,
                },
                D2D_POINT_2F {
                    x: c.x,
                    y: my + edge_arm,
                },
                &corner,
                cw,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F {
                    x: c.right(),
                    y: my - edge_arm,
                },
                D2D_POINT_2F {
                    x: c.right(),
                    y: my + edge_arm,
                },
                &corner,
                cw,
                None,
            );
        }
    }
}

/// Computes a pixel-accurate mosaic (Pixelate or Smooth Blur) patch from the source frame
/// and draws it into `rect` — identical on live preview and exported file!
unsafe fn draw_mosaic_region(
    rt: &ID2D1RenderTarget,
    frame: &DecodedFrame,
    rect: RectF,
    mode: MosaicMode,
    block_size: f32,
) {
    let clamped = rect.clamp_to_image(frame.width as f32, frame.height as f32);
    let rx = clamped.x.floor() as u32;
    let ry = clamped.y.floor() as u32;
    let rw = clamped.w.ceil().max(1.0) as u32;
    let rh = clamped.h.ceil().max(1.0) as u32;
    if rx >= frame.width || ry >= frame.height {
        return;
    }
    let rw = rw.min(frame.width - rx);
    let rh = rh.min(frame.height - ry);
    if rw == 0 || rh == 0 {
        return;
    }

    let step = (block_size.round() as u32).clamp(4, 48);
    let cols = rw.div_ceil(step).max(1);
    let rows = rh.div_ceil(step).max(1);

    let mut small = vec![0u8; (cols as usize) * (rows as usize) * 4];
    for by in 0..rows {
        let sy0 = ry + by * step;
        let sy1 = (sy0 + step).min(ry + rh);
        for bx in 0..cols {
            let sx0 = rx + bx * step;
            let sx1 = (sx0 + step).min(rx + rw);
            let mut sb = 0u64;
            let mut sg = 0u64;
            let mut sr = 0u64;
            let mut sa = 0u64;
            let mut cnt = 0u64;
            for y in sy0..sy1 {
                let row_off = (y * frame.width) as usize;
                for x in sx0..sx1 {
                    let idx = (row_off + x as usize) * 4;
                    sb += frame.pixels_pbgra[idx] as u64;
                    sg += frame.pixels_pbgra[idx + 1] as u64;
                    sr += frame.pixels_pbgra[idx + 2] as u64;
                    sa += frame.pixels_pbgra[idx + 3] as u64;
                    cnt += 1;
                }
            }
            if let Some(divisor) = Some(cnt).filter(|v| *v > 0) {
                let o = ((by * cols + bx) as usize) * 4;
                small[o] = sb.checked_div(divisor).unwrap_or(0) as u8;
                small[o + 1] = sg.checked_div(divisor).unwrap_or(0) as u8;
                small[o + 2] = sr.checked_div(divisor).unwrap_or(0) as u8;
                small[o + 3] = sa.checked_div(divisor).unwrap_or(0) as u8;
            }
        }
    }

    // For smooth blur mode, apply a fast 2-pass 3x3 box blur on the reduced grid + linear upscale!
    if mode == MosaicMode::Blur && cols >= 2 && rows >= 2 {
        small = box_blur_3x3(&small, cols as usize, rows as usize);
        small = box_blur_3x3(&small, cols as usize, rows as usize);
    }

    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let Ok(bmp): Result<ID2D1Bitmap, _> = rt.CreateBitmap(
        D2D_SIZE_U {
            width: cols,
            height: rows,
        },
        Some(small.as_ptr() as *const _),
        cols * 4,
        &props,
    ) else {
        return;
    };

    let dst = D2D_RECT_F {
        left: rx as f32,
        top: ry as f32,
        right: (rx + rw) as f32,
        bottom: (ry + rh) as f32,
    };
    let interp = match mode {
        MosaicMode::Pixelate => D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        MosaicMode::Blur => {
            windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
        }
    };
    rt.DrawBitmap(&bmp, Some(&dst), 1.0, interp, None);
}

fn box_blur_3x3(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut dst = vec![0u8; src.len()];
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            let mut cnt = 0u32;
            for dy in -1isize..=1 {
                let ny = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                for dx in -1isize..=1 {
                    let nx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                    let idx = (ny * w + nx) * 4;
                    for c in 0..4 {
                        sum[c] += src[idx + c] as u32;
                    }
                    cnt += 1;
                }
            }
            let out = (y * w + x) * 4;
            for c in 0..4 {
                dst[out + c] = (sum[c] / cnt) as u8;
            }
        }
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f32, y: f32) -> PointF {
        PointF { x, y }
    }

    #[test]
    fn stroke_style_params_match_pen_and_highlighter_spec() {
        assert_eq!(stroke_style_params(4.0, false), (1.0, 4.0));
        let (alpha, width) = stroke_style_params(5.0, true);
        assert!((alpha - 0.46).abs() < 1e-6);
        assert!((width - 16.0).abs() < 1e-6);
    }

    #[test]
    fn stroke_path_is_one_polyline_with_duplicate_samples_collapsed() {
        match build_stroke_path(&[pt(1.0, 2.0), pt(1.0, 2.0), pt(3.0, 4.0), pt(5.0, 6.0)]) {
            StrokePath::Polyline(pts) => {
                assert_eq!(pts.len(), 3);
                assert_eq!((pts[0].x, pts[0].y), (1.0, 2.0));
                assert_eq!((pts[1].x, pts[1].y), (3.0, 4.0));
                assert_eq!((pts[2].x, pts[2].y), (5.0, 6.0));
            }
            _ => panic!("expected a single polyline path"),
        }
        assert!(matches!(build_stroke_path(&[]), StrokePath::Empty));
        assert!(matches!(
            build_stroke_path(&[pt(9.0, 9.0)]),
            StrokePath::Dot(_)
        ));
        assert!(matches!(
            build_stroke_path(&[pt(9.0, 9.0), pt(9.0, 9.0)]),
            StrokePath::Dot(_)
        ));
    }

    #[test]
    fn text_pad_matches_the_d2d_text_layout_and_scales_with_font_size() {
        // Transparent text always draws at a flat 2px inset.
        assert_eq!(text_pad(24.0, false), (2.0, 2.0));
        assert_eq!(text_pad(72.0, false), (2.0, 2.0));
        // Background pill: 0.42em / 0.24em, clamped to 8..18 and 5..12.
        let (px, py) = text_pad(24.0, true);
        assert!((px - 10.08).abs() < 1e-4 && (py - 5.76).abs() < 1e-4);
        assert_eq!(text_pad(8.0, true), (8.0, 5.0));
        assert_eq!(text_pad(72.0, true), (18.0, 12.0));
    }

    // -------------------------------------------------------------------------------------
    // P2-2: software Direct2D pixel test for the numbered callout badge.
    // Same WARP device-context + D3D11 texture target rig the glass/tile tests use
    // (WIC bitmap targets do not receive device-context drawing on WARP).
    // -------------------------------------------------------------------------------------
    use windows::core::Interface;
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
        D2D1_FACTORY_TYPE_SINGLE_THREADED,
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

    struct BadgeRig {
        ctx: ID2D1DeviceContext,
        factory: ID2D1Factory1,
        d3d_ctx: ID3D11DeviceContext,
        d3d: ID3D11Device,
        _d2d_device: ID2D1Device,
        _dxgi: IDXGIDevice,
    }

    impl BadgeRig {
        fn new() -> Option<Self> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let mut d3d: Option<ID3D11Device> = None;
                D3D11CreateDevice(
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
                .ok()?;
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

        /// Clears to `bg`, draws one annotation item through the production renderer and
        /// reads the pixels back as tightly packed BGRA rows.
        fn render(
            &self,
            w: u32,
            h: u32,
            bg: D2D1_COLOR_F,
            item: &AnnotationItem,
            dwrite: Option<&IDWriteFactory>,
        ) -> Vec<u8> {
            unsafe {
                let texture = self.make_texture(w, h, false);
                let staging = self.make_texture(w, h, true);
                let surface: IDXGISurface = texture.cast().expect("IDXGISurface");
                let props = windows::Win32::Graphics::Direct2D::D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS_TARGET
                        | windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                };
                let target = self
                    .ctx
                    .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                    .expect("d2d target bitmap");
                self.ctx.SetTarget(&target);
                self.ctx.BeginDraw();
                self.ctx.Clear(Some(&bg));
                let rt: ID2D1RenderTarget = self.ctx.cast().expect("render target");
                draw_annotation_item(&rt, &self.factory, dwrite, None, item);
                self.ctx.EndDraw(None, None).expect("callout EndDraw");
                self.ctx.SetTarget(None);

                self.d3d_ctx.CopyResource(&staging, &texture);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.d3d_ctx
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .expect("Map staging");
                let row = (w * 4) as usize;
                let pitch = mapped.RowPitch as usize;
                let src = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * h as usize);
                let mut out = vec![0u8; row * h as usize];
                for y in 0..h as usize {
                    out[y * row..(y + 1) * row].copy_from_slice(&src[y * pitch..y * pitch + row]);
                }
                self.d3d_ctx.Unmap(&staging, 0);
                out
            }
        }
    }

    /// BGRA pixel at (x, y).
    fn bgra_at(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let o = ((y * w + x) * 4) as usize;
        [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
    }

    fn is_white(p: [u8; 4]) -> bool {
        p[0] >= 235 && p[1] >= 235 && p[2] >= 235
    }

    /// Bounding box (min x, max x, count) of near-white pixels whose centre lies strictly
    /// inside the colored disc (radius − 1), i.e. the drawn number without the white ring.
    fn number_pixels(px: &[u8], w: u32, h: u32, cx: f32, cy: f32, radius: f32) -> (u32, u32, u32) {
        let inner = (radius - 1.0) * (radius - 1.0);
        let (mut min_x, mut max_x, mut count) = (u32::MAX, 0u32, 0u32);
        for y in 0..h {
            for x in 0..w {
                if !is_white(bgra_at(px, w, x, y)) {
                    continue;
                }
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                if dx * dx + dy * dy <= inner {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    count += 1;
                }
            }
        }
        (min_x, max_x, count)
    }

    #[test]
    fn callout_renders_filled_disc_white_ring_and_centered_number() {
        let Some(rig) = BadgeRig::new() else {
            return; // no D3D11 at all on this host
        };
        let dwrite = create_dwrite_factory();
        assert!(
            dwrite.is_some(),
            "DirectWrite factory must exist on Windows"
        );
        let (w, h) = (200u32, 200u32);
        let bg = D2D1_COLOR_F {
            r: 0.2,
            g: 0.2,
            b: 0.2,
            a: 1.0,
        };
        let radius = 28.0f32;
        let outline = callout_outline(radius); // 3.36 px
        let item = AnnotationItem {
            id: 1,
            kind: AnnotationKind::Callout {
                center: pt(100.0, 100.0),
                radius,
                color_rgb: 0xF43F5E,
                number: 1,
            },
        };
        let px = rig.render(w, h, bg, &item, dwrite.as_ref());

        // 1) Solid fill: a point inside the disc but clear of the digit (20px above center).
        //    #F43F5E -> R 244, G 63, B 94, stored BGRA.
        let fill = bgra_at(&px, w, 100, 80);
        assert!(
            fill[2] > 225 && fill[1] < 95 && fill[0] < 125 && fill[3] == 255,
            "disc fill should be the solid #F43F5E color, got {fill:?}"
        );
        // 2) Contrasting white ring: radius + outline/2 ≈ 29.7 -> pixel (130, 100).
        let ring = bgra_at(&px, w, 130, 100);
        assert!(
            is_white(ring),
            "white contrast ring expected at r+outline/2, got {ring:?}"
        );
        //    ... and the ring is NOT present inside the colored disc (radius − 2).
        let inner = bgra_at(&px, w, 100 + 26, 100);
        assert!(
            inner[2] > 225 && inner[1] < 95 && inner[0] < 125,
            "ring must stay outside the colored disc, got {inner:?}"
        );
        // 3) Outside the ring the canvas is untouched (0.2 × 255 = 51).
        let outside = bgra_at(&px, w, 140, 100);
        for c in 0..3 {
            assert!(
                (outside[c] as i32 - 51).abs() <= 2,
                "outside the badge must be canvas bg, got {outside:?}"
            );
        }
        // 4) The centered number is white, sits inside the disc and nowhere else.
        let reach = radius + outline + 1.0;
        let mut white_outside = 0;
        for y in 0..h {
            for x in 0..w {
                if !is_white(bgra_at(&px, w, x, y)) {
                    continue;
                }
                let dx = x as f32 + 0.5 - 100.0;
                let dy = y as f32 + 0.5 - 100.0;
                if dx * dx + dy * dy > reach * reach {
                    white_outside += 1;
                }
            }
        }
        assert_eq!(
            white_outside, 0,
            "no white pixels may leak outside the badge"
        );
        let (min_x, max_x, count) = number_pixels(&px, w, h, 100.0, 100.0, radius);
        assert!(
            count > 30,
            "the digit '1' should be drawn in white, got {count} px"
        );
        let mid = (min_x as f32 + max_x as f32 + 1.0) * 0.5;
        assert!(
            (mid - 100.0).abs() <= 3.0,
            "the number must be horizontally centered (white span {min_x}..{max_x}, mid {mid})"
        );
        // Vertically centered too: white pixel rows sit around the disc centre.
        let (mut top, mut bottom) = (u32::MAX, 0u32);
        for y in 0..h {
            for x in 0..w {
                let p = bgra_at(&px, w, x, y);
                let dx = x as f32 + 0.5 - 100.0;
                let dy = y as f32 + 0.5 - 100.0;
                if is_white(p) && dx * dx + dy * dy <= (radius - 1.0) * (radius - 1.0) {
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
        }
        let vmid = (top as f32 + bottom as f32 + 1.0) * 0.5;
        assert!(
            (vmid - 100.0).abs() <= 3.0,
            "the number must be vertically centered (rows {top}..{bottom}, mid {vmid})"
        );

        // 5) Two-digit numbers shrink to stay inside the disc and are still centered.
        let item12 = AnnotationItem {
            id: 2,
            kind: AnnotationKind::Callout {
                center: pt(100.0, 100.0),
                radius,
                color_rgb: 0x10B981,
                number: 12,
            },
        };
        let px12 = rig.render(w, h, bg, &item12, dwrite.as_ref());
        let (min12, max12, count12) = number_pixels(&px12, w, h, 100.0, 100.0, radius);
        assert!(
            count12 > 60,
            "'12' should draw both digits, got {count12} px"
        );
        assert!(
            max12 - min12 > max_x - min_x,
            "two digits must span wider than one ({} vs {})",
            max12 - min12,
            max_x - min_x
        );
        let mid12 = (min12 as f32 + max12 as f32 + 1.0) * 0.5;
        assert!(
            (mid12 - 100.0).abs() <= 3.0,
            "two-digit number centered, mid {mid12}"
        );
        // Green disc fill (#10B981 -> R 16, G 185, B 129).
        let green = bgra_at(&px12, w, 100, 80);
        assert!(
            green[2] < 60 && green[1] > 150 && green[0] > 100,
            "disc fill should follow the badge color, got {green:?}"
        );
    }
}

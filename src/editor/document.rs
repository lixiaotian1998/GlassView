#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub fn from_points(a: PointF, b: PointF) -> Self {
        let x1 = a.x.min(b.x);
        let y1 = a.y.min(b.y);
        let x2 = a.x.max(b.x);
        let y2 = a.y.max(b.y);
        Self {
            x: x1,
            y: y1,
            w: (x2 - x1).max(1.0),
            h: (y2 - y1).max(1.0),
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn normalized(&self) -> Self {
        let mut r = *self;
        if r.w < 0.0 {
            r.x += r.w;
            r.w = -r.w;
        }
        if r.h < 0.0 {
            r.y += r.h;
            r.h = -r.h;
        }
        r
    }

    pub fn clamp_to_image(&self, img_w: f32, img_h: f32) -> Self {
        let r = self.normalized();
        let x1 = r.x.clamp(0.0, img_w);
        let y1 = r.y.clamp(0.0, img_h);
        let x2 = r.right().clamp(0.0, img_w);
        let y2 = r.bottom().clamp(0.0, img_h);
        Self {
            x: x1,
            y: y1,
            w: (x2 - x1).max(1.0),
            h: (y2 - y1).max(1.0),
        }
    }

    pub fn contains(&self, p: PointF, pad: f32) -> bool {
        p.x >= self.x - pad
            && p.x <= self.right() + pad
            && p.y >= self.y - pad
            && p.y <= self.bottom() + pad
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorMode {
    View,
    Annotate,
    Crop,
}

impl EditorMode {
    pub fn as_str(self) -> &'static str {
        match self {
            EditorMode::View => "view",
            EditorMode::Annotate => "annotate",
            EditorMode::Crop => "crop",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Select,
    RectBox,
    Arrow,
    Mosaic,
    Stroke,
    Text,
    /// P2-2: numbered badge — a click drops a solid colored disc with a contrasting white
    /// ring and an auto-incrementing centered number (1, 2, 3…).
    Callout,
}

impl ToolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolKind::Select => "select",
            ToolKind::RectBox => "box",
            ToolKind::Arrow => "arrow",
            ToolKind::Mosaic => "mosaic",
            ToolKind::Stroke => "stroke",
            ToolKind::Text => "text",
            ToolKind::Callout => "callout",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "select" => ToolKind::Select,
            "arrow" => ToolKind::Arrow,
            "mosaic" => ToolKind::Mosaic,
            "stroke" => ToolKind::Stroke,
            "text" => ToolKind::Text,
            "callout" => ToolKind::Callout,
            _ => ToolKind::RectBox,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxShape {
    Rounded,
    Sharp,
    Ellipse,
}

impl BoxShape {
    pub fn as_str(self) -> &'static str {
        match self {
            BoxShape::Rounded => "rounded",
            BoxShape::Sharp => "sharp",
            BoxShape::Ellipse => "ellipse",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "sharp" => BoxShape::Sharp,
            "ellipse" => BoxShape::Ellipse,
            _ => BoxShape::Rounded,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MosaicMode {
    Pixelate,
    Blur,
}

impl MosaicMode {
    pub fn as_str(self) -> &'static str {
        match self {
            MosaicMode::Pixelate => "pixel",
            MosaicMode::Blur => "blur",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "blur" => MosaicMode::Blur,
            _ => MosaicMode::Pixelate,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeVariant {
    Freehand,
    StraightLine,
    Highlighter,
}

impl StrokeVariant {
    pub fn as_str(self) -> &'static str {
        match self {
            StrokeVariant::Freehand => "freehand",
            StrokeVariant::StraightLine => "line",
            StrokeVariant::Highlighter => "highlighter",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "line" => StrokeVariant::StraightLine,
            "highlighter" => StrokeVariant::Highlighter,
            _ => StrokeVariant::Freehand,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropAspect {
    Free,
    Ratio16x9,
    Ratio4x3,
    Ratio1x1,
}

impl CropAspect {
    pub fn as_str(self) -> &'static str {
        match self {
            CropAspect::Free => "free",
            CropAspect::Ratio16x9 => "16:9",
            CropAspect::Ratio4x3 => "4:3",
            CropAspect::Ratio1x1 => "1:1",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "16:9" => CropAspect::Ratio16x9,
            "4:3" => CropAspect::Ratio4x3,
            "1:1" => CropAspect::Ratio1x1,
            _ => CropAspect::Free,
        }
    }
    pub fn ratio(self) -> Option<f32> {
        match self {
            CropAspect::Free => None,
            CropAspect::Ratio16x9 => Some(16.0 / 9.0),
            CropAspect::Ratio4x3 => Some(4.0 / 3.0),
            CropAspect::Ratio1x1 => Some(1.0),
        }
    }
}

/// P2-2: text font size is fully decoupled from `stroke_width`. The property bar steps
/// through `FONT_SIZE_MIN..=FONT_SIZE_MAX` by `FONT_SIZE_STEP` (`- 24px +`), default 24px.
pub const FONT_SIZE_MIN: f32 = 20.0;
pub const FONT_SIZE_MAX: f32 = 72.0;
pub const FONT_SIZE_STEP: f32 = 4.0;
pub const FONT_SIZE_DEFAULT: f32 = 24.0;
/// P2-2: callout badge radius (image px) — default / clamp bounds and the three presets
/// (小 / 中 / 大) shown as chips in the property bar while the Callout tool is active.
pub const CALLOUT_RADIUS_DEFAULT: f32 = 28.0;
pub const CALLOUT_RADIUS_MIN: f32 = 8.0;
pub const CALLOUT_RADIUS_MAX: f32 = 512.0;
pub const CALLOUT_SIZE_PRESETS: [f32; 3] = [20.0, 28.0, 38.0];

/// White contrast ring drawn around a callout disc, in image px. It scales gently with the
/// disc and never drops below 2px, so the badge stays legible on both white screenshots
/// and pitch-black photos.
pub fn callout_outline(radius: f32) -> f32 {
    (radius.max(1.0) * 0.12).clamp(2.0, 4.5)
}

/// Snaps an arbitrary requested font size onto the `FONT_SIZE_MIN..=FONT_SIZE_MAX`
/// stepper grid (20, 24, 28 … 72) so the host and the `− 24px +` stepper always agree on
/// a value, even for a hand-crafted message.
pub fn snap_font_size(size: f32) -> f32 {
    let clamped = size.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
    let steps = ((clamped - FONT_SIZE_MIN) / FONT_SIZE_STEP).round();
    (FONT_SIZE_MIN + steps * FONT_SIZE_STEP).clamp(FONT_SIZE_MIN, FONT_SIZE_MAX)
}

/// Font size for the centered number inside a callout disc: a single digit nearly fills
/// the disc, two digits shrink a little, three or more shrink further so the number always
/// stays inside the colored area.
pub fn callout_number_font_size(radius: f32, number: u32) -> f32 {
    let k = match number.to_string().len() {
        1 => 1.10,
        2 => 0.95,
        3 => 0.72,
        _ => 0.56,
    };
    (radius.max(1.0) * k).max(8.0)
}

#[derive(Clone, Copy, Debug)]
pub struct ToolStyle {
    /// 0xRRGGBB
    pub color_rgb: u32,
    pub stroke_width: f32,
    pub box_shape: BoxShape,
    pub mosaic_mode: MosaicMode,
    pub mosaic_size: f32,
    pub stroke_variant: StrokeVariant,
    /// Text font size (image px) — independent from `stroke_width` (P2-2).
    pub font_size: f32,
    /// `None` = transparent background (default); `Some(0xRRGGBB)` = solid/translucent pill background
    pub text_bg_rgb: Option<u32>,
    /// P2-2: radius (image px) of a newly placed callout badge.
    pub callout_radius: f32,
}

impl Default for ToolStyle {
    fn default() -> Self {
        Self {
            color_rgb: 0xF43F5E,
            stroke_width: 4.0,
            box_shape: BoxShape::Rounded,
            mosaic_mode: MosaicMode::Pixelate,
            mosaic_size: 14.0,
            stroke_variant: StrokeVariant::Freehand,
            font_size: FONT_SIZE_DEFAULT,
            text_bg_rgb: None,
            callout_radius: CALLOUT_RADIUS_DEFAULT,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AnnotationKind {
    RectBox {
        rect: RectF,
        shape: BoxShape,
        color_rgb: u32,
        stroke_width: f32,
    },
    Arrow {
        start: PointF,
        end: PointF,
        color_rgb: u32,
        stroke_width: f32,
    },
    Mosaic {
        rect: RectF,
        mode: MosaicMode,
        block_size: f32,
    },
    Stroke {
        points: Vec<PointF>,
        color_rgb: u32,
        stroke_width: f32,
        highlighter: bool,
    },
    Text {
        pos: PointF,
        content: String,
        color_rgb: u32,
        font_size: f32,
        bg_rgb: Option<u32>,
    },
    /// P2-2: numbered badge — solid colored disc with a contrasting white ring and the
    /// number centered in white. `number` is assigned from `next_callout_number()` at
    /// placement time (max existing + 1), so undo / delete / a fresh document naturally
    /// roll the sequence back.
    Callout {
        center: PointF,
        radius: f32,
        color_rgb: u32,
        number: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationItem {
    pub id: u64,
    pub kind: AnnotationKind,
}

impl AnnotationItem {
    pub fn bounding_box(&self) -> RectF {
        match &self.kind {
            AnnotationKind::RectBox { rect, .. } | AnnotationKind::Mosaic { rect, .. } => *rect,
            AnnotationKind::Arrow { start, end, .. } => RectF::from_points(*start, *end),
            AnnotationKind::Stroke { points, .. } => {
                if points.is_empty() {
                    return RectF::default();
                }
                let mut min_x = f32::MAX;
                let mut min_y = f32::MAX;
                let mut max_x = f32::MIN;
                let mut max_y = f32::MIN;
                for p in points {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                RectF {
                    x: min_x,
                    y: min_y,
                    w: (max_x - min_x).max(4.0),
                    h: (max_y - min_y).max(4.0),
                }
            }
            AnnotationKind::Text {
                pos,
                content,
                font_size,
                ..
            } => {
                let lines: Vec<&str> = content.lines().collect();
                let line_count = lines.len().max(1) as f32;
                let max_chars = lines
                    .iter()
                    .map(|l| {
                        l.chars()
                            .map(|c| if c.is_ascii() { 0.62 } else { 1.05 })
                            .sum::<f32>()
                    })
                    .fold(2.0f32, f32::max);
                RectF {
                    x: pos.x,
                    y: pos.y,
                    w: (max_chars * font_size + 24.0).max(48.0),
                    h: (line_count * font_size * 1.32 + 14.0).max(30.0),
                }
            }
            AnnotationKind::Callout { center, radius, .. } => {
                // The white contrast ring sits outside the colored disc, so the box (and
                // the selection outline drawn around it) wraps disc + ring.
                let r = radius.max(1.0) + callout_outline(*radius);
                RectF {
                    x: center.x - r,
                    y: center.y - r,
                    w: r * 2.0,
                    h: r * 2.0,
                }
            }
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match &mut self.kind {
            AnnotationKind::RectBox { rect, .. } | AnnotationKind::Mosaic { rect, .. } => {
                rect.x += dx;
                rect.y += dy;
            }
            AnnotationKind::Arrow { start, end, .. } => {
                start.x += dx;
                start.y += dy;
                end.x += dx;
                end.y += dy;
            }
            AnnotationKind::Stroke { points, .. } => {
                for p in points {
                    p.x += dx;
                    p.y += dy;
                }
            }
            AnnotationKind::Text { pos, .. } => {
                pos.x += dx;
                pos.y += dy;
            }
            AnnotationKind::Callout { center, .. } => {
                center.x += dx;
                center.y += dy;
            }
        }
    }

    pub fn apply_handle_drag(&mut self, handle: HandleKind, pt: PointF) {
        match (&mut self.kind, handle) {
            (AnnotationKind::Arrow { start, .. }, HandleKind::ArrowStart) => *start = pt,
            (AnnotationKind::Arrow { end, .. }, HandleKind::ArrowEnd) => *end = pt,
            (AnnotationKind::Callout { center, radius, .. }, h) => {
                // Any corner handle resizes the badge: the new radius is the larger axis
                // distance from the center, minus the white contrast ring that sits outside
                // the colored disc (the same geometry `bounding_box`/`handles` report).
                if matches!(
                    h,
                    HandleKind::TopLeft
                        | HandleKind::TopRight
                        | HandleKind::BottomLeft
                        | HandleKind::BottomRight
                ) {
                    let reach = (pt.x - center.x).abs().max((pt.y - center.y).abs());
                    *radius = (reach - callout_outline(*radius))
                        .clamp(CALLOUT_RADIUS_MIN, CALLOUT_RADIUS_MAX);
                }
            }
            (AnnotationKind::RectBox { rect, .. } | AnnotationKind::Mosaic { rect, .. }, h) => {
                let mut x1 = rect.x;
                let mut y1 = rect.y;
                let mut x2 = rect.right();
                let mut y2 = rect.bottom();
                match h {
                    HandleKind::TopLeft => {
                        x1 = pt.x;
                        y1 = pt.y;
                    }
                    HandleKind::TopRight => {
                        x2 = pt.x;
                        y1 = pt.y;
                    }
                    HandleKind::BottomLeft => {
                        x1 = pt.x;
                        y2 = pt.y;
                    }
                    HandleKind::BottomRight => {
                        x2 = pt.x;
                        y2 = pt.y;
                    }
                    HandleKind::Top => {
                        y1 = pt.y;
                    }
                    HandleKind::Bottom => {
                        y2 = pt.y;
                    }
                    HandleKind::Left => {
                        x1 = pt.x;
                    }
                    HandleKind::Right => {
                        x2 = pt.x;
                    }
                    _ => {}
                }
                *rect = RectF::from_points(PointF { x: x1, y: y1 }, PointF { x: x2, y: y2 });
            }
            _ => {}
        }
    }

    pub fn handles(&self) -> Vec<(HandleKind, PointF)> {
        match &self.kind {
            AnnotationKind::Arrow { start, end, .. } => vec![
                (HandleKind::ArrowStart, *start),
                (HandleKind::ArrowEnd, *end),
            ],
            AnnotationKind::RectBox { rect, .. } | AnnotationKind::Mosaic { rect, .. } => {
                let mx = rect.x + rect.w * 0.5;
                let my = rect.y + rect.h * 0.5;
                vec![
                    (
                        HandleKind::TopLeft,
                        PointF {
                            x: rect.x,
                            y: rect.y,
                        },
                    ),
                    (
                        HandleKind::TopRight,
                        PointF {
                            x: rect.right(),
                            y: rect.y,
                        },
                    ),
                    (
                        HandleKind::BottomLeft,
                        PointF {
                            x: rect.x,
                            y: rect.bottom(),
                        },
                    ),
                    (
                        HandleKind::BottomRight,
                        PointF {
                            x: rect.right(),
                            y: rect.bottom(),
                        },
                    ),
                    (HandleKind::Top, PointF { x: mx, y: rect.y }),
                    (
                        HandleKind::Bottom,
                        PointF {
                            x: mx,
                            y: rect.bottom(),
                        },
                    ),
                    (HandleKind::Left, PointF { x: rect.x, y: my }),
                    (
                        HandleKind::Right,
                        PointF {
                            x: rect.right(),
                            y: my,
                        },
                    ),
                ]
            }
            AnnotationKind::Callout { .. } => {
                let bb = self.bounding_box();
                vec![
                    (HandleKind::TopLeft, PointF { x: bb.x, y: bb.y }),
                    (
                        HandleKind::TopRight,
                        PointF {
                            x: bb.right(),
                            y: bb.y,
                        },
                    ),
                    (
                        HandleKind::BottomLeft,
                        PointF {
                            x: bb.x,
                            y: bb.bottom(),
                        },
                    ),
                    (
                        HandleKind::BottomRight,
                        PointF {
                            x: bb.right(),
                            y: bb.bottom(),
                        },
                    ),
                ]
            }
            _ => Vec::new(),
        }
    }

    pub fn hit_test(&self, pt: PointF, tol: f32) -> bool {
        match &self.kind {
            AnnotationKind::RectBox {
                rect,
                shape,
                stroke_width,
                ..
            } => {
                let pad = tol.max(*stroke_width * 0.6 + 6.0);
                if !rect.contains(pt, pad) {
                    return false;
                }
                // Allow clicking anywhere near the outline OR inside small boxes
                match shape {
                    BoxShape::Ellipse => {
                        let rx = (rect.w * 0.5).max(1.0);
                        let ry = (rect.h * 0.5).max(1.0);
                        let nx = (pt.x - (rect.x + rx)) / rx;
                        let ny = (pt.y - (rect.y + ry)) / ry;
                        let d = (nx * nx + ny * ny).sqrt();
                        (d - 1.0).abs() * rx.min(ry) <= pad || rect.w.min(rect.h) < 40.0
                    }
                    _ => {
                        let inner = RectF {
                            x: rect.x + pad,
                            y: rect.y + pad,
                            w: (rect.w - pad * 2.0).max(0.0),
                            h: (rect.h - pad * 2.0).max(0.0),
                        };
                        !inner.contains(pt, 0.0) || rect.w.min(rect.h) < 40.0
                    }
                }
            }
            AnnotationKind::Mosaic { rect, .. } => rect.contains(pt, tol * 0.5),
            AnnotationKind::Text { .. } => self.bounding_box().contains(pt, tol * 0.5),
            AnnotationKind::Arrow {
                start,
                end,
                stroke_width,
                ..
            } => dist_point_to_segment(pt, *start, *end) <= tol.max(*stroke_width + 6.0),
            AnnotationKind::Stroke {
                points,
                stroke_width,
                ..
            } => {
                let th = tol.max(*stroke_width + 6.0);
                points
                    .windows(2)
                    .any(|w| dist_point_to_segment(pt, w[0], w[1]) <= th)
            }
            AnnotationKind::Callout { center, radius, .. } => {
                // Anywhere on the colored disc or its white ring counts as a hit, plus a
                // small pointer tolerance so a badge is easy to grab at any zoom.
                let reach = radius.max(1.0) + callout_outline(*radius) + tol.max(4.0) * 0.5;
                let dx = pt.x - center.x;
                let dy = pt.y - center.y;
                dx * dx + dy * dy <= reach * reach
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleKind {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Top,
    Bottom,
    Left,
    Right,
    ArrowStart,
    ArrowEnd,
}

#[derive(Clone, Debug)]
struct DocSnapshot {
    items: Vec<AnnotationItem>,
    crop: Option<RectF>,
    flip_h: bool,
    rotation_quarter: u8,
}

#[derive(Clone, Debug)]
struct SavedCheckpoint {
    items: Vec<AnnotationItem>,
    crop: Option<RectF>,
    flip_h: bool,
    rotation_quarter: u8,
}

#[derive(Clone, Debug)]
pub struct AnnotationDocument {
    pub items: Vec<AnnotationItem>,
    pub selected_id: Option<u64>,
    pub crop: Option<RectF>,
    pub flip_h: bool,
    pub rotation_quarter: u8,
    /// True when the document has unsaved pixel composition (e.g. interactive drag-stitch).
    pub unsaved_canvas: bool,
    pub dirty: bool,
    saved: SavedCheckpoint,
    next_id: u64,
    undo_stack: Vec<DocSnapshot>,
    redo_stack: Vec<DocSnapshot>,
}

impl Default for AnnotationDocument {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            selected_id: None,
            crop: None,
            flip_h: false,
            rotation_quarter: 0,
            unsaved_canvas: false,
            dirty: false,
            saved: SavedCheckpoint {
                items: Vec::new(),
                crop: None,
                flip_h: false,
                rotation_quarter: 0,
            },
            next_id: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }
}

impl AnnotationDocument {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// True when the document differs from its last saved checkpoint.
    pub fn has_unsaved_edits(&self) -> bool {
        self.unsaved_canvas
            || self.items != self.saved.items
            || self.crop != self.saved.crop
            || self.flip_h != self.saved.flip_h
            || self.rotation_quarter != self.saved.rotation_quarter
    }

    /// Translates all existing annotations (and undo/redo snapshots) by `(dx, dy)` when the
    /// underlying canvas expands on the top or left during an edge stitch.
    pub fn shift_for_canvas_offset(&mut self, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        for item in &mut self.items {
            item.translate(dx, dy);
        }
        if let Some(c) = &mut self.crop {
            c.x += dx;
            c.y += dy;
        }
        for snap in &mut self.undo_stack {
            for item in &mut snap.items {
                item.translate(dx, dy);
            }
            if let Some(c) = &mut snap.crop {
                c.x += dx;
                c.y += dy;
            }
        }
        for snap in &mut self.redo_stack {
            for item in &mut snap.items {
                item.translate(dx, dy);
            }
            if let Some(c) = &mut snap.crop {
                c.x += dx;
                c.y += dy;
            }
        }
    }

    /// True when an annotation, crop or transform needs to be composed.
    pub fn has_edits(&self) -> bool {
        !self.items.is_empty() || self.crop.is_some() || self.flip_h || self.rotation_quarter != 0
    }

    /// View mode: rotate 90° clockwise as a non-destructive viewing adjustment.
    /// Never pushes undo history and never dirties the document.
    pub fn rotate_view_cw(&mut self) {
        self.rotation_quarter = (self.rotation_quarter + 1) % 4;
        self.saved.flip_h = self.flip_h;
        self.saved.rotation_quarter = self.rotation_quarter;
        self.dirty = self.has_unsaved_edits();
    }

    /// View mode: horizontal flip as a non-destructive viewing adjustment.
    /// Never pushes undo history and never dirties the document.
    pub fn flip_view_h(&mut self) {
        self.flip_h = !self.flip_h;
        self.saved.flip_h = self.flip_h;
        self.saved.rotation_quarter = self.rotation_quarter;
        self.dirty = self.has_unsaved_edits();
    }

    /// Edit modes (Annotate / Crop): rotate 90° clockwise as an undoable document edit.
    pub fn rotate_edit_cw(&mut self) {
        self.push_undo_snapshot();
        self.rotation_quarter = (self.rotation_quarter + 1) % 4;
        self.dirty = self.has_unsaved_edits();
    }

    /// Edit modes (Annotate / Crop): horizontal flip as an undoable document edit.
    pub fn flip_edit_h(&mut self) {
        self.push_undo_snapshot();
        self.flip_h = !self.flip_h;
        self.dirty = self.has_unsaved_edits();
    }

    /// Marks the current state as saved: clears dirty and re-baselines the view transforms.
    pub fn mark_saved(&mut self) {
        self.saved = SavedCheckpoint {
            items: self.items.clone(),
            crop: self.crop,
            flip_h: self.flip_h,
            rotation_quarter: self.rotation_quarter,
        };
        self.unsaved_canvas = false;
        self.dirty = false;
    }

    pub fn push_undo_snapshot(&mut self) {
        self.undo_stack.push(DocSnapshot {
            items: self.items.clone(),
            crop: self.crop,
            flip_h: self.flip_h,
            rotation_quarter: self.rotation_quarter,
        });
        if self.undo_stack.len() > 80 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(DocSnapshot {
            items: self.items.clone(),
            crop: self.crop,
            flip_h: self.flip_h,
            rotation_quarter: self.rotation_quarter,
        });
        self.items = snap.items;
        self.crop = snap.crop;
        self.flip_h = snap.flip_h;
        self.rotation_quarter = snap.rotation_quarter;
        self.selected_id = None;
        self.dirty = self.has_unsaved_edits();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snap) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(DocSnapshot {
            items: self.items.clone(),
            crop: self.crop,
            flip_h: self.flip_h,
            rotation_quarter: self.rotation_quarter,
        });
        self.items = snap.items;
        self.crop = snap.crop;
        self.flip_h = snap.flip_h;
        self.rotation_quarter = snap.rotation_quarter;
        self.selected_id = None;
        self.dirty = self.has_unsaved_edits();
        true
    }

    pub fn add_item(&mut self, kind: AnnotationKind) -> u64 {
        self.push_undo_snapshot();
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(AnnotationItem { id, kind });
        self.selected_id = Some(id);
        self.dirty = self.has_unsaved_edits();
        id
    }

    /// Updates an existing text annotation. Returns `false` when the item is missing,
    /// is not text, or already contains `text`; a no-op never pushes undo or clears redo.
    pub fn set_text_content(&mut self, id: u64, text: String) -> bool {
        let Some(idx) = self.items.iter().position(|item| item.id == id) else {
            return false;
        };
        let differs = matches!(
            &self.items[idx].kind,
            AnnotationKind::Text { content, .. } if *content != text
        );
        if !differs {
            return false;
        }
        self.push_undo_snapshot();
        if let AnnotationKind::Text { content, .. } = &mut self.items[idx].kind {
            *content = text;
        }
        self.dirty = self.has_unsaved_edits();
        true
    }

    /// True when an in-place save would write the same pixels as the last saved
    /// checkpoint. Untouched images skip the full composite/encode pass.
    pub fn is_clean_checkpoint(&self) -> bool {
        !self.has_unsaved_edits()
    }

    /// P2-2: next number for a callout badge — the highest number currently in the
    /// document plus one (1 when there is none). No separate counter is stored, so undo,
    /// delete and a fresh/cleared document roll the sequence back automatically.
    pub fn next_callout_number(&self) -> u32 {
        self.items
            .iter()
            .filter_map(|it| match &it.kind {
                AnnotationKind::Callout { number, .. } => Some(*number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    /// P2-2: drops a new numbered callout badge at `center` with the next free number.
    pub fn add_callout(&mut self, center: PointF, radius: f32, color_rgb: u32) -> u64 {
        let number = self.next_callout_number();
        self.add_item(AnnotationKind::Callout {
            center,
            radius: radius.clamp(CALLOUT_RADIUS_MIN, CALLOUT_RADIUS_MAX),
            color_rgb: color_rgb & 0x00FF_FFFF,
            number,
        })
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some(sel) = self.selected_id else {
            return false;
        };
        if let Some(idx) = self.items.iter().position(|it| it.id == sel) {
            self.push_undo_snapshot();
            self.items.remove(idx);
            self.selected_id = None;
            self.dirty = self.has_unsaved_edits();
            return true;
        }
        false
    }

    pub fn hit_test_handle(&self, pt: PointF, tol: f32) -> Option<(u64, HandleKind)> {
        let sel = self.selected_id?;
        let item = self.items.iter().find(|it| it.id == sel)?;
        for (hk, hp) in item.handles() {
            let dx = pt.x - hp.x;
            let dy = pt.y - hp.y;
            if (dx * dx + dy * dy).sqrt() <= tol {
                return Some((sel, hk));
            }
        }
        None
    }

    pub fn hit_test_item(&self, pt: PointF, tol: f32) -> Option<u64> {
        // Iterate top-to-bottom (reverse Z-order)
        self.items
            .iter()
            .rev()
            .find(|it| it.hit_test(pt, tol))
            .map(|it| it.id)
    }

    /// P2-2: applies ONE property to the selected annotation. `edit` returns `true` only
    /// when it really changed a field, so an unrelated toolbar click never clobbers the
    /// other properties of the selected item (e.g. recoloring a text must not reset its
    /// font size) and never pushes a no-op undo entry.
    fn edit_selected<F: Fn(&mut AnnotationKind) -> bool>(&mut self, edit: F) -> bool {
        let Some(sel) = self.selected_id else {
            return false;
        };
        let Some(idx) = self.items.iter().position(|i| i.id == sel) else {
            return false;
        };
        let mut probe = self.items[idx].kind.clone();
        if !edit(&mut probe) {
            return false;
        }
        self.push_undo_snapshot();
        edit(&mut self.items[idx].kind);
        self.dirty = self.has_unsaved_edits();
        true
    }

    /// P2-2: live color change for the selected annotation (any kind that has a color).
    pub fn apply_color_to_selected(&mut self, rgb: u32) -> bool {
        let rgb = rgb & 0x00FF_FFFF;
        self.edit_selected(|kind| {
            let slot = match kind {
                AnnotationKind::RectBox { color_rgb, .. }
                | AnnotationKind::Arrow { color_rgb, .. }
                | AnnotationKind::Stroke { color_rgb, .. }
                | AnnotationKind::Text { color_rgb, .. }
                | AnnotationKind::Callout { color_rgb, .. } => Some(color_rgb),
                AnnotationKind::Mosaic { .. } => None,
            };
            match slot {
                Some(c) if *c != rgb => {
                    *c = rgb;
                    true
                }
                _ => false,
            }
        })
    }

    /// P2-2: stroke width for the selected outline/stroke item; mosaic items follow the
    /// same chips through `mosaic_block` (pixel block size). Text is deliberately NOT
    /// touched: its `font_size` is an independent property.
    pub fn apply_stroke_width_to_selected(&mut self, width: f32, mosaic_block: f32) -> bool {
        self.edit_selected(|kind| match kind {
            AnnotationKind::RectBox { stroke_width, .. }
            | AnnotationKind::Arrow { stroke_width, .. }
            | AnnotationKind::Stroke { stroke_width, .. } => {
                if *stroke_width == width {
                    false
                } else {
                    *stroke_width = width;
                    true
                }
            }
            AnnotationKind::Mosaic { block_size, .. } => {
                if *block_size == mosaic_block {
                    false
                } else {
                    *block_size = mosaic_block;
                    true
                }
            }
            AnnotationKind::Text { .. } | AnnotationKind::Callout { .. } => false,
        })
    }

    pub fn apply_box_shape_to_selected(&mut self, shape: BoxShape) -> bool {
        self.edit_selected(|kind| match kind {
            AnnotationKind::RectBox { shape: cur, .. } if *cur != shape => {
                *cur = shape;
                true
            }
            _ => false,
        })
    }

    pub fn apply_mosaic_mode_to_selected(&mut self, mode: MosaicMode) -> bool {
        self.edit_selected(|kind| match kind {
            AnnotationKind::Mosaic { mode: cur, .. } if *cur != mode => {
                *cur = mode;
                true
            }
            _ => false,
        })
    }

    pub fn apply_stroke_variant_to_selected(&mut self, variant: StrokeVariant) -> bool {
        let highlighter = variant == StrokeVariant::Highlighter;
        self.edit_selected(|kind| match kind {
            AnnotationKind::Stroke {
                highlighter: cur, ..
            } if *cur != highlighter => {
                *cur = highlighter;
                true
            }
            _ => false,
        })
    }

    pub fn apply_text_bg_to_selected(&mut self, bg: Option<u32>) -> bool {
        let bg = bg.map(|c| c & 0x00FF_FFFF);
        self.edit_selected(|kind| match kind {
            AnnotationKind::Text { bg_rgb, .. } if *bg_rgb != bg => {
                *bg_rgb = bg;
                true
            }
            _ => false,
        })
    }

    /// P2-2: independent font size for the selected text annotation.
    pub fn apply_font_size_to_selected(&mut self, font_size: f32) -> bool {
        let font_size = snap_font_size(font_size);
        self.edit_selected(|kind| match kind {
            AnnotationKind::Text { font_size: cur, .. } if *cur != font_size => {
                *cur = font_size;
                true
            }
            _ => false,
        })
    }

    /// P2-2: badge size (radius, image px) for the selected callout annotation.
    pub fn apply_callout_radius_to_selected(&mut self, radius: f32) -> bool {
        let radius = radius.clamp(CALLOUT_RADIUS_MIN, CALLOUT_RADIUS_MAX);
        self.edit_selected(|kind| match kind {
            AnnotationKind::Callout { radius: cur, .. } if *cur != radius => {
                *cur = radius;
                true
            }
            _ => false,
        })
    }
}

fn dist_point_to_segment(p: PointF, a: PointF, b: PointF) -> f32 {
    let vx = b.x - a.x;
    let vy = b.y - a.y;
    let len2 = vx * vx + vy * vy;
    if len2 < 1e-4 {
        return ((p.x - a.x).powi(2) + (p.y - a.y).powi(2)).sqrt();
    }
    let t = (((p.x - a.x) * vx + (p.y - a.y) * vy) / len2).clamp(0.0, 1.0);
    let proj_x = a.x + t * vx;
    let proj_y = a.y + t * vy;
    ((p.x - proj_x).powi(2) + (p.y - proj_y).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_undo_redo_and_hit_test() {
        let mut doc = AnnotationDocument::default();
        let id = doc.add_item(AnnotationKind::RectBox {
            rect: RectF {
                x: 100.0,
                y: 100.0,
                w: 200.0,
                h: 120.0,
            },
            shape: BoxShape::Rounded,
            color_rgb: 0xF43F5E,
            stroke_width: 4.0,
        });
        assert!(doc.dirty);
        assert_eq!(
            doc.hit_test_item(PointF { x: 102.0, y: 150.0 }, 10.0),
            Some(id)
        );
        assert_eq!(doc.hit_test_item(PointF { x: 200.0, y: 160.0 }, 10.0), None);
        assert!(doc
            .hit_test_handle(PointF { x: 100.0, y: 100.0 }, 12.0)
            .is_some());

        assert!(doc.undo());
        assert!(doc.items.is_empty());
        assert!(
            !doc.dirty,
            "undoing the only annotation returns to a clean document"
        );
        assert!(doc.redo());
        assert_eq!(doc.items.len(), 1);
        assert!(doc.dirty, "redo re-applies the edit");
    }

    fn sample_box() -> AnnotationKind {
        AnnotationKind::RectBox {
            rect: RectF {
                x: 10.0,
                y: 10.0,
                w: 40.0,
                h: 30.0,
            },
            shape: BoxShape::Rounded,
            color_rgb: 0xF43F5E,
            stroke_width: 4.0,
        }
    }

    #[test]
    fn view_mode_rotation_and_flip_never_dirty_but_edit_mode_does() {
        let mut doc = AnnotationDocument::default();

        // View mode: rotation and flip are pure viewing adjustments.
        for _ in 0..4 {
            doc.rotate_view_cw();
        }
        assert_eq!(
            doc.rotation_quarter, 0,
            "four view rotations are a full turn"
        );
        doc.rotate_view_cw();
        doc.flip_view_h();
        assert_eq!((doc.rotation_quarter, doc.flip_h), (1, true));
        assert!(!doc.dirty);
        assert!(!doc.has_unsaved_edits());
        assert!(
            !doc.can_undo(),
            "view adjustments must not push undo history"
        );

        // Edit mode: rotation is an undoable document edit and marks the doc dirty.
        doc.rotate_edit_cw();
        assert_eq!(doc.rotation_quarter, 2);
        assert!(doc.dirty);
        assert!(doc.can_undo());
        assert!(doc.undo());
        assert_eq!(
            doc.rotation_quarter, 1,
            "undo reverts only the edit rotation"
        );
        assert!(doc.flip_h, "the view-only flip is left alone");
        assert!(!doc.dirty, "back at the view baseline -> clean again");
        assert!(doc.redo());
        assert!(doc.dirty, "redo re-applies the edit rotation");

        // Flip as an edit behaves the same way.
        let mut doc2 = AnnotationDocument::default();
        doc2.flip_view_h();
        assert!(doc2.flip_h && !doc2.dirty && !doc2.can_undo());
        doc2.flip_edit_h();
        assert!(!doc2.flip_h);
        assert!(
            doc2.dirty,
            "flipping back away from the baseline is still an edit"
        );
        assert!(doc2.undo());
        assert!(doc2.flip_h);
        assert!(!doc2.dirty);
    }

    #[test]
    fn undoing_an_annotation_after_a_view_rotation_returns_to_clean() {
        let mut doc = AnnotationDocument::default();
        doc.rotate_view_cw();
        doc.rotate_view_cw();
        doc.add_item(sample_box());
        assert!(doc.dirty);

        assert!(doc.undo());
        assert!(doc.items.is_empty());
        assert_eq!(
            doc.rotation_quarter, 2,
            "undo must not roll back the view rotation"
        );
        assert!(
            !doc.dirty,
            "no edits left -> clean even though rotation != 0"
        );
    }

    #[test]
    fn mark_saved_rebaselines_view_transforms() {
        let mut doc = AnnotationDocument::default();
        doc.rotate_edit_cw();
        assert!(doc.dirty);
        doc.mark_saved();
        assert!(!doc.dirty);
        // After saving, the same rotation is part of the clean baseline.
        doc.rotate_edit_cw();
        assert!(doc.dirty);
        assert!(doc.undo());
        assert!(!doc.dirty);
    }

    #[test]
    fn save_checkpoint_tracks_annotation_undo_and_redo() {
        let mut doc = AnnotationDocument::default();
        doc.add_item(sample_box());
        assert!(doc.dirty && doc.has_edits());
        doc.mark_saved();
        assert!(!doc.dirty && !doc.has_unsaved_edits());
        assert!(
            doc.has_edits(),
            "saved pixels still need composing for copy"
        );

        assert!(doc.undo());
        assert!(doc.items.is_empty());
        assert!(doc.dirty, "undoing past the saved state is unsaved again");
        assert!(!doc.has_edits());

        assert!(doc.redo());
        assert_eq!(doc.items.len(), 1);
        assert!(!doc.dirty, "redo back to the saved state is clean");
        assert!(doc.has_edits());
    }

    #[test]
    fn save_checkpoint_tracks_crop_and_transform_undo_and_redo() {
        let mut doc = AnnotationDocument::default();
        doc.push_undo_snapshot();
        doc.crop = Some(RectF {
            x: 4.0,
            y: 6.0,
            w: 80.0,
            h: 60.0,
        });
        doc.rotate_edit_cw();
        doc.dirty = doc.has_unsaved_edits();
        doc.mark_saved();
        assert!(!doc.dirty);
        assert!(doc.has_edits());

        assert!(doc.undo());
        assert_eq!(
            doc.crop,
            Some(RectF {
                x: 4.0,
                y: 6.0,
                w: 80.0,
                h: 60.0,
            })
        );
        assert_eq!(doc.rotation_quarter, 0);
        assert!(
            doc.dirty,
            "crop saved, rotation undone -> differs from checkpoint"
        );
        assert!(doc.has_edits());

        assert!(doc.redo());
        assert_eq!(doc.rotation_quarter, 1);
        assert!(!doc.dirty, "redo returns to the exact saved checkpoint");
    }

    #[test]
    fn view_adjustments_after_save_never_dirty_the_checkpoint() {
        let mut doc = AnnotationDocument::default();
        doc.add_item(sample_box());
        doc.mark_saved();
        doc.rotate_view_cw();
        doc.flip_view_h();
        assert!(!doc.dirty);
        assert!(!doc.has_unsaved_edits());
        assert!(
            doc.has_edits(),
            "view transforms still participate in copy/save output"
        );
    }

    #[test]
    fn noop_save_and_text_edit_keep_redo_history() {
        let mut doc = AnnotationDocument::default();
        let id = doc.add_item(AnnotationKind::Text {
            pos: PointF { x: 10.0, y: 10.0 },
            content: "原文字".to_string(),
            color_rgb: 0xFFFFFF,
            font_size: 28.0,
            bg_rgb: None,
        });
        assert!(!doc.is_clean_checkpoint());
        doc.mark_saved();
        assert!(doc.is_clean_checkpoint());

        assert!(doc.set_text_content(id, "新文字".to_string()));
        assert!(doc.undo());
        assert!(doc.can_redo());
        assert!(!doc.set_text_content(id, "原文字".to_string()));
        assert!(doc.can_redo(), "a no-op text commit must not clear redo");

        assert!(doc.redo());
        assert!(!doc.set_text_content(id, "新文字".to_string()));
        assert!(doc.has_unsaved_edits());
        assert!(!doc.is_clean_checkpoint());
        doc.mark_saved();
        assert!(doc.is_clean_checkpoint());
    }

    // -------------------------------------------------------------------------------------
    // P2-2: numbered callout badges + independent text font size
    // -------------------------------------------------------------------------------------

    fn callout_number_of(doc: &AnnotationDocument, id: u64) -> u32 {
        match &doc.items.iter().find(|i| i.id == id).expect("item").kind {
            AnnotationKind::Callout { number, .. } => *number,
            other => panic!("expected callout, got {other:?}"),
        }
    }

    #[test]
    fn callout_tool_kind_roundtrips_and_style_defaults_are_independent() {
        assert_eq!(ToolKind::Callout.as_str(), "callout");
        assert_eq!(ToolKind::from_str("callout"), ToolKind::Callout);
        // Unknown names still fall back to the box tool.
        assert_eq!(ToolKind::from_str("nope"), ToolKind::RectBox);

        let style = ToolStyle::default();
        assert_eq!(style.font_size, FONT_SIZE_DEFAULT);
        assert_eq!(style.font_size, 24.0);
        assert_eq!(style.callout_radius, CALLOUT_RADIUS_DEFAULT);
        assert_eq!(style.callout_radius, 28.0);
        assert_eq!(CALLOUT_SIZE_PRESETS, [20.0, 28.0, 38.0]);
        // Text size lives in its own 20..=72 range, independent of the stroke width (4px default).
        assert_eq!(
            (FONT_SIZE_MIN, FONT_SIZE_MAX, FONT_SIZE_STEP),
            (20.0, 72.0, 4.0)
        );
        assert_eq!(style.stroke_width, 4.0);
        // Stepper grid: 20, 24, 28 … 72 — out-of-range values clamp onto the grid ends.
        assert_eq!(snap_font_size(24.0), 24.0);
        assert_eq!(snap_font_size(23.0), 24.0);
        assert_eq!(snap_font_size(20.0), 20.0);
        assert_eq!(snap_font_size(999.0), 72.0);
        assert_eq!(snap_font_size(-5.0), 20.0);
        assert_eq!(snap_font_size(70.0), 72.0);
        let mut prev = FONT_SIZE_MIN;
        let mut v = FONT_SIZE_MIN;
        while v < FONT_SIZE_MAX {
            v += FONT_SIZE_STEP;
            assert_eq!(snap_font_size(v), v);
            assert!(v > prev);
            prev = v;
        }
        assert_eq!(prev, FONT_SIZE_MAX);
    }

    #[test]
    fn callout_numbers_increment_from_document_max_and_roll_back() {
        let mut doc = AnnotationDocument::default();
        assert_eq!(doc.next_callout_number(), 1, "empty document starts at 1");

        let first = doc.add_callout(PointF { x: 100.0, y: 100.0 }, 28.0, 0xF43F5E);
        let second = doc.add_callout(PointF { x: 200.0, y: 100.0 }, 28.0, 0xF59E0B);
        let third = doc.add_callout(PointF { x: 300.0, y: 100.0 }, 28.0, 0x10B981);
        assert_eq!(callout_number_of(&doc, first), 1);
        assert_eq!(callout_number_of(&doc, second), 2);
        assert_eq!(callout_number_of(&doc, third), 3);
        assert_eq!(doc.next_callout_number(), 4);
        assert_eq!(
            doc.selected_id,
            Some(third),
            "a fresh badge is the selection"
        );

        // Undo removes #3 and the sequence rolls back: the next badge is #3 again.
        assert!(doc.undo());
        assert_eq!(doc.next_callout_number(), 3);
        let again = doc.add_callout(PointF { x: 320.0, y: 120.0 }, 28.0, 0xF43F5E);
        assert_eq!(callout_number_of(&doc, again), 3);

        // Deleting a middle badge (select + Delete) leaves the max at 3 -> next is 4.
        doc.selected_id = Some(second);
        assert!(doc.delete_selected());
        assert_eq!(doc.next_callout_number(), 4);
        // Undo brings #2 back with its number intact.
        assert!(doc.undo());
        assert_eq!(callout_number_of(&doc, second), 2);
        assert_eq!(doc.next_callout_number(), 4);

        // Redo the delete, then a fresh document resets to 1.
        assert!(doc.redo());
        assert_eq!(doc.next_callout_number(), 4);
        let mut fresh = AnnotationDocument::default();
        fresh.reset();
        assert_eq!(fresh.next_callout_number(), 1);
    }

    #[test]
    fn callout_hit_test_bounding_box_translate_and_handles() {
        let mut doc = AnnotationDocument::default();
        let id = doc.add_callout(PointF { x: 100.0, y: 100.0 }, 28.0, 0xF43F5E);
        let outline = callout_outline(28.0); // 3.36
        assert!((outline - 3.36).abs() < 1e-4);
        let item = doc.items.iter().find(|i| i.id == id).unwrap();

        // Bounding box wraps disc + white ring.
        let bb = item.bounding_box();
        assert!((bb.x - (100.0 - 28.0 - outline)).abs() < 1e-4);
        assert!((bb.y - (100.0 - 28.0 - outline)).abs() < 1e-4);
        assert!((bb.w - 2.0 * (28.0 + outline)).abs() < 1e-4);
        assert!((bb.h - 2.0 * (28.0 + outline)).abs() < 1e-4);

        // Hit: the whole disc and its ring, plus pointer tolerance; outside is a miss.
        assert!(item.hit_test(PointF { x: 100.0, y: 100.0 }, 6.0));
        assert!(
            item.hit_test(PointF { x: 128.0, y: 100.0 }, 6.0),
            "inside the disc edge"
        );
        assert!(
            item.hit_test(PointF { x: 100.0, y: 131.0 }, 6.0),
            "on the white ring"
        );
        assert!(
            item.hit_test(PointF { x: 100.0, y: 134.0 }, 8.0),
            "within the pointer tolerance"
        );
        assert!(
            !item.hit_test(PointF { x: 100.0, y: 140.0 }, 8.0),
            "outside disc + ring + tol"
        );
        assert!(!item.hit_test(PointF { x: 60.0, y: 100.0 }, 6.0));
        // Corner of the square bounding box is outside the circle -> not a hit.
        assert!(!item.hit_test(PointF { x: 127.0, y: 127.0 }, 4.0));

        // Hit-testing through the document finds the top-most badge.
        let second = doc.add_callout(PointF { x: 140.0, y: 100.0 }, 28.0, 0x38BDF8);
        assert_eq!(
            doc.hit_test_item(PointF { x: 125.0, y: 100.0 }, 6.0),
            Some(second)
        );
        assert_eq!(
            doc.hit_test_item(PointF { x: 100.0, y: 100.0 }, 6.0),
            Some(id)
        );

        // Translate moves the center (and therefore the box).
        doc.items
            .iter_mut()
            .find(|i| i.id == id)
            .unwrap()
            .translate(10.0, -5.0);
        let moved = doc
            .items
            .iter()
            .find(|i| i.id == id)
            .unwrap()
            .bounding_box();
        assert!((moved.x - (bb.x + 10.0)).abs() < 1e-4);
        assert!((moved.y - (bb.y - 5.0)).abs() < 1e-4);

        // Handles: the four corners of the square box around the ring.
        let handles = doc.items.iter().find(|i| i.id == id).unwrap().handles();
        assert_eq!(handles.len(), 4);
        assert_eq!(handles[0].0, HandleKind::TopLeft);
        assert!((handles[0].1.x - moved.x).abs() < 1e-4);
        assert_eq!(handles[3].0, HandleKind::BottomRight);
        assert!((handles[3].1.x - moved.right()).abs() < 1e-4);

        // Dragging a corner handle resizes the radius (minus the white ring), clamped.
        let item = doc.items.iter_mut().find(|i| i.id == id).unwrap();
        let c = PointF { x: 110.0, y: 95.0 };
        item.apply_handle_drag(
            HandleKind::BottomRight,
            PointF {
                x: c.x + 51.36,
                y: c.y + 51.36,
            },
        );
        match &item.kind {
            AnnotationKind::Callout { radius, .. } => assert!((*radius - 48.0).abs() < 1e-3),
            _ => unreachable!(),
        }
        item.apply_handle_drag(
            HandleKind::TopLeft,
            PointF {
                x: c.x - 1.0,
                y: c.y - 1.0,
            },
        );
        match &item.kind {
            AnnotationKind::Callout { radius, .. } => assert_eq!(*radius, CALLOUT_RADIUS_MIN),
            _ => unreachable!(),
        }
        item.apply_handle_drag(
            HandleKind::TopRight,
            PointF {
                x: c.x + 9999.0,
                y: c.y,
            },
        );
        match &item.kind {
            AnnotationKind::Callout { radius, .. } => assert_eq!(*radius, CALLOUT_RADIUS_MAX),
            _ => unreachable!(),
        }
        // An arrow handle is ignored by a callout.
        item.apply_handle_drag(HandleKind::ArrowEnd, PointF { x: 0.0, y: 0.0 });
        match &item.kind {
            AnnotationKind::Callout { radius, .. } => assert_eq!(*radius, CALLOUT_RADIUS_MAX),
            _ => unreachable!(),
        }
    }

    #[test]
    fn callout_number_font_size_keeps_numbers_inside_the_disc() {
        // Single digits fill the disc, longer numbers shrink progressively.
        let one = callout_number_font_size(28.0, 1);
        let two = callout_number_font_size(28.0, 12);
        let three = callout_number_font_size(28.0, 123);
        assert!((one - 30.8).abs() < 1e-3);
        assert!(two < one && three < two);
        // 3 digits at 0.72R still fit horizontally inside the 2R disc: 3 × 0.62em ≈ 1.34R.
        assert!(3.0 * 0.62 * three < 2.0 * 28.0);
        // 4+ digits shrink further.
        assert!(callout_number_font_size(28.0, 1234) < three);
        // Never collapses to zero for tiny discs.
        assert!(callout_number_font_size(2.0, 1) >= 8.0);
    }

    #[test]
    fn callout_style_edits_touch_only_the_selected_badge() {
        let mut doc = AnnotationDocument::default();
        let box_id = doc.add_item(sample_box());
        let badge = doc.add_callout(PointF { x: 50.0, y: 50.0 }, 28.0, 0xF43F5E);

        // Color applies to the selected callout and leaves the box alone.
        doc.selected_id = Some(badge);
        assert!(doc.apply_color_to_selected(0x38BDF8));
        assert!(matches!(
            &doc.items.iter().find(|i| i.id == badge).unwrap().kind,
            AnnotationKind::Callout { color_rgb: 0x38BDF8, radius, number: 1, .. } if *radius == 28.0
        ));
        assert!(matches!(
            &doc.items.iter().find(|i| i.id == box_id).unwrap().kind,
            AnnotationKind::RectBox {
                color_rgb: 0xF43F5E,
                ..
            }
        ));
        // Same color again is a no-op (no junk undo entry).
        let undo_before = doc.undo_stack.len();
        assert!(!doc.apply_color_to_selected(0x38BDF8));
        assert_eq!(doc.undo_stack.len(), undo_before);

        // Size preset applies to the selected badge only.
        assert!(doc.apply_callout_radius_to_selected(38.0));
        assert!(matches!(
            &doc.items.iter().find(|i| i.id == badge).unwrap().kind,
            AnnotationKind::Callout {
                radius: 38.0,
                color_rgb: 0x38BDF8,
                ..
            }
        ));
        // Clamped to the supported radius range.
        assert!(doc.apply_callout_radius_to_selected(1.0));
        assert!(matches!(
            &doc.items.iter().find(|i| i.id == badge).unwrap().kind,
            AnnotationKind::Callout { radius, .. } if *radius == CALLOUT_RADIUS_MIN
        ));

        // Stroke width / font size / background actions do nothing to a callout.
        assert!(!doc.apply_stroke_width_to_selected(8.0, 28.0));
        assert!(!doc.apply_font_size_to_selected(40.0));
        assert!(!doc.apply_text_bg_to_selected(Some(0x111827)));

        // Undo walks the badge's own edits back.
        assert!(doc.undo());
        assert!(doc.undo());
        assert!(matches!(
            &doc.items.iter().find(|i| i.id == badge).unwrap().kind,
            AnnotationKind::Callout {
                radius: 28.0,
                color_rgb: 0x38BDF8,
                ..
            }
        ));
        assert!(doc.undo());
        assert!(matches!(
            &doc.items.iter().find(|i| i.id == badge).unwrap().kind,
            AnnotationKind::Callout {
                radius: 28.0,
                color_rgb: 0xF43F5E,
                ..
            }
        ));
    }

    #[test]
    fn text_font_size_is_decoupled_from_stroke_width() {
        let style = ToolStyle::default();
        let mut doc = AnnotationDocument::default();
        let text_id = doc.add_item(AnnotationKind::Text {
            pos: PointF { x: 20.0, y: 20.0 },
            content: "你好".to_string(),
            color_rgb: style.color_rgb,
            font_size: style.font_size,
            bg_rgb: style.text_bg_rgb,
        });
        doc.selected_id = Some(text_id);

        // The 20..=72 stepper drives the selected text's font size only.
        assert!(doc.apply_font_size_to_selected(style.font_size + FONT_SIZE_STEP));
        assert!(doc.apply_font_size_to_selected(72.0));
        // Already at the clamped ceiling -> no-op, no undo entry.
        let undo_before = doc.undo_stack.len();
        assert!(!doc.apply_font_size_to_selected(999.0));
        assert_eq!(doc.undo_stack.len(), undo_before);
        assert!(matches!(
            &doc.items[0].kind,
            AnnotationKind::Text {
                font_size: 72.0,
                color_rgb: 0xF43F5E,
                bg_rgb: None,
                ..
            }
        ));
        // Clamped to the supported floor.
        assert!(doc.apply_font_size_to_selected(1.0));
        assert!(!doc.apply_font_size_to_selected(19.0));
        assert!(matches!(
            &doc.items[0].kind,
            AnnotationKind::Text {
                font_size: 20.0,
                ..
            }
        ));

        // Stroke width chips are a no-op on a text selection: no clobber, no undo entry.
        let undo_before = doc.undo_stack.len();
        assert!(!doc.apply_stroke_width_to_selected(8.0, 28.0));
        assert_eq!(doc.undo_stack.len(), undo_before);
        assert!(matches!(
            &doc.items[0].kind,
            AnnotationKind::Text {
                font_size: 20.0,
                ..
            }
        ));

        // Recoloring text keeps its font size and background untouched.
        assert!(doc.apply_color_to_selected(0x10B981));
        assert!(doc.apply_text_bg_to_selected(Some(0x111827)));
        assert!(matches!(
            &doc.items[0].kind,
            AnnotationKind::Text {
                font_size: 20.0,
                color_rgb: 0x10B981,
                bg_rgb: Some(0x111827),
                ..
            }
        ));
        // Changing the background keeps color + font size too.
        assert!(doc.apply_text_bg_to_selected(None));
        assert!(matches!(
            &doc.items[0].kind,
            AnnotationKind::Text {
                font_size: 20.0,
                color_rgb: 0x10B981,
                bg_rgb: None,
                ..
            }
        ));

        // Undo walks back: bg, bg, color, then the font size steps.
        assert!(doc.undo());
        assert!(doc.undo());
        assert!(doc.undo());
        assert!(matches!(
            &doc.items[0].kind,
            AnnotationKind::Text {
                font_size: 20.0,
                color_rgb: 0xF43F5E,
                bg_rgb: None,
                ..
            }
        ));
        assert!(doc.undo());
        assert!(matches!(
            &doc.items[0].kind,
            AnnotationKind::Text {
                font_size: 72.0,
                ..
            }
        ));

        // A box selection still follows the width chips, and the stepper ignores it.
        let box_id = doc.add_item(sample_box());
        doc.selected_id = Some(box_id);
        assert!(doc.apply_stroke_width_to_selected(8.0, 28.0));
        assert!(matches!(
            &doc.items[1].kind,
            AnnotationKind::RectBox {
                stroke_width: 8.0,
                ..
            }
        ));
        assert!(!doc.apply_font_size_to_selected(40.0));
    }
}

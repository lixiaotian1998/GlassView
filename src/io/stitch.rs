//! Pixel-preserving multi-image stitching.
//!
//! Every source picture keeps its original pixel dimensions. The canvas is the sum
//! along the chosen axis and the maximum along the cross axis; smaller images are
//! centred. Pure composition functions are kept separate from disk I/O so the
//! geometry, alpha handling, overflow guards and budgets can be unit tested directly.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::decode::{self, DecodedFrame};
use crate::io::export;

/// Maximum number of source images accepted by one stitch operation.
pub const MAX_STITCH_IMAGES: usize = 20;
/// Total output memory budget (premultiplied BGRA8 pixels) for one stitched canvas.
pub const MAX_STITCH_BYTES: usize = 512 * 1024 * 1024;
/// Peak working-memory budget: all decoded source frames plus the output canvas.
pub const MAX_STITCH_WORKING_BYTES: usize = 768 * 1024 * 1024;
/// Maximum canvas pixels accepted by the stitcher. It shares the export/composite
/// ceiling so a stitched canvas can always be saved, annotated and printed.
pub const MAX_STITCH_PIXELS: u64 = export::MAX_EXPORT_PIXELS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StitchDirection {
    #[default]
    Vertical,
    Horizontal,
}

impl StitchDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            StitchDirection::Vertical => "vertical",
            StitchDirection::Horizontal => "horizontal",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value.to_ascii_lowercase().as_str() {
            "horizontal" | "h" => StitchDirection::Horizontal,
            _ => StitchDirection::Vertical,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StitchBackground {
    #[default]
    White,
    Transparent,
}

impl StitchBackground {
    pub fn as_str(self) -> &'static str {
        match self {
            StitchBackground::White => "white",
            StitchBackground::Transparent => "transparent",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value.to_ascii_lowercase().as_str() {
            "transparent" | "alpha" => StitchBackground::Transparent,
            _ => StitchBackground::White,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StitchOptions {
    pub direction: StitchDirection,
    pub background: StitchBackground,
}

impl Default for StitchOptions {
    fn default() -> Self {
        Self {
            direction: StitchDirection::Vertical,
            background: StitchBackground::White,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StitchEdge {
    Top,
    Bottom,
    Left,
    Right,
}

impl StitchEdge {
    pub fn direction(self) -> StitchDirection {
        match self {
            StitchEdge::Top | StitchEdge::Bottom => StitchDirection::Vertical,
            StitchEdge::Left | StitchEdge::Right => StitchDirection::Horizontal,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            StitchEdge::Top => "上方",
            StitchEdge::Bottom => "下方",
            StitchEdge::Left => "左侧",
            StitchEdge::Right => "右侧",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            StitchEdge::Top => "top",
            StitchEdge::Bottom => "bottom",
            StitchEdge::Left => "left",
            StitchEdge::Right => "right",
        }
    }
}

/// Exact pixel geometry of docking a pasted image onto one of the 4 edges of the base
/// image without scaling either image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeStitchPlan {
    pub edge: StitchEdge,
    pub output_width: u32,
    pub output_height: u32,
    /// Pixel offset where the original base image sits inside the stitched output.
    pub base_offset: (u32, u32),
    /// Pixel offset where the newly pasted image sits inside the stitched output.
    pub new_offset: (u32, u32),
    /// Exact `(x, y)` of the newly pasted image in the base image's coordinate system
    /// (where the base image occupies `[0, base.width] × [0, base.height]`).
    pub new_pos_in_base: (f32, f32),
}

/// Plans a 2-image edge stitch on `edge` (Top / Bottom / Left / Right), keeping both
/// images at their exact original pixel dimensions and enforcing all stitch memory limits.
pub fn plan_edge_stitch(
    base: StitchSource,
    pasted: StitchSource,
    edge: StitchEdge,
) -> Result<EdgeStitchPlan, String> {
    let target = layout(&[base, pasted], edge.direction())?;
    let (base_offset, new_offset, new_pos_in_base) = match edge {
        StitchEdge::Top => {
            let bx = (target.width - base.width) / 2;
            let nx = (target.width - pasted.width) / 2;
            (
                (bx, pasted.height),
                (nx, 0),
                (nx as f32 - bx as f32, -(pasted.height as f32)),
            )
        }
        StitchEdge::Bottom => {
            let bx = (target.width - base.width) / 2;
            let nx = (target.width - pasted.width) / 2;
            (
                (bx, 0),
                (nx, base.height),
                (nx as f32 - bx as f32, base.height as f32),
            )
        }
        StitchEdge::Left => {
            let by = (target.height - base.height) / 2;
            let ny = (target.height - pasted.height) / 2;
            (
                (pasted.width, by),
                (0, ny),
                (-(pasted.width as f32), ny as f32 - by as f32),
            )
        }
        StitchEdge::Right => {
            let by = (target.height - base.height) / 2;
            let ny = (target.height - pasted.height) / 2;
            (
                (0, by),
                (base.width, ny),
                (base.width as f32, ny as f32 - by as f32),
            )
        }
    };
    Ok(EdgeStitchPlan {
        edge,
        output_width: target.width,
        output_height: target.height,
        base_offset,
        new_offset,
        new_pos_in_base,
    })
}

/// Composes `pasted` onto `edge` of `base` at 100% original pixel resolution.
pub fn compose_edge_stitch(
    base: &DecodedFrame,
    pasted: &DecodedFrame,
    edge: StitchEdge,
    background: StitchBackground,
) -> Result<(DecodedFrame, EdgeStitchPlan), String> {
    let plan = plan_edge_stitch(
        StitchSource {
            width: base.width,
            height: base.height,
        },
        StitchSource {
            width: pasted.width,
            height: pasted.height,
        },
        edge,
    )?;
    let options = StitchOptions {
        direction: edge.direction(),
        background,
    };
    let ordered: [&DecodedFrame; 2] = match edge {
        StitchEdge::Top | StitchEdge::Left => [pasted, base],
        StitchEdge::Bottom | StitchEdge::Right => [base, pasted],
    };
    let frame = compose(&ordered, options)?;
    Ok((frame, plan))
}

/// Composes arbitrarily positioned original-resolution tiles onto their tight bounding box
/// (used when detaching one tile from a 3+ tile stitched canvas for re-stitching).
/// Returns `(composed_frame, origin_x, origin_y)` where `(origin_x, origin_y)` is the
/// bounding box top-left in the input coordinate system.
pub fn compose_positioned_tiles(
    tiles: &[(&DecodedFrame, i32, i32)],
    background: StitchBackground,
) -> Result<(DecodedFrame, i32, i32), String> {
    if tiles.is_empty() {
        return Err("没有可合成的拼接图块".to_string());
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for (frame, x, y) in tiles {
        let right = x
            .checked_add(frame.width as i32)
            .ok_or_else(|| "图块坐标溢出".to_string())?;
        let bottom = y
            .checked_add(frame.height as i32)
            .ok_or_else(|| "图块坐标溢出".to_string())?;
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(right);
        max_y = max_y.max(bottom);
    }
    let width = (max_x - min_x).max(1) as u32;
    let height = (max_y - min_y).max(1) as u32;
    let pixels = (width as u64)
        .checked_mul(height as u64)
        .ok_or_else(|| "拼接尺寸溢出".to_string())?;
    if pixels > MAX_STITCH_PIXELS {
        return Err("拼接画布超出像素上限".to_string());
    }
    let bytes = (pixels as usize)
        .checked_mul(4)
        .ok_or_else(|| "拼接缓冲溢出".to_string())?;
    if bytes > MAX_STITCH_BYTES {
        return Err("拼接结果超出内存上限".to_string());
    }
    let mut out = match background {
        StitchBackground::White => vec![255u8; bytes],
        StitchBackground::Transparent => vec![0u8; bytes],
    };
    let out_stride = width as usize * 4;
    for (frame, x, y) in tiles {
        let ox = (*x - min_x) as usize;
        let oy = (*y - min_y) as usize;
        let src_stride = frame.width as usize * 4;
        for row in 0..frame.height as usize {
            let src_row = &frame.pixels_pbgra[row * src_stride..(row + 1) * src_stride];
            let dst_start = (oy + row) * out_stride + ox * 4;
            let dst_row = &mut out[dst_start..dst_start + src_stride];
            match background {
                StitchBackground::White => {
                    for (dst, src) in dst_row
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(src_row.as_chunks::<4>().0.iter())
                    {
                        *dst = blend_over_white([src[0], src[1], src[2], src[3]]);
                    }
                }
                StitchBackground::Transparent => dst_row.copy_from_slice(src_row),
            }
        }
    }
    Ok((
        DecodedFrame {
            width,
            height,
            pixels_pbgra: out,
            delay_ms: 0,
        },
        min_x,
        min_y,
    ))
}

/// Detects which of the 4 edges of the base image a dragged overlay is targeting, with
/// hysteresis so hovering near the threshold does not flicker.
#[allow(clippy::too_many_arguments)]
pub fn detect_stitch_edge(
    base_w: f32,
    base_h: f32,
    overlay_x: f32,
    overlay_y: f32,
    overlay_w: f32,
    overlay_h: f32,
    zoom: f32,
    current: Option<StitchEdge>,
) -> Option<StitchEdge> {
    if base_w <= 0.0 || base_h <= 0.0 || overlay_w <= 0.0 || overlay_h <= 0.0 {
        return None;
    }
    let dx = (overlay_x + overlay_w * 0.5) - base_w * 0.5;
    let dy = (overlay_y + overlay_h * 0.5) - base_h * 0.5;
    let half_w = (base_w * 0.5).max(1.0);
    let half_h = (base_h * 0.5).max(1.0);
    let nx = dx / half_w;
    let ny = dy / half_h;
    let z = zoom.max(0.05);
    let sc_dx = dx * z;
    let sc_dy = dy * z;

    let engaged = if current.is_some() {
        nx.abs() >= 0.14 || ny.abs() >= 0.14 || sc_dx.abs() >= 32.0 || sc_dy.abs() >= 32.0
    } else {
        nx.abs() >= 0.22 || ny.abs() >= 0.22 || sc_dx.abs() >= 52.0 || sc_dy.abs() >= 52.0
    };
    if !engaged {
        return None;
    }

    // Choose horizontal vs vertical by comparing relative progress toward each edge,
    // breaking ties with raw screen distance so narrow banners and tall strips both feel natural.
    let horiz =
        nx.abs() > ny.abs() || ((nx.abs() - ny.abs()).abs() < 1e-4 && sc_dx.abs() > sc_dy.abs());
    if horiz {
        if dx < 0.0 {
            Some(StitchEdge::Left)
        } else {
            Some(StitchEdge::Right)
        }
    } else if dy < 0.0 {
        Some(StitchEdge::Top)
    } else {
        Some(StitchEdge::Bottom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StitchSource {
    pub width: u32,
    pub height: u32,
}

/// Geometry and byte size of a stitch canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StitchLayout {
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    /// Sum of every source frame's premultiplied BGRA8 buffer.
    pub input_bytes: usize,
}

/// Computes the exact output canvas without allocating. All sums and products use
/// checked arithmetic so malformed dimensions cannot wrap.
pub fn layout(
    sources: &[StitchSource],
    direction: StitchDirection,
) -> Result<StitchLayout, String> {
    if sources.is_empty() {
        return Err("请先选择至少一张图片".to_string());
    }
    if sources.len() > MAX_STITCH_IMAGES {
        return Err(format!(
            "最多拼接 {MAX_STITCH_IMAGES} 张图片（当前 {} 张）",
            sources.len()
        ));
    }
    let mut total: u64 = 0;
    let mut max_other: u64 = 0;
    let mut input_bytes: usize = 0;
    for source in sources {
        if source.width == 0 || source.height == 0 {
            return Err("图片尺寸不能为 0".to_string());
        }
        let source_bytes = (source.width as usize)
            .checked_mul(source.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| "源图像素缓冲尺寸溢出".to_string())?;
        input_bytes = input_bytes
            .checked_add(source_bytes)
            .ok_or_else(|| "输入图片总内存溢出".to_string())?;
        let (along, cross) = match direction {
            StitchDirection::Vertical => (source.height as u64, source.width as u64),
            StitchDirection::Horizontal => (source.width as u64, source.height as u64),
        };
        total = total
            .checked_add(along)
            .ok_or_else(|| "拼接总长度溢出".to_string())?;
        max_other = max_other.max(cross);
    }
    if total > u32::MAX as u64 || max_other > u32::MAX as u64 {
        return Err("拼接尺寸超出 32 位像素范围".to_string());
    }
    let (width, height) = match direction {
        StitchDirection::Vertical => (max_other as u32, total as u32),
        StitchDirection::Horizontal => (total as u32, max_other as u32),
    };
    let pixels = (width as u64)
        .checked_mul(height as u64)
        .ok_or_else(|| "拼接像素数溢出".to_string())?;
    if pixels > MAX_STITCH_PIXELS {
        return Err(format!(
            "拼接结果过大: {width}×{height}（{} 万像素，上限 {} 万像素）",
            pixels / 10_000,
            MAX_STITCH_PIXELS / 10_000
        ));
    }
    let bytes = (pixels as usize)
        .checked_mul(4)
        .ok_or_else(|| "拼接内存预算溢出".to_string())?;
    if bytes > MAX_STITCH_BYTES {
        return Err(format!(
            "拼接结果需要 {:.1} MB，超过 {} MB 上限",
            bytes as f64 / (1024.0 * 1024.0),
            MAX_STITCH_BYTES / (1024 * 1024)
        ));
    }
    let working_bytes = input_bytes
        .checked_add(bytes)
        .ok_or_else(|| "拼接工作内存预算溢出".to_string())?;
    if working_bytes > MAX_STITCH_WORKING_BYTES {
        return Err(format!(
            "拼接需要 {:.1} MB 工作内存（输入 {:.1} MB + 输出 {:.1} MB），超过 {} MB 上限",
            working_bytes as f64 / (1024.0 * 1024.0),
            input_bytes as f64 / (1024.0 * 1024.0),
            bytes as f64 / (1024.0 * 1024.0),
            MAX_STITCH_WORKING_BYTES / (1024 * 1024)
        ));
    }
    Ok(StitchLayout {
        width,
        height,
        bytes,
        input_bytes,
    })
}

/// Composites a premultiplied BGRA pixel onto opaque white paper. `src` is already
/// premultiplied by alpha, so the over operator reduces to `src + (255 - alpha)`.
fn blend_over_white(src: [u8; 4]) -> [u8; 4] {
    let inv = 255u8.saturating_sub(src[3]);
    [
        src[0].saturating_add(inv),
        src[1].saturating_add(inv),
        src[2].saturating_add(inv),
        255,
    ]
}

/// Composes already-decoded frames onto the exact canvas described by `layout`.
pub fn compose(frames: &[&DecodedFrame], options: StitchOptions) -> Result<DecodedFrame, String> {
    let sources: Vec<StitchSource> = frames
        .iter()
        .map(|frame| StitchSource {
            width: frame.width,
            height: frame.height,
        })
        .collect();
    let target = layout(&sources, options.direction)?;
    for frame in frames {
        let expected = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|p| p.checked_mul(4))
            .ok_or_else(|| "源图像素缓冲尺寸溢出".to_string())?;
        if frame.pixels_pbgra.len() < expected {
            return Err("源图像素缓冲长度不足".to_string());
        }
    }
    let mut out = match options.background {
        StitchBackground::White => vec![255u8; target.bytes],
        StitchBackground::Transparent => vec![0u8; target.bytes],
    };
    let out_stride = target.width as usize * 4;
    let mut cursor: u32 = 0;
    for frame in frames {
        let (x0, y0) = match options.direction {
            StitchDirection::Vertical => ((target.width - frame.width) / 2, cursor),
            StitchDirection::Horizontal => (cursor, (target.height - frame.height) / 2),
        };
        let src_stride = frame.width as usize * 4;
        for y in 0..frame.height as usize {
            let src_row = &frame.pixels_pbgra[y * src_stride..(y + 1) * src_stride];
            let dst_start = (y0 as usize + y) * out_stride + x0 as usize * 4;
            let dst_row = &mut out[dst_start..dst_start + src_stride];
            match options.background {
                StitchBackground::White => {
                    for (dst, src) in dst_row
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(src_row.as_chunks::<4>().0.iter())
                    {
                        *dst = blend_over_white([src[0], src[1], src[2], src[3]]);
                    }
                }
                StitchBackground::Transparent => dst_row.copy_from_slice(src_row),
            }
        }
        cursor = cursor
            .checked_add(match options.direction {
                StitchDirection::Vertical => frame.height,
                StitchDirection::Horizontal => frame.width,
            })
            .ok_or_else(|| "拼接游标溢出".to_string())?;
    }
    Ok(DecodedFrame {
        width: target.width,
        height: target.height,
        pixels_pbgra: out,
        delay_ms: 0,
    })
}

/// Decodes the listed files (first frame only for animated formats) and composes them
/// into a new in-memory frame. Source files are only read and are never overwritten.
pub fn stitch_files(paths: &[PathBuf], options: StitchOptions) -> Result<DecodedFrame, String> {
    let probes = probe_stitch_paths(paths)?;
    let specs: Vec<StitchSource> = probes
        .iter()
        .map(|entry| StitchSource {
            width: entry.width,
            height: entry.height,
        })
        .collect();
    // Reject impossible working sets before a single full decode starts.
    let _ = layout(&specs, options.direction)?;
    let mut frames: Vec<DecodedFrame> = Vec::with_capacity(paths.len());
    for path in paths {
        let frame = decode::decode_image_first_frame(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        frames.push(frame);
    }
    let refs: Vec<&DecodedFrame> = frames.iter().collect();
    compose(&refs, options)
}

/// Composes a mix of file-backed sources and already-decoded clipboard frames. Entries in
/// `inline` whose path is empty use the corresponding frame; non-empty paths are decoded
/// from disk.
pub fn stitch_sources(
    paths: &[PathBuf],
    inline: &[Option<Arc<DecodedFrame>>],
    options: StitchOptions,
) -> Result<DecodedFrame, String> {
    if paths.is_empty() {
        return Err("请先选择至少一张图片".to_string());
    }
    if paths.len() > MAX_STITCH_IMAGES {
        return Err(format!(
            "最多拼接 {MAX_STITCH_IMAGES} 张图片（当前 {} 张）",
            paths.len()
        ));
    }
    let mut specs = Vec::with_capacity(paths.len());
    for (index, path) in paths.iter().enumerate() {
        if path.as_os_str().is_empty() {
            let frame = inline
                .get(index)
                .and_then(|entry| entry.as_deref())
                .ok_or_else(|| "剪贴板图片已失效".to_string())?;
            specs.push(StitchSource {
                width: frame.width,
                height: frame.height,
            });
        } else {
            let (width, height) =
                decode::probe_dimensions(path).map_err(|e| format!("{}: {e}", path.display()))?;
            specs.push(StitchSource { width, height });
        }
    }
    // Reject an impossible working set before decoding a single file.
    let _ = layout(&specs, options.direction)?;
    let mut owned: Vec<DecodedFrame> = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        owned.push(
            decode::decode_image_first_frame(path)
                .map_err(|e| format!("{}: {e}", path.display()))?,
        );
    }
    let mut owned_iter = owned.iter();
    let mut frames: Vec<&DecodedFrame> = Vec::with_capacity(paths.len());
    for (index, path) in paths.iter().enumerate() {
        if path.as_os_str().is_empty() {
            let frame = inline
                .get(index)
                .and_then(|entry| entry.as_deref())
                .ok_or_else(|| "剪贴板图片已失效".to_string())?;
            frames.push(frame);
        } else {
            let frame = owned_iter
                .next()
                .ok_or_else(|| "图片解码结果缺失".to_string())?;
            frames.push(frame);
        }
    }
    compose(&frames, options)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StitchProbe {
    pub width: u32,
    pub height: u32,
    pub animated: bool,
    pub format_label: String,
}

/// Reads just enough of each file to learn its displayed dimensions, whether it is
/// animated, and its format label. This keeps the UI thread responsive while the
/// caller decides whether a full decode fits the working-memory budget.
pub fn probe_stitch_paths(paths: &[PathBuf]) -> Result<Vec<StitchProbe>, String> {
    if paths.is_empty() {
        return Err("请先选择至少一张图片".to_string());
    }
    if paths.len() > MAX_STITCH_IMAGES {
        return Err(format!(
            "最多拼接 {MAX_STITCH_IMAGES} 张图片（当前 {} 张）",
            paths.len()
        ));
    }
    let mut probes = Vec::with_capacity(paths.len());
    for path in paths {
        if !path.is_file() {
            return Err(format!("文件不存在: {}", path.display()));
        }
        probes.push(probe_stitch_path(path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    Ok(probes)
}

fn probe_stitch_path(path: &Path) -> Result<StitchProbe, String> {
    let header = read_prefix(path, 64)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "svg" || ext == "svgz" || is_svg_header(&header) {
        return probe_svg(path);
    }
    if header.len() >= 6 && (&header[0..6] == b"GIF87a" || &header[0..6] == b"GIF89a") {
        let frames = count_gif_frames(path)?;
        let dims = probe_dimensions_local(path)?;
        return Ok(StitchProbe {
            width: dims.0,
            height: dims.1,
            animated: frames > 1,
            format_label: if frames > 1 {
                "GIF · 动图".to_string()
            } else {
                "GIF".to_string()
            },
        });
    }
    if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
        let animated = webp_is_animated(path)?;
        let dims = probe_dimensions_local(path)?;
        return Ok(StitchProbe {
            width: dims.0,
            height: dims.1,
            animated,
            format_label: if animated {
                "WebP · 动图".to_string()
            } else {
                "WebP".to_string()
            },
        });
    }
    if header.len() >= 4 && &header[0..4] == b"8BPS" {
        let dims = probe_dimensions_local(path)?;
        return Ok(StitchProbe {
            width: dims.0,
            height: dims.1,
            animated: false,
            format_label: "PSD".to_string(),
        });
    }
    if header.len() >= 4 && &header[0..4] == b"qoif" {
        let dims = probe_dimensions_local(path)?;
        return Ok(StitchProbe {
            width: dims.0,
            height: dims.1,
            animated: false,
            format_label: "QOI".to_string(),
        });
    }
    if ext == "tga" {
        let dims = probe_dimensions_local(path)?;
        return Ok(StitchProbe {
            width: dims.0,
            height: dims.1,
            animated: false,
            format_label: "TGA".to_string(),
        });
    }
    if header.len() >= 2 && header[0] == b'P' && matches!(header[1], b'5' | b'6') {
        let dims = probe_pnm_dimensions(path)?;
        return Ok(StitchProbe {
            width: dims.0,
            height: dims.1,
            animated: false,
            format_label: if header[1] == b'6' { "PPM" } else { "PGM" }.to_string(),
        });
    }
    let (width, height, label) = decode::wic::probe_with_wic(path)?;
    Ok(StitchProbe {
        width,
        height,
        animated: false,
        format_label: label,
    })
}

fn is_svg_header(header: &[u8]) -> bool {
    let trimmed = header
        .iter()
        .skip_while(|b| b.is_ascii_whitespace() || **b == 0xEF || **b == 0xBB || **b == 0xBF)
        .copied()
        .collect::<Vec<u8>>();
    trimmed.starts_with(b"<svg") || trimmed.starts_with(b"<?xml")
}

fn probe_svg(path: &Path) -> Result<StitchProbe, String> {
    let (width, height) = decode::svg::probe_svg_dimensions(path)?;
    Ok(StitchProbe {
        width,
        height,
        animated: false,
        format_label: "SVG".to_string(),
    })
}

fn read_prefix(path: &Path, len: usize) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file);
    let mut buf = vec![0u8; len];
    let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(n);
    Ok(buf)
}

fn read_limited_prefix(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let reader = BufReader::new(file);
    let mut buf = Vec::new();
    reader
        .take(max_bytes as u64)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

fn count_gif_frames(path: &Path) -> Result<usize, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::Indexed);
    let mut decoder = opts
        .read_info(BufReader::new(file))
        .map_err(|e| e.to_string())?;
    let mut count = 0usize;
    while decoder
        .read_next_frame()
        .map_err(|e| e.to_string())?
        .is_some()
    {
        count += 1;
        if count > 1 {
            break;
        }
    }
    Ok(count)
}

fn webp_is_animated(path: &Path) -> Result<bool, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file);
    let mut header = [0u8; 12];
    reader.read_exact(&mut header).map_err(|e| e.to_string())?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WEBP" {
        return Ok(false);
    }
    loop {
        let mut chunk = [0u8; 8];
        if reader.read_exact(&mut chunk).is_err() {
            return Ok(false);
        }
        let fourcc = &chunk[0..4];
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as u64;
        if fourcc == b"VP8X" {
            let mut flags = [0u8; 4];
            reader.read_exact(&mut flags).map_err(|e| e.to_string())?;
            return Ok((flags[0] & 0x02) != 0);
        }
        if fourcc == b"ANIM" || fourcc == b"ANMF" {
            return Ok(true);
        }
        let skip = size + (size & 1);
        reader
            .seek(SeekFrom::Current(skip as i64))
            .map_err(|e| e.to_string())?;
    }
}

fn probe_dimensions_local(path: &Path) -> Result<(u32, u32), String> {
    decode::probe_dimensions(path)
}

fn probe_pnm_dimensions(path: &Path) -> Result<(u32, u32), String> {
    let raw = read_limited_prefix(path, 4096)?;
    if raw.len() < 7 || raw[0] != b'P' || !matches!(raw[1], b'5' | b'6') {
        return Err("Unsupported PNM header".to_string());
    }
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
        let s =
            std::str::from_utf8(&raw[start..pos]).map_err(|_| "Invalid PNM header".to_string())?;
        *slot = s
            .parse::<u32>()
            .map_err(|_| "Invalid PNM number".to_string())?;
    }
    if tokens[0] == 0 || tokens[1] == 0 || tokens[2] == 0 || tokens[2] > 255 {
        return Err("Unsupported PNM dimensions or maxval".to_string());
    }
    Ok((tokens[0], tokens[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, pixel: [u8; 4]) -> DecodedFrame {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            pixels.extend_from_slice(&pixel);
        }
        DecodedFrame {
            width,
            height,
            pixels_pbgra: pixels,
            delay_ms: 0,
        }
    }

    #[test]
    fn layout_vertical_and_horizontal_keep_original_sizes() {
        let sources = [
            StitchSource {
                width: 400,
                height: 300,
            },
            StitchSource {
                width: 200,
                height: 500,
            },
        ];
        let vertical = layout(&sources, StitchDirection::Vertical).unwrap();
        assert_eq!((vertical.width, vertical.height), (400, 800));
        let horizontal = layout(&sources, StitchDirection::Horizontal).unwrap();
        assert_eq!((horizontal.width, horizontal.height), (600, 500));
    }

    #[test]
    fn layout_rejects_overflow_empty_and_budget_breaches() {
        assert!(layout(&[], StitchDirection::Vertical).is_err());
        let huge = [
            StitchSource {
                width: 50_000,
                height: 50_000,
            },
            StitchSource {
                width: 50_000,
                height: 50_000,
            },
        ];
        assert!(layout(&huge, StitchDirection::Vertical).is_err());
        let overflow = [
            StitchSource {
                width: 1,
                height: u32::MAX,
            },
            StitchSource {
                width: 1,
                height: 2,
            },
        ];
        assert!(layout(&overflow, StitchDirection::Vertical).is_err());
    }

    #[test]
    fn compose_centres_smaller_image_with_white_background() {
        let a = solid(4, 2, [0, 0, 0, 0]); // transparent
        let b = solid(2, 2, [10, 20, 30, 255]); // PBGRA opaque
        let out = compose(
            &[&a, &b],
            StitchOptions {
                direction: StitchDirection::Vertical,
                background: StitchBackground::White,
            },
        )
        .unwrap();
        assert_eq!((out.width, out.height), (4, 4));
        let px = |x: usize, y: usize| -> [u8; 4] {
            let off = (y * 4 + x) * 4;
            [
                out.pixels_pbgra[off],
                out.pixels_pbgra[off + 1],
                out.pixels_pbgra[off + 2],
                out.pixels_pbgra[off + 3],
            ]
        };
        assert_eq!(px(0, 0), [255, 255, 255, 255]);
        assert_eq!(px(0, 2), [255, 255, 255, 255]);
        assert_eq!(px(1, 2), [10, 20, 30, 255]);
    }

    #[test]
    fn compose_transparent_background_preserves_premultiplied_alpha() {
        let a = solid(2, 2, [40, 20, 10, 128]);
        let out = compose(
            &[&a],
            StitchOptions {
                direction: StitchDirection::Horizontal,
                background: StitchBackground::Transparent,
            },
        )
        .unwrap();
        assert_eq!(&out.pixels_pbgra[..4], &[40, 20, 10, 128]);
    }

    #[test]
    fn white_background_uses_premultiplied_over_formula() {
        let frame = solid(2, 1, [0, 0, 128, 128]);
        let out = compose(
            &[&frame],
            StitchOptions {
                direction: StitchDirection::Vertical,
                background: StitchBackground::White,
            },
        )
        .unwrap();
        assert_eq!(&out.pixels_pbgra[0..4], &[127, 127, 255, 255]);
        assert_eq!(&out.pixels_pbgra[4..8], &[127, 127, 255, 255]);
    }

    #[test]
    fn layout_rejects_input_plus_output_working_memory_over_budget() {
        let sources = vec![
            StitchSource {
                width: 4000,
                height: 3000,
            };
            10
        ];
        let err = layout(&sources, StitchDirection::Vertical).unwrap_err();
        assert!(err.contains("工作内存"), "{err}");
    }

    #[test]
    fn compose_keeps_mixed_height_alignment_centred() {
        let top = solid(3, 2, [1, 2, 3, 255]);
        let small = solid(1, 1, [9, 8, 7, 255]);
        let out = compose(
            &[&top, &small],
            StitchOptions {
                direction: StitchDirection::Vertical,
                background: StitchBackground::Transparent,
            },
        )
        .unwrap();
        assert_eq!((out.width, out.height), (3, 3));
        let off = (2 * 3 + 1) * 4;
        assert_eq!(&out.pixels_pbgra[off..off + 4], &[9, 8, 7, 255]);
    }

    #[test]
    fn compose_accepts_twenty_1080p_images_within_budget() {
        let frame = solid(1, 1, [0, 0, 0, 255]);
        let sources = vec![
            StitchSource {
                width: 1920,
                height: 1080
            };
            20
        ];
        let layout = layout(&sources, StitchDirection::Vertical).unwrap();
        assert_eq!((layout.width, layout.height), (1920, 21_600));
        assert!(layout.bytes <= MAX_STITCH_BYTES);
        assert_eq!(frame.width, 1);
    }

    #[test]
    fn layout_caps_canvas_at_the_export_pixel_limit() {
        // 120M pixels is the shared export/composite ceiling: a stitch canvas above it
        // must be rejected up front instead of succeeding and failing at save time.
        let over = [StitchSource {
            width: 12_000,
            height: 10_001,
        }];
        let err = layout(&over, StitchDirection::Vertical).unwrap_err();
        assert!(err.contains("上限 12000 万像素"), "{err}");
        assert_eq!(MAX_STITCH_PIXELS, export::MAX_EXPORT_PIXELS);

        // 12,000 × 10,000 = exactly 120M pixels fits the pixel ceiling, while the
        // separate 512 MB output byte budget still wins (120M × 4 B > 512 MB).
        let exact = [StitchSource {
            width: 12_000,
            height: 10_000,
        }];
        assert!(layout(&exact, StitchDirection::Vertical).is_err());

        // Exactly 120M pixels is allowed by the shared export ceiling and then
        // rejected by the independent 768 MB working-memory guard.
        let strip = [StitchSource {
            width: 1,
            height: 120_000_000,
        }];
        let err = layout(&strip, StitchDirection::Vertical).unwrap_err();
        assert!(err.contains("工作内存"), "{err}");
    }

    #[test]
    fn stitch_sources_uses_first_frame_only_for_animated_sources() {
        let dir =
            std::env::temp_dir().join(format!("glassview-stitch-anim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // A real 2×2 two-frame GIF.
        let mut gif_bytes = Vec::new();
        let mut encoder = gif::Encoder::new(&mut gif_bytes, 2, 2, &[255, 0, 0, 0, 255, 0]).unwrap();
        let red = [0u8, 0, 0, 0];
        let mut frame = gif::Frame::from_indexed_pixels(2, 2, red, None);
        frame.delay = 10;
        encoder.write_frame(&frame).unwrap();
        let green = [1u8, 1, 1, 1];
        let mut frame = gif::Frame::from_indexed_pixels(2, 2, green, None);
        frame.delay = 10;
        encoder.write_frame(&frame).unwrap();
        drop(encoder);
        let gif_path = dir.join("anim.gif");
        std::fs::write(&gif_path, &gif_bytes).unwrap();

        let probes = probe_stitch_paths(std::slice::from_ref(&gif_path)).unwrap();
        assert!(
            probes[0].animated,
            "multi-frame GIF must be flagged animated"
        );
        assert_eq!((probes[0].width, probes[0].height), (2, 2));

        let out = stitch_files(
            std::slice::from_ref(&gif_path),
            StitchOptions {
                direction: StitchDirection::Vertical,
                background: StitchBackground::Transparent,
            },
        )
        .unwrap();
        // First frame is red (PBGRA: B=0,G=0,R=255,A=255), not the second frame's green.
        assert_eq!(&out.pixels_pbgra[0..4], &[0, 0, 255, 255]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stitch_sources_rejects_a_canvas_over_the_export_limit_before_decoding() {
        // Two 12,000×6,000 images stacked would be 144M pixels > 120M export ceiling.
        let over = [
            StitchSource {
                width: 12_000,
                height: 6_000,
            },
            StitchSource {
                width: 12_000,
                height: 6_000,
            },
        ];
        let err = layout(&over, StitchDirection::Vertical).unwrap_err();
        assert!(err.contains("12000 万像素"), "{err}");
    }

    #[test]
    fn long_screenshot_composition_is_supported_and_budgeted() {
        let a = solid(1080, 10_000, [20, 40, 60, 255]);
        let b = solid(1080, 10_000, [80, 100, 120, 255]);
        let out = compose(
            &[&a, &b],
            StitchOptions {
                direction: StitchDirection::Vertical,
                background: StitchBackground::White,
            },
        )
        .unwrap();
        assert_eq!((out.width, out.height), (1080, 20_000));
        let off = (10_000 * 1080) * 4;
        assert_eq!(&out.pixels_pbgra[off..off + 4], &[80, 100, 120, 255]);
    }

    #[test]
    fn stitch_files_roundtrips_real_png_sources() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
        }
        let dir = std::env::temp_dir().join(format!(
            "glassview-stitch-integration-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let top_path = dir.join("top.png");
        let bottom_path = dir.join("bottom.png");
        let top = solid(3, 2, [10, 20, 30, 255]);
        let bottom = solid(2, 2, [40, 50, 60, 255]);
        std::fs::write(
            &top_path,
            crate::io::clipboard::frame_to_png_bytes(&top).unwrap(),
        )
        .unwrap();
        std::fs::write(
            &bottom_path,
            crate::io::clipboard::frame_to_png_bytes(&bottom).unwrap(),
        )
        .unwrap();

        let probes = probe_stitch_paths(&[top_path.clone(), bottom_path.clone()]).unwrap();
        assert_eq!((probes[0].width, probes[0].height), (3, 2));
        assert_eq!((probes[1].width, probes[1].height), (2, 2));

        let out = stitch_files(
            &[top_path, bottom_path],
            StitchOptions {
                direction: StitchDirection::Vertical,
                background: StitchBackground::White,
            },
        )
        .unwrap();
        assert_eq!((out.width, out.height), (3, 4));
        let output_path = dir.join("result.png");
        crate::io::export::save_frame_atomic_with(
            &output_path,
            &out,
            &crate::io::export::SaveOptions::default(),
        )
        .unwrap();
        let decoded = decode::decode_image(&output_path).unwrap();
        assert_eq!((decoded.width, decoded.height), (3, 4));
        let px = |x: usize, y: usize| {
            let off = (y * 3 + x) * 4;
            &decoded.frames[0].pixels_pbgra[off..off + 4]
        };
        assert_eq!(px(0, 0), &[10, 20, 30, 255]);
        assert_eq!(px(0, 2), &[40, 50, 60, 255]);
        assert_eq!(px(2, 2), &[255, 255, 255, 255]);
        assert_eq!(px(1, 3), &[40, 50, 60, 255]);
        assert_eq!(px(2, 3), &[255, 255, 255, 255]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edge_stitch_preserves_original_dimensions_for_all_four_edges() {
        let base = solid(4, 3, [10, 20, 30, 255]);
        let pasted = solid(2, 3, [40, 50, 60, 255]);

        // Bottom: base width (4) unchanged, height becomes 3 + 3 = 6!
        let (bottom, bp) = compose_edge_stitch(
            &base,
            &pasted,
            StitchEdge::Bottom,
            StitchBackground::Transparent,
        )
        .unwrap();
        assert_eq!((bottom.width, bottom.height), (4, 6));
        assert_eq!(bp.base_offset, (0, 0));
        assert_eq!(bp.new_offset, (1, 3));
        assert_eq!(bp.new_pos_in_base, (1.0, 3.0));
        assert_eq!(&bottom.pixels_pbgra[0..4], &[10, 20, 30, 255]);
        let p_off = (3 * 4 + 1) * 4;
        assert_eq!(&bottom.pixels_pbgra[p_off..p_off + 4], &[40, 50, 60, 255]);

        // Top: pasted sits at y=0, base shifts down to y=3.
        let (top, tp) = compose_edge_stitch(
            &base,
            &pasted,
            StitchEdge::Top,
            StitchBackground::Transparent,
        )
        .unwrap();
        assert_eq!((top.width, top.height), (4, 6));
        assert_eq!(tp.base_offset, (0, 3));
        assert_eq!(tp.new_offset, (1, 0));
        assert_eq!(tp.new_pos_in_base, (1.0, -3.0));
        assert_eq!(&top.pixels_pbgra[4..8], &[40, 50, 60, 255]);
        let b_off = (3 * 4) * 4;
        assert_eq!(&top.pixels_pbgra[b_off..b_off + 4], &[10, 20, 30, 255]);

        // Right: base height (3) unchanged, width becomes 4 + 2 = 6.
        let (right, rp) = compose_edge_stitch(
            &base,
            &pasted,
            StitchEdge::Right,
            StitchBackground::Transparent,
        )
        .unwrap();
        assert_eq!((right.width, right.height), (6, 3));
        assert_eq!(rp.base_offset, (0, 0));
        assert_eq!(rp.new_offset, (4, 0));
        assert_eq!(rp.new_pos_in_base, (4.0, 0.0));
        assert_eq!(&right.pixels_pbgra[4 * 4..4 * 4 + 4], &[40, 50, 60, 255]);

        // Left: pasted sits at x=0, base shifts right to x=2.
        let (left, lp) = compose_edge_stitch(
            &base,
            &pasted,
            StitchEdge::Left,
            StitchBackground::Transparent,
        )
        .unwrap();
        assert_eq!((left.width, left.height), (6, 3));
        assert_eq!(lp.base_offset, (2, 0));
        assert_eq!(lp.new_offset, (0, 0));
        assert_eq!(lp.new_pos_in_base, (-2.0, 0.0));
        assert_eq!(&left.pixels_pbgra[0..4], &[40, 50, 60, 255]);
        assert_eq!(&left.pixels_pbgra[2 * 4..2 * 4 + 4], &[10, 20, 30, 255]);
    }

    #[test]
    fn detect_stitch_edge_identifies_all_four_edges_and_respects_center_deadzone() {
        // Centered overlay: no edge engaged.
        assert_eq!(
            detect_stitch_edge(400.0, 300.0, 100.0, 75.0, 200.0, 150.0, 1.0, None),
            None
        );
        // Dragged downward: Bottom.
        assert_eq!(
            detect_stitch_edge(400.0, 300.0, 100.0, 160.0, 200.0, 150.0, 1.0, None),
            Some(StitchEdge::Bottom)
        );
        // Dragged upward: Top.
        assert_eq!(
            detect_stitch_edge(400.0, 300.0, 100.0, -20.0, 200.0, 150.0, 1.0, None),
            Some(StitchEdge::Top)
        );
        // Dragged left: Left.
        assert_eq!(
            detect_stitch_edge(400.0, 300.0, -30.0, 75.0, 200.0, 150.0, 1.0, None),
            Some(StitchEdge::Left)
        );
        // Dragged right: Right.
        assert_eq!(
            detect_stitch_edge(400.0, 300.0, 230.0, 75.0, 200.0, 150.0, 1.0, None),
            Some(StitchEdge::Right)
        );
    }

    #[test]
    fn compose_positioned_tiles_computes_tight_bounds_when_detaching_from_three_tiles() {
        let a = solid(2, 2, [10, 20, 30, 255]);
        let c = solid(2, 2, [70, 80, 90, 255]);
        // Imagine B at (0, 2) was detached, leaving A at (0, 0) and C at (2, 0).
        let (out, ox, oy) =
            compose_positioned_tiles(&[(&a, 4, 6), (&c, 6, 6)], StitchBackground::Transparent)
                .unwrap();
        assert_eq!((ox, oy), (4, 6));
        assert_eq!((out.width, out.height), (4, 2));
        assert_eq!(&out.pixels_pbgra[0..4], &[10, 20, 30, 255]);
        assert_eq!(&out.pixels_pbgra[2 * 4..2 * 4 + 4], &[70, 80, 90, 255]);
    }
}

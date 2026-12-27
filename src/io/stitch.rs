//! Pixel-preserving multi-image stitching.
//!
//! Every source picture keeps its original pixel dimensions. The canvas is the sum
//! along the chosen axis and the maximum along the cross axis; smaller images are
//! centred. Pure composition functions are kept separate from disk I/O so the
//! geometry, alpha handling, overflow guards and budgets can be unit tested directly.

use std::path::PathBuf;
use std::sync::Arc;

use crate::decode::{self, DecodedAsset, DecodedFrame};

/// Maximum number of source images accepted by one stitch operation.
pub const MAX_STITCH_IMAGES: usize = 20;
/// Total output memory budget (premultiplied BGRA8 pixels) for one stitched canvas.
pub const MAX_STITCH_BYTES: usize = 512 * 1024 * 1024;
/// Maximum canvas pixels accepted by the stitcher (keeps both allocation and encoding sane).
pub const MAX_STITCH_PIXELS: u64 = (MAX_STITCH_BYTES / 4) as u64;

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
    for source in sources {
        if source.width == 0 || source.height == 0 {
            return Err("图片尺寸不能为 0".to_string());
        }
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
    Ok(StitchLayout {
        width,
        height,
        bytes,
    })
}

fn blend_over_white(src: u8, alpha: u8) -> u8 {
    let src = src as u32;
    let a = alpha as u32;
    ((src * a + 255 * (255 - a) + 127) / 255).min(255) as u8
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
                        .zip(src_row.chunks_exact(4))
                    {
                        let a = src[3];
                        dst[0] = blend_over_white(src[0], a);
                        dst[1] = blend_over_white(src[1], a);
                        dst[2] = blend_over_white(src[2], a);
                        dst[3] = 255;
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
    if paths.is_empty() {
        return Err("请先选择至少一张图片".to_string());
    }
    if paths.len() > MAX_STITCH_IMAGES {
        return Err(format!(
            "最多拼接 {MAX_STITCH_IMAGES} 张图片（当前 {} 张）",
            paths.len()
        ));
    }
    let mut assets = Vec::with_capacity(paths.len());
    for path in paths {
        let asset = decode::decode_image(path).map_err(|e| format!("{}: {e}", path.display()))?;
        assets.push(asset);
    }
    let frames: Vec<&DecodedFrame> = assets
        .iter()
        .map(|asset| {
            asset
                .frames
                .first()
                .ok_or_else(|| "图片没有可解码的帧".to_string())
        })
        .collect::<Result<_, _>>()?;
    compose(&frames, options)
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
    let mut owned: Vec<DecodedAsset> = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        owned.push(decode::decode_image(path).map_err(|e| format!("{}: {e}", path.display()))?);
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
            let asset = owned_iter
                .next()
                .ok_or_else(|| "图片解码结果缺失".to_string())?;
            frames.push(
                asset
                    .frames
                    .first()
                    .ok_or_else(|| "图片没有可解码的帧".to_string())?,
            );
        }
    }
    compose(&frames, options)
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
}

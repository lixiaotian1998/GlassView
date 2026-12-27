use std::io::Cursor;

use super::{rgba_to_pbgra, DecodedAsset, DecodedFrame};

/// Cap animated frames in memory to prevent runaway RAM on pathological multi-thousand-frame GIFs.
const MAX_ANIM_FRAMES: usize = 300;
const MAX_ANIM_BYTES: usize = 160 * 1024 * 1024;

pub fn decode_gif(raw: &[u8]) -> Result<DecodedAsset, String> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = opts
        .read_info(Cursor::new(raw))
        .map_err(|e| format!("GIF header decode failed: {e}"))?;

    let canvas_w = decoder.width() as u32;
    let canvas_h = decoder.height() as u32;
    if canvas_w == 0 || canvas_h == 0 {
        return Err("GIF has zero dimensions".to_string());
    }

    let canvas_len = (canvas_w as usize) * (canvas_h as usize) * 4;
    let mut canvas = vec![0u8; canvas_len];
    let mut prev_canvas = canvas.clone();
    let mut frames = Vec::new();
    let mut total_bytes = 0usize;

    while let Some(frame) = decoder
        .read_next_frame()
        .map_err(|e| format!("GIF frame decode failed: {e}"))?
    {
        if frame.dispose == gif::DisposalMethod::Previous {
            prev_canvas.copy_from_slice(&canvas);
        }

        let fw = frame.width as u32;
        let fh = frame.height as u32;
        let fx = frame.left as u32;
        let fy = frame.top as u32;

        // Composite sub-frame RGBA onto full canvas
        for row in 0..fh {
            let dy = fy + row;
            if dy >= canvas_h {
                break;
            }
            for col in 0..fw {
                let dx = fx + col;
                if dx >= canvas_w {
                    break;
                }
                let src_idx = ((row * fw + col) * 4) as usize;
                let a = frame.buffer[src_idx + 3];
                if a == 0 {
                    continue;
                }
                let dst_idx = ((dy * canvas_w + dx) * 4) as usize;
                canvas[dst_idx..dst_idx + 4].copy_from_slice(&frame.buffer[src_idx..src_idx + 4]);
            }
        }

        let delay_ms = match frame.delay {
            0 | 1 => 100, // Browser standard fallback for 0/10ms GIF delays
            d => (d as u32) * 10,
        };

        let pbgra = rgba_to_pbgra(&canvas);
        total_bytes += pbgra.len();
        frames.push(DecodedFrame {
            width: canvas_w,
            height: canvas_h,
            pixels_pbgra: pbgra,
            delay_ms,
        });

        match frame.dispose {
            gif::DisposalMethod::Background => {
                for row in 0..fh {
                    let dy = fy + row;
                    if dy >= canvas_h {
                        break;
                    }
                    for col in 0..fw {
                        let dx = fx + col;
                        if dx >= canvas_w {
                            break;
                        }
                        let dst_idx = ((dy * canvas_w + dx) * 4) as usize;
                        canvas[dst_idx..dst_idx + 4].fill(0);
                    }
                }
            }
            gif::DisposalMethod::Previous => {
                canvas.copy_from_slice(&prev_canvas);
            }
            _ => {}
        }

        if frames.len() >= MAX_ANIM_FRAMES || total_bytes >= MAX_ANIM_BYTES {
            break;
        }
    }

    if frames.is_empty() {
        return Err("GIF contained no frames".to_string());
    }

    let label = if frames.len() > 1 {
        format!("GIF · {} 帧", frames.len())
    } else {
        "GIF".to_string()
    };

    Ok(DecodedAsset {
        width: canvas_w,
        height: canvas_h,
        frames,
        format_label: label,
        decode_ms: 0,
        svg_tree: None,
        svg_raster_scale: 1.0,
    })
}

/// Decodes only the first GIF frame. The stitcher never needs the animation timeline,
/// so this avoids keeping up to `MAX_ANIM_FRAMES` full-canvas buffers alive.
pub fn decode_gif_first_frame(raw: &[u8]) -> Result<DecodedFrame, String> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = opts
        .read_info(Cursor::new(raw))
        .map_err(|e| format!("GIF header decode failed: {e}"))?;

    let canvas_w = decoder.width() as u32;
    let canvas_h = decoder.height() as u32;
    if canvas_w == 0 || canvas_h == 0 {
        return Err("GIF has zero dimensions".to_string());
    }

    let canvas_len = (canvas_w as usize)
        .checked_mul(canvas_h as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "GIF canvas size overflow".to_string())?;
    let mut canvas = vec![0u8; canvas_len];

    let frame = decoder
        .read_next_frame()
        .map_err(|e| format!("GIF frame decode failed: {e}"))?
        .ok_or_else(|| "GIF contained no frames".to_string())?;

    let fw = frame.width as u32;
    let fh = frame.height as u32;
    let fx = frame.left as u32;
    let fy = frame.top as u32;
    for row in 0..fh {
        let dy = fy + row;
        if dy >= canvas_h {
            break;
        }
        for col in 0..fw {
            let dx = fx + col;
            if dx >= canvas_w {
                break;
            }
            let src_idx = ((row * fw + col) * 4) as usize;
            let a = frame.buffer[src_idx + 3];
            if a == 0 {
                continue;
            }
            let dst_idx = ((dy * canvas_w + dx) * 4) as usize;
            canvas[dst_idx..dst_idx + 4].copy_from_slice(&frame.buffer[src_idx..src_idx + 4]);
        }
    }

    let delay_ms = match frame.delay {
        0 | 1 => 100,
        d => (d as u32) * 10,
    };
    Ok(DecodedFrame {
        width: canvas_w,
        height: canvas_h,
        pixels_pbgra: rgba_to_pbgra(&canvas),
        delay_ms,
    })
}

pub fn decode_webp(raw: &[u8]) -> Result<DecodedAsset, String> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(raw))
        .map_err(|e| format!("WebP decode failed: {e}"))?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err("WebP has zero dimensions".to_string());
    }
    let has_alpha = decoder.has_alpha();
    let bpp = if has_alpha { 4 } else { 3 };
    let buf_size = (w as usize) * (h as usize) * bpp;

    let mut frames = Vec::new();
    if decoder.is_animated() {
        let mut total_bytes = 0usize;
        let mut raw_buf = vec![0u8; buf_size];
        loop {
            match decoder.read_frame(&mut raw_buf) {
                Ok(delay_ms) => {
                    let pbgra = if has_alpha {
                        rgba_to_pbgra(&raw_buf)
                    } else {
                        rgb_to_pbgra(&raw_buf)
                    };
                    total_bytes += pbgra.len();
                    frames.push(DecodedFrame {
                        width: w,
                        height: h,
                        pixels_pbgra: pbgra,
                        delay_ms: if delay_ms == 0 { 100 } else { delay_ms },
                    });
                    if frames.len() >= MAX_ANIM_FRAMES || total_bytes >= MAX_ANIM_BYTES {
                        break;
                    }
                }
                Err(image_webp::DecodingError::NoMoreFrames) => break,
                Err(e) => {
                    if frames.is_empty() {
                        return Err(format!("WebP animated frame failed: {e}"));
                    }
                    break;
                }
            }
        }
    } else {
        let mut raw_buf = vec![0u8; buf_size];
        decoder
            .read_image(&mut raw_buf)
            .map_err(|e| format!("WebP read_image failed: {e}"))?;
        let pbgra = if has_alpha {
            rgba_to_pbgra(&raw_buf)
        } else {
            rgb_to_pbgra(&raw_buf)
        };
        frames.push(DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: pbgra,
            delay_ms: 0,
        });
    }

    if frames.is_empty() {
        return Err("WebP contained no image data".to_string());
    }

    let label = if frames.len() > 1 {
        format!("WebP · {} 帧", frames.len())
    } else {
        "WebP".to_string()
    };

    Ok(DecodedAsset {
        width: w,
        height: h,
        frames,
        format_label: label,
        decode_ms: 0,
        svg_tree: None,
        svg_raster_scale: 1.0,
    })
}

/// Decodes only the first WebP image. `image_webp::read_image` is documented to return
/// the first frame for animations, so the stitcher never walks the whole timeline.
pub fn decode_webp_first_frame(raw: &[u8]) -> Result<DecodedFrame, String> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(raw))
        .map_err(|e| format!("WebP decode failed: {e}"))?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err("WebP has zero dimensions".to_string());
    }
    let has_alpha = decoder.has_alpha();
    let bpp = if has_alpha { 4 } else { 3 };
    let buf_size = (w as usize)
        .checked_mul(h as usize)
        .and_then(|pixels| pixels.checked_mul(bpp))
        .ok_or_else(|| "WebP buffer size overflow".to_string())?;
    let mut raw_buf = vec![0u8; buf_size];
    decoder
        .read_image(&mut raw_buf)
        .map_err(|e| format!("WebP read_image failed: {e}"))?;
    let pixels_pbgra = if has_alpha {
        rgba_to_pbgra(&raw_buf)
    } else {
        rgb_to_pbgra(&raw_buf)
    };
    Ok(DecodedFrame {
        width: w,
        height: h,
        pixels_pbgra,
        delay_ms: 0,
    })
}

fn rgb_to_pbgra(rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity((rgb.len() / 3) * 4);
    for px in rgb.as_chunks::<3>().0 {
        out.push(px[2]);
        out.push(px[1]);
        out.push(px[0]);
        out.push(255);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a two-frame 2×2 animated GIF: frame 0 is opaque red, frame 1 is opaque green.
    fn two_frame_gif() -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = gif::Encoder::new(&mut out, 2, 2, &[255, 0, 0, 0, 255, 0]).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();

        let red = [0u8, 0, 0, 0];
        let mut frame = gif::Frame::from_indexed_pixels(2, 2, red, None);
        frame.delay = 10;
        encoder.write_frame(&frame).unwrap();

        let green = [1u8, 1, 1, 1];
        let mut frame = gif::Frame::from_indexed_pixels(2, 2, green, None);
        frame.delay = 10;
        encoder.write_frame(&frame).unwrap();
        drop(encoder);
        out
    }

    #[test]
    fn gif_first_frame_decode_does_not_keep_later_frames() {
        let raw = two_frame_gif();
        let full = decode_gif(&raw).unwrap();
        assert_eq!(full.frames.len(), 2);
        let first = decode_gif_first_frame(&raw).unwrap();
        assert_eq!((first.width, first.height), (2, 2));
        assert_eq!(first.pixels_pbgra, full.frames[0].pixels_pbgra);
        // Frame 0 is red: premultiplied BGRA has B=0, G=0, R=255, A=255.
        assert_eq!(&first.pixels_pbgra[0..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn gif_first_frame_matches_full_decode_for_subframe_disposal() {
        // A 2×2 logical screen where the first frame only paints a 1×1 top-left sub-frame.
        let mut out = Vec::new();
        let mut encoder = gif::Encoder::new(&mut out, 2, 2, &[255, 0, 0, 0, 255, 0]).unwrap();
        let mut frame = gif::Frame::from_indexed_pixels(1, 1, [0], None);
        frame.left = 0;
        frame.top = 0;
        frame.delay = 5;
        encoder.write_frame(&frame).unwrap();
        drop(encoder);
        let full = decode_gif(&out).unwrap();
        let first = decode_gif_first_frame(&out).unwrap();
        assert_eq!((first.width, first.height), (2, 2));
        assert_eq!(first.pixels_pbgra, full.frames[0].pixels_pbgra);
    }
}

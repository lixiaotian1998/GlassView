use super::{rgba_to_pbgra, DecodedAsset, DecodedFrame};

/// Zero-dependency pure-Rust QOI decoder (https://qoiformat.org/qoi-specification.pdf).
pub fn decode_qoi(data: &[u8]) -> Result<DecodedAsset, String> {
    if data.len() < 22 || &data[0..4] != b"qoif" {
        return Err("Invalid QOI header".to_string());
    }
    let width = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    let height = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
    if width == 0 || height == 0 {
        return Err("QOI has zero dimensions".to_string());
    }
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or("QOI pixel overflow")?;

    let mut out_rgba = vec![0u8; pixel_count * 4];
    let mut index = [[0u8; 4]; 64];
    let mut px = [0u8, 0u8, 0u8, 255u8];
    let mut pos = 14usize;
    let end = data.len().saturating_sub(8);
    let mut run = 0usize;

    for out_px in out_rgba.as_chunks_mut::<4>().0 {
        if run > 0 {
            run -= 1;
        } else if pos < end {
            let b1 = data[pos];
            pos += 1;
            if b1 == 0xFE && pos + 2 < data.len() {
                px[0] = data[pos];
                px[1] = data[pos + 1];
                px[2] = data[pos + 2];
                pos += 3;
            } else if b1 == 0xFF && pos + 3 < data.len() {
                px[0] = data[pos];
                px[1] = data[pos + 1];
                px[2] = data[pos + 2];
                px[3] = data[pos + 3];
                pos += 4;
            } else {
                match b1 & 0xC0 {
                    0x00 => {
                        px = index[(b1 & 0x3F) as usize];
                    }
                    0x40 => {
                        px[0] = px[0].wrapping_add(((b1 >> 4) & 0x03).wrapping_sub(2));
                        px[1] = px[1].wrapping_add(((b1 >> 2) & 0x03).wrapping_sub(2));
                        px[2] = px[2].wrapping_add((b1 & 0x03).wrapping_sub(2));
                    }
                    0x80 if pos < data.len() => {
                        let b2 = data[pos];
                        pos += 1;
                        let vg = (b1 & 0x3F).wrapping_sub(32);
                        px[0] =
                            px[0].wrapping_add(vg.wrapping_sub(8).wrapping_add((b2 >> 4) & 0x0F));
                        px[1] = px[1].wrapping_add(vg);
                        px[2] = px[2].wrapping_add(vg.wrapping_sub(8).wrapping_add(b2 & 0x0F));
                    }
                    0xC0 => {
                        run = (b1 & 0x3F) as usize;
                    }
                    _ => {}
                }
            }
            let hash = (px[0] as usize * 3
                + px[1] as usize * 5
                + px[2] as usize * 7
                + px[3] as usize * 11)
                & 63;
            index[hash] = px;
        }
        out_px.copy_from_slice(&px);
    }

    Ok(DecodedAsset {
        width,
        height,
        frames: vec![DecodedFrame {
            width,
            height,
            pixels_pbgra: rgba_to_pbgra(&out_rgba),
            delay_ms: 0,
        }],
        format_label: "QOI".to_string(),
        decode_ms: 0,
        svg_tree: None,
        svg_raster_scale: 1.0,
    })
}

/// Zero-dependency pure-Rust PSD composite preview decoder (reads PSD's merged `Image Data` section).
pub fn decode_psd(data: &[u8]) -> Result<DecodedAsset, String> {
    if data.len() < 26 || &data[0..4] != b"8BPS" {
        return Err("Invalid PSD signature".to_string());
    }
    let version = u16::from_be_bytes([data[4], data[5]]);
    if version != 1 {
        return Err(format!("Unsupported PSD version: {version}"));
    }
    let channels = u16::from_be_bytes([data[12], data[13]]) as usize;
    let height = u32::from_be_bytes([data[14], data[15], data[16], data[17]]);
    let width = u32::from_be_bytes([data[18], data[19], data[20], data[21]]);
    let depth = u16::from_be_bytes([data[22], data[23]]);
    let color_mode = u16::from_be_bytes([data[24], data[25]]); // 1=Grayscale, 3=RGB

    if width == 0 || height == 0 {
        return Err("PSD has zero dimensions".to_string());
    }
    if depth != 8 && depth != 16 {
        return Err(format!("Unsupported PSD bit depth: {depth}"));
    }
    if color_mode != 1 && color_mode != 3 {
        return Err(format!(
            "Unsupported PSD color mode: {color_mode} (RGB/Grayscale supported)"
        ));
    }

    let mut pos = 26usize;
    // Skip Color Mode Data, Image Resources, Layer & Mask Info sections
    for _ in 0..3 {
        if pos + 4 > data.len() {
            return Err("Truncated PSD section header".to_string());
        }
        let sec_len =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        pos = pos.checked_add(4 + sec_len).ok_or("PSD section overflow")?;
        if pos > data.len() {
            return Err("Truncated PSD section body".to_string());
        }
    }

    if pos + 2 > data.len() {
        return Err("Missing PSD Image Data compression header".to_string());
    }
    let compression = u16::from_be_bytes([data[pos], data[pos + 1]]);
    pos += 2;

    let bytes_per_sample = (depth / 8) as usize;
    let row_bytes = (width as usize) * bytes_per_sample;
    let plane_bytes = row_bytes * (height as usize);
    let needed_channels = if color_mode == 1 {
        channels.min(2)
    } else {
        channels.min(4)
    };

    let mut planes = vec![vec![0u8; plane_bytes]; needed_channels];

    match compression {
        0 => {
            // Raw planar data
            for plane in planes.iter_mut().take(needed_channels) {
                let end = pos + plane_bytes;
                if end > data.len() {
                    return Err("Truncated PSD raw image data".to_string());
                }
                plane.copy_from_slice(&data[pos..end]);
                pos = end;
            }
        }
        1 => {
            // PackBits RLE planar data: first `channels * height` u16 row byte-counts
            let total_rows = channels * (height as usize);
            let counts_bytes = total_rows * 2;
            if pos + counts_bytes > data.len() {
                return Err("Truncated PSD RLE row lengths".to_string());
            }
            let counts_start = pos;
            pos += counts_bytes;

            for (ch, plane) in planes.iter_mut().enumerate().take(channels) {
                for row in 0..(height as usize) {
                    let idx = counts_start + (ch * (height as usize) + row) * 2;
                    let rle_len = u16::from_be_bytes([data[idx], data[idx + 1]]) as usize;
                    if pos + rle_len > data.len() {
                        return Err("Truncated PSD RLE scanline".to_string());
                    }
                    if ch < needed_channels {
                        let dst = &mut plane[row * row_bytes..(row + 1) * row_bytes];
                        decode_packbits(&data[pos..pos + rle_len], dst);
                    }
                    pos += rle_len;
                }
            }
        }
        _ => return Err(format!("Unsupported PSD compression method: {compression}")),
    }

    let pixel_count = (width as usize) * (height as usize);
    let mut rgba = vec![255u8; pixel_count * 4];
    for i in 0..pixel_count {
        let s = i * bytes_per_sample;
        if color_mode == 1 {
            let g = planes[0][s];
            let a = if needed_channels >= 2 {
                planes[1][s]
            } else {
                255
            };
            rgba[i * 4] = g;
            rgba[i * 4 + 1] = g;
            rgba[i * 4 + 2] = g;
            rgba[i * 4 + 3] = a;
        } else {
            rgba[i * 4] = planes[0][s];
            rgba[i * 4 + 1] = if needed_channels >= 2 {
                planes[1][s]
            } else {
                planes[0][s]
            };
            rgba[i * 4 + 2] = if needed_channels >= 3 {
                planes[2][s]
            } else {
                planes[0][s]
            };
            rgba[i * 4 + 3] = if needed_channels >= 4 {
                planes[3][s]
            } else {
                255
            };
        }
    }

    Ok(DecodedAsset {
        width,
        height,
        frames: vec![DecodedFrame {
            width,
            height,
            pixels_pbgra: rgba_to_pbgra(&rgba),
            delay_ms: 0,
        }],
        format_label: "PSD".to_string(),
        decode_ms: 0,
        svg_tree: None,
        svg_raster_scale: 1.0,
    })
}

fn decode_packbits(src: &[u8], dst: &mut [u8]) {
    let mut si = 0usize;
    let mut di = 0usize;
    while si < src.len() && di < dst.len() {
        let header = src[si] as i8;
        si += 1;
        if header >= 0 {
            let count = (header as usize) + 1;
            let n = count.min(src.len() - si).min(dst.len() - di);
            dst[di..di + n].copy_from_slice(&src[si..si + n]);
            si += n;
            di += n;
        } else if header != -128 {
            let count = (1 - header as i32) as usize;
            if si >= src.len() {
                break;
            }
            let val = src[si];
            si += 1;
            let n = count.min(dst.len() - di);
            dst[di..di + n].fill(val);
            di += n;
        }
    }
}

/// Zero-dependency pure-Rust TGA decoder (Uncompressed & RLE 24/32-bit Truecolor + 8-bit Gray).
pub fn decode_tga(data: &[u8]) -> Result<DecodedAsset, String> {
    if data.len() < 18 {
        return Err("TGA file too short".to_string());
    }
    let id_len = data[0] as usize;
    let color_map_type = data[1];
    let img_type = data[2];
    let cm_len = u16::from_le_bytes([data[5], data[6]]) as usize;
    let cm_entry_bits = data[7] as usize;
    let width = u16::from_le_bytes([data[12], data[13]]) as u32;
    let height = u16::from_le_bytes([data[14], data[15]]) as u32;
    let bpp = data[16];
    let descriptor = data[17];
    let top_origin = (descriptor & 0x20) != 0;

    if width == 0 || height == 0 {
        return Err("TGA has zero dimensions".to_string());
    }
    if !matches!(img_type, 2 | 3 | 10 | 11) {
        return Err(format!("Unsupported TGA image type: {img_type}"));
    }
    let bytes_pp = match bpp {
        8 => 1usize,
        24 => 3usize,
        32 => 4usize,
        _ => return Err(format!("Unsupported TGA bpp: {bpp}")),
    };

    let cm_bytes = if color_map_type != 0 {
        cm_len * cm_entry_bits.div_ceil(8)
    } else {
        0
    };
    let mut pos = 18 + id_len + cm_bytes;
    if pos > data.len() {
        return Err("Truncated TGA header".to_string());
    }

    let pixel_count = (width as usize) * (height as usize);
    let mut raw_rgba = vec![0u8; pixel_count * 4];
    let is_rle = img_type == 10 || img_type == 11;

    let mut i = 0usize;
    while i < pixel_count && pos < data.len() {
        if is_rle {
            let hdr = data[pos];
            pos += 1;
            let count = ((hdr & 0x7F) as usize) + 1;
            if (hdr & 0x80) != 0 {
                if pos + bytes_pp > data.len() {
                    break;
                }
                let px = read_tga_pixel(&data[pos..pos + bytes_pp], bytes_pp);
                pos += bytes_pp;
                for _ in 0..count {
                    if i >= pixel_count {
                        break;
                    }
                    raw_rgba[i * 4..i * 4 + 4].copy_from_slice(&px);
                    i += 1;
                }
            } else {
                for _ in 0..count {
                    if i >= pixel_count || pos + bytes_pp > data.len() {
                        break;
                    }
                    let px = read_tga_pixel(&data[pos..pos + bytes_pp], bytes_pp);
                    pos += bytes_pp;
                    raw_rgba[i * 4..i * 4 + 4].copy_from_slice(&px);
                    i += 1;
                }
            }
        } else {
            if pos + bytes_pp > data.len() {
                break;
            }
            let px = read_tga_pixel(&data[pos..pos + bytes_pp], bytes_pp);
            pos += bytes_pp;
            raw_rgba[i * 4..i * 4 + 4].copy_from_slice(&px);
            i += 1;
        }
    }

    // Flip vertically if bottom-left origin (standard TGA default)
    if !top_origin {
        let row_bytes = (width as usize) * 4;
        for y in 0..(height as usize / 2) {
            let top = y * row_bytes;
            let bot = (height as usize - 1 - y) * row_bytes;
            for k in 0..row_bytes {
                raw_rgba.swap(top + k, bot + k);
            }
        }
    }

    Ok(DecodedAsset {
        width,
        height,
        frames: vec![DecodedFrame {
            width,
            height,
            pixels_pbgra: rgba_to_pbgra(&raw_rgba),
            delay_ms: 0,
        }],
        format_label: "TGA".to_string(),
        decode_ms: 0,
        svg_tree: None,
        svg_raster_scale: 1.0,
    })
}

fn read_tga_pixel(src: &[u8], bpp: usize) -> [u8; 4] {
    match bpp {
        1 => [src[0], src[0], src[0], 255],
        3 => [src[2], src[1], src[0], 255],
        _ => [src[2], src[1], src[0], src[3]],
    }
}

/// Zero-dependency binary Netpbm decoder (P5 PGM / P6 PPM).
pub fn decode_pnm(data: &[u8]) -> Result<DecodedAsset, String> {
    if data.len() < 7 || data[0] != b'P' || !matches!(data[1], b'5' | b'6') {
        return Err("Unsupported PNM header (supports P5/P6)".to_string());
    }
    let is_rgb = data[1] == b'6';
    let mut pos = 2usize;

    let mut tokens = [0u32; 3];
    for slot in &mut tokens {
        // Skip whitespace and `#` comments
        while pos < data.len() {
            if data[pos] == b'#' {
                while pos < data.len() && data[pos] != b'\n' {
                    pos += 1;
                }
            } else if data[pos].is_ascii_whitespace() {
                pos += 1;
            } else {
                break;
            }
        }
        let start = pos;
        while pos < data.len() && !data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let s = std::str::from_utf8(&data[start..pos]).map_err(|_| "Invalid PNM header text")?;
        *slot = s.parse::<u32>().map_err(|_| "Invalid PNM number")?;
    }
    // Skip single whitespace delimiter after maxval
    if pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }

    let [width, height, maxval] = tokens;
    if width == 0 || height == 0 || maxval == 0 || maxval > 255 {
        return Err("Unsupported PNM dimensions or maxval".to_string());
    }
    let pixel_count = (width as usize) * (height as usize);
    let mut pbgra = vec![255u8; pixel_count * 4];
    let payload = &data[pos..];

    if is_rgb {
        if payload.len() < pixel_count * 3 {
            return Err("Truncated P6 PPM payload".to_string());
        }
        for i in 0..pixel_count {
            pbgra[i * 4] = payload[i * 3 + 2];
            pbgra[i * 4 + 1] = payload[i * 3 + 1];
            pbgra[i * 4 + 2] = payload[i * 3];
            pbgra[i * 4 + 3] = 255;
        }
    } else {
        if payload.len() < pixel_count {
            return Err("Truncated P5 PGM payload".to_string());
        }
        for i in 0..pixel_count {
            let g = payload[i];
            pbgra[i * 4] = g;
            pbgra[i * 4 + 1] = g;
            pbgra[i * 4 + 2] = g;
            pbgra[i * 4 + 3] = 255;
        }
    }

    Ok(DecodedAsset {
        width,
        height,
        frames: vec![DecodedFrame {
            width,
            height,
            pixels_pbgra: pbgra,
            delay_ms: 0,
        }],
        format_label: if is_rgb { "PPM" } else { "PGM" }.to_string(),
        decode_ms: 0,
        svg_tree: None,
        svg_raster_scale: 1.0,
    })
}

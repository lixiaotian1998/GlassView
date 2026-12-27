use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::core::{GUID, PCWSTR, PWSTR, VARIANT};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory1, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatBmp, GUID_ContainerFormatJpeg,
    GUID_ContainerFormatPng, GUID_ContainerFormatTiff, GUID_WICPixelFormat32bppPBGRA,
    IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapEncoderNoCache,
};
use windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACE_FILE_FLAGS};
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VT_R4;

use crate::app::config::JPEG_QUALITY_DEFAULT;
use crate::decode::exif::{self, SourceExif};
use crate::decode::DecodedFrame;
use crate::editor::document::{AnnotationDocument, RectF};
use crate::render::annotations::{create_dwrite_factory, draw_annotation_item};

/// Upper bound for an offscreen export/composite buffer. Keeping this explicit prevents a
/// corrupt crop or oversized source from turning into a multi-gigabyte allocation.
pub const MAX_EXPORT_PIXELS: u64 = 120_000_000;

fn checked_output_buffer(width: u32, height: u32) -> Result<(u32, usize), String> {
    let stride = width
        .checked_mul(4)
        .ok_or_else(|| format!("导出尺寸溢出: {width}×{height} 的行跨度超出 32 位范围"))?;
    let pixels = (width as u64)
        .checked_mul(height as u64)
        .ok_or_else(|| format!("导出尺寸溢出: {width}×{height}"))?;
    if pixels > MAX_EXPORT_PIXELS {
        return Err(format!(
            "导出图片过大: {width}×{height}（{} 万像素，上限 {} 万像素）",
            pixels / 10_000,
            MAX_EXPORT_PIXELS / 10_000
        ));
    }
    let bytes = (stride as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| format!("导出缓冲溢出: {width}×{height}"))?;
    Ok((stride, bytes))
}

/// Composites the original frame + non-destructive crop + rotation/flip + all vector annotations
/// onto an offscreen Direct2D/WIC target, returning a pixel-accurate `DecodedFrame`.
pub fn composite_document(
    frame: &DecodedFrame,
    doc: &AnnotationDocument,
) -> Result<DecodedFrame, String> {
    let src_stride = frame
        .width
        .checked_mul(4)
        .ok_or_else(|| "源图尺寸溢出".to_string())?;
    let expected_src = (src_stride as usize)
        .checked_mul(frame.height as usize)
        .ok_or_else(|| "源图缓冲尺寸溢出".to_string())?;
    if frame.pixels_pbgra.len() < expected_src {
        return Err("源图像素缓冲长度不足".to_string());
    }
    let crop = doc
        .crop
        .map(|c| c.clamp_to_image(frame.width as f32, frame.height as f32))
        .unwrap_or(RectF {
            x: 0.0,
            y: 0.0,
            w: frame.width as f32,
            h: frame.height as f32,
        });

    let cw = crop.w.round().max(1.0) as u32;
    let ch = crop.h.round().max(1.0) as u32;
    let (out_w, out_h) = if doc.rotation_quarter % 2 == 1 {
        (ch, cw)
    } else {
        (cw, ch)
    };
    let (out_stride, out_bytes) = checked_output_buffer(out_w, out_h)?;

    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory failed: {e}"))?;

        let wic_bmp = wic
            .CreateBitmap(
                out_w,
                out_h,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )
            .map_err(|e| format!("WIC CreateBitmap failed: {e}"))?;

        let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
            .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };

        let rt = d2d_factory
            .CreateWicBitmapRenderTarget(&wic_bmp, &rt_props)
            .map_err(|e| format!("CreateWicBitmapRenderTarget failed: {e}"))?;

        let src_props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let src_bmp = rt
            .CreateBitmap(
                D2D_SIZE_U {
                    width: frame.width,
                    height: frame.height,
                },
                Some(frame.pixels_pbgra.as_ptr() as *const _),
                src_stride,
                &src_props,
            )
            .map_err(|e| format!("CreateBitmap failed: {e}"))?;

        let dwrite = create_dwrite_factory();

        // Build transform: map crop center in image space -> output center, applying flip_h and rotation
        let cx = crop.x + crop.w * 0.5;
        let cy = crop.y + crop.h * 0.5;
        let ox = out_w as f32 * 0.5;
        let oy = out_h as f32 * 0.5;
        let angle = (doc.rotation_quarter as f32) * std::f32::consts::FRAC_PI_2;
        let cos = angle.cos();
        let sin = angle.sin();
        let fx = if doc.flip_h { -1.0f32 } else { 1.0f32 };

        let m11 = fx * cos;
        let m12 = fx * sin;
        let m21 = -sin;
        let m22 = cos;
        let m31 = ox - (cx * m11 + cy * m21);
        let m32 = oy - (cx * m12 + cy * m22);

        rt.BeginDraw();
        rt.SetTransform(&Matrix3x2 {
            M11: m11,
            M12: m12,
            M21: m21,
            M22: m22,
            M31: m31,
            M32: m32,
        });

        rt.DrawBitmap(
            &src_bmp,
            Some(&D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: frame.width as f32,
                bottom: frame.height as f32,
            }),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        );

        for item in &doc.items {
            draw_annotation_item(&rt, &d2d_factory, dwrite.as_ref(), Some(frame), item);
        }

        rt.EndDraw(None, None)
            .map_err(|e| format!("Offscreen EndDraw failed: {e}"))?;

        let mut pixels = vec![0u8; out_bytes];
        wic_bmp
            .CopyPixels(std::ptr::null(), out_stride, &mut pixels)
            .map_err(|e| format!("WIC CopyPixels failed: {e}"))?;

        Ok(DecodedFrame {
            width: out_w,
            height: out_h,
            pixels_pbgra: pixels,
            delay_ms: 0,
        })
    }
}

/// P2-3: options for `save_frame_atomic_with`.
#[derive(Clone, Debug)]
pub struct SaveOptions {
    /// JPEG encoder quality 60..=100 (WIC `IPropertyBag2` "ImageQuality", 0.0..=1.0).
    /// Ignored by every other format: PNG / WebP are lossless, BMP has no quality knob.
    pub jpeg_quality: u32,
    /// EXIF lifted from the source image (camera / ISO / capture time ...). Written back
    /// with Orientation forced to 1 — see `decode::exif::SourceExif`.
    pub exif: Option<SourceExif>,
}

impl Default for SaveOptions {
    fn default() -> Self {
        Self {
            jpeg_quality: JPEG_QUALITY_DEFAULT,
            exif: None,
        }
    }
}

/// Returns true if `path`'s extension supports direct crash-safe overwrite via an encoder.
/// P2-3 adds `.webp` (lossless, pure-Rust `image-webp` encoder).
pub fn is_direct_writable_format(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "bmp" | "tif" | "tiff" | "webp"
    )
}

/// P2-3: crash-safe save with JPEG quality and EXIF write-back. The file is always
/// written to a sibling `.tmp` first and only swapped in by `ReplaceFileW` once the encoder
/// (and, for PNG, the `eXIf` chunk splice) has finished, so a failed encode never leaves a
/// half-written original behind.
pub fn save_frame_atomic_with(
    target_path: &Path,
    frame: &DecodedFrame,
    opts: &SaveOptions,
) -> Result<(), String> {
    let tmp_path = temp_sibling_path(target_path);
    let ext = target_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let exif = opts.exif.as_ref().filter(|e| !e.is_empty());

    let encoded = if ext == "webp" {
        encode_webp_lossless(frame, exif).and_then(|bytes| {
            std::fs::write(&tmp_path, &bytes).map_err(|e| format!("写入临时文件失败: {e}"))
        })
    } else {
        let container = container_guid_for_path(target_path);
        let quality = if opts.jpeg_quality == 0 {
            JPEG_QUALITY_DEFAULT
        } else {
            opts.jpeg_quality.clamp(1, 100)
        };
        encode_wic_file(&tmp_path, frame, &container, quality, exif).and_then(|()| {
            // PNG: WIC's encoder has no eXIf writer, so the TIFF-format EXIF block is
            // spliced in as an `eXIf` chunk right after IHDR (Orientation = 1 inside).
            if container == GUID_ContainerFormatPng {
                if let Some(src) = exif {
                    inject_png_exif_chunk(&tmp_path, &src.to_tiff_block())?;
                }
            }
            Ok(())
        })
    };

    if let Err(e) = encoded {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    atomic_replace(&tmp_path, target_path)
}

/// Swaps the finished temporary file into place (`ReplaceFileW` when the target exists,
/// plain rename otherwise).
fn atomic_replace(tmp_path: &Path, target_path: &Path) -> Result<(), String> {
    let result = if target_path.exists() {
        let dst_w: Vec<u16> = target_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let tmp_w: Vec<u16> = tmp_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let replaced = unsafe {
            ReplaceFileW(
                PCWSTR(dst_w.as_ptr()),
                PCWSTR(tmp_w.as_ptr()),
                PCWSTR::null(),
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        };
        if replaced.is_err() {
            // Fallback rename if ReplaceFileW fails on special filesystems
            std::fs::rename(tmp_path, target_path).map_err(|e| format!("原子替换保存失败: {e}"))
        } else {
            Ok(())
        }
    } else {
        std::fs::rename(tmp_path, target_path).map_err(|e| format!("保存文件失败: {e}"))
    };
    if result.is_err() {
        let _ = std::fs::remove_file(tmp_path);
    }
    result
}

/// P2-3: encodes `frame` as a LOSSLESS WebP with the pure-Rust `image-webp` encoder.
/// Pixels arrive as premultiplied BGRA; WebP stores straight RGBA, so alpha is
/// un-premultiplied first. An opaque image is written without an alpha channel (RGB8,
/// smaller); any transparency keeps RGBA8 lossless. EXIF, when present, rides in the
/// extended `EXIF` chunk (prefixed with "Exif\0\0", Orientation = 1 inside).
pub fn encode_webp_lossless(
    frame: &DecodedFrame,
    exif: Option<&SourceExif>,
) -> Result<Vec<u8>, String> {
    let (_, expected_bytes) = checked_output_buffer(frame.width, frame.height)?;
    let pixels = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .ok_or_else(|| "WebP 编码失败: 尺寸溢出".to_string())?;
    if pixels == 0 || frame.pixels_pbgra.len() < expected_bytes {
        return Err("WebP 编码失败: 像素缓冲为空或长度不足".to_string());
    }
    let has_alpha = frame
        .pixels_pbgra
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] != 255);
    let mut out: Vec<u8> = Vec::new();
    let mut encoder = image_webp::WebPEncoder::new(&mut out);
    if let Some(src) = exif {
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&src.to_tiff_block());
        encoder.set_exif_metadata(payload);
    }
    if has_alpha {
        let mut rgba = Vec::with_capacity(pixels * 4);
        for px in frame.pixels_pbgra.as_chunks::<4>().0 {
            let a = px[3] as u32;
            let straight = |c: u8| -> u8 {
                ((c as u32) * 255 + a / 2)
                    .checked_div(a)
                    .map(|v| v.min(255) as u8)
                    .unwrap_or(0)
            };
            rgba.push(straight(px[2]));
            rgba.push(straight(px[1]));
            rgba.push(straight(px[0]));
            rgba.push(px[3]);
        }
        encoder
            .encode(
                &rgba,
                frame.width,
                frame.height,
                image_webp::ColorType::Rgba8,
            )
            .map_err(|e| format!("WebP 编码失败: {e}"))?;
    } else {
        let mut rgb = Vec::with_capacity(pixels * 3);
        for px in frame.pixels_pbgra.as_chunks::<4>().0 {
            rgb.push(px[2]);
            rgb.push(px[1]);
            rgb.push(px[0]);
        }
        encoder
            .encode(&rgb, frame.width, frame.height, image_webp::ColorType::Rgb8)
            .map_err(|e| format!("WebP 编码失败: {e}"))?;
    }
    Ok(out)
}

/// Splices a PNG `eXIf` chunk (payload = TIFF-format EXIF block) right after IHDR.
fn inject_png_exif_chunk(path: &Path, block: &[u8]) -> Result<(), String> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    let bytes = std::fs::read(path).map_err(|e| format!("读取 PNG 临时文件失败: {e}"))?;
    if bytes.len() < 33 || &bytes[0..8] != SIG || &bytes[12..16] != b"IHDR" {
        return Err("PNG 临时文件结构异常".to_string());
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    // signature (8) + length (4) + "IHDR" (4) + data + crc (4)
    let insert_at = 8 + 12 + ihdr_len;
    if insert_at > bytes.len() {
        return Err("PNG IHDR 长度异常".to_string());
    }
    let mut chunk = Vec::with_capacity(block.len() + 12);
    chunk.extend_from_slice(&(block.len() as u32).to_be_bytes());
    chunk.extend_from_slice(b"eXIf");
    chunk.extend_from_slice(block);
    let mut crc = flate2::Crc::new();
    crc.update(b"eXIf");
    crc.update(block);
    chunk.extend_from_slice(&crc.sum().to_be_bytes());
    let mut out = Vec::with_capacity(bytes.len() + chunk.len());
    out.extend_from_slice(&bytes[..insert_at]);
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&bytes[insert_at..]);
    std::fs::write(path, out).map_err(|e| format!("写入 PNG eXIf 失败: {e}"))
}

fn temp_sibling_path(target: &Path) -> PathBuf {
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output.png");
    let pid = std::process::id();
    target.with_file_name(format!(".{file_name}.{pid}.glassview.tmp"))
}

fn container_guid_for_path(path: &Path) -> GUID {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => GUID_ContainerFormatJpeg,
        "bmp" => GUID_ContainerFormatBmp,
        "tif" | "tiff" => GUID_ContainerFormatTiff,
        _ => GUID_ContainerFormatPng,
    }
}

fn encode_wic_file(
    path: &Path,
    frame: &DecodedFrame,
    container: &GUID,
    jpeg_quality: u32,
    exif: Option<&SourceExif>,
) -> Result<(), String> {
    let (stride, expected_bytes) = checked_output_buffer(frame.width, frame.height)?;
    if frame.pixels_pbgra.len() < expected_bytes {
        return Err("WIC 编码失败: 像素缓冲长度不足".to_string());
    }
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory failed: {e}"))?;

        let stream = wic
            .CreateStream()
            .map_err(|e| format!("WIC CreateStream failed: {e}"))?;
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        stream
            .InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)
            .map_err(|e| format!("WIC InitializeFromFilename failed: {e}"))?;

        let encoder = wic
            .CreateEncoder(container, std::ptr::null())
            .map_err(|e| format!("WIC CreateEncoder failed: {e}"))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(|e| format!("WIC Encoder Initialize failed: {e}"))?;

        let is_jpeg = *container == GUID_ContainerFormatJpeg;
        let mut options: Option<IPropertyBag2> = None;
        let mut frame_encode = None;
        encoder
            .CreateNewFrame(&mut frame_encode, &mut options)
            .map_err(|e| format!("WIC CreateNewFrame failed: {e}"))?;
        let frame_encode = frame_encode.ok_or("WIC frame_encode was None")?;

        // P2-3: JPEG export quality through the encoder's IPropertyBag2 ("ImageQuality" is a
        // VT_R4 in 0.0..=1.0; the slider's 60..=100 maps linearly onto 0.60..=1.00).
        if is_jpeg {
            if let Some(bag) = options.as_ref() {
                let mut name: Vec<u16> = "ImageQuality"
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let prop = PROPBAG2 {
                    dwType: 1, // PROPBAG2_TYPE_DATA
                    vt: VT_R4,
                    cfType: 0,
                    dwHint: 0,
                    pstrName: PWSTR(name.as_mut_ptr()),
                    clsid: GUID::from_u128(0),
                };
                let value = VARIANT::from(jpeg_quality as f32 / 100.0);
                if let Err(e) = bag.Write(1, &prop, &value) {
                    eprintln!("[GlassView] WIC ImageQuality option rejected: {e}");
                }
            }
        }

        frame_encode
            .Initialize(options.as_ref())
            .map_err(|e| format!("WIC Frame Initialize failed: {e}"))?;
        frame_encode
            .SetSize(frame.width, frame.height)
            .map_err(|e| format!("WIC SetSize failed: {e}"))?;

        let mut fmt = GUID_WICPixelFormat32bppPBGRA;
        frame_encode
            .SetPixelFormat(&mut fmt)
            .map_err(|e| format!("WIC SetPixelFormat failed: {e}"))?;

        // P2-3: EXIF write-back through the frame's metadata query writer (JPEG:
        // /app1/ifd/..., TIFF: /ifd/...). PNG gets its eXIf chunk spliced after encoding.
        if let Some(src) = exif {
            let is_tiff = *container == GUID_ContainerFormatTiff;
            if is_jpeg || is_tiff {
                if let Ok(writer) = frame_encode.GetMetadataQueryWriter() {
                    exif::write_source_exif_wic(&writer, src, is_jpeg);
                }
            }
        }

        // Convert to destination pixel format via WIC if encoder requested 24bppBGR (e.g. JPEG)
        if fmt != GUID_WICPixelFormat32bppPBGRA {
            let src_bmp = wic
                .CreateBitmapFromMemory(
                    frame.width,
                    frame.height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    stride,
                    &frame.pixels_pbgra,
                )
                .map_err(|e| format!("WIC CreateBitmapFromMemory failed: {e}"))?;
            let conv = wic
                .CreateFormatConverter()
                .map_err(|e| format!("WIC CreateFormatConverter failed: {e}"))?;
            conv.Initialize(
                &src_bmp,
                &fmt,
                windows::Win32::Graphics::Imaging::WICBitmapDitherTypeNone,
                None,
                0.0,
                windows::Win32::Graphics::Imaging::WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| format!("WIC FormatConverter failed: {e}"))?;
            frame_encode
                .WriteSource(&conv, std::ptr::null())
                .map_err(|e| format!("WIC WriteSource failed: {e}"))?;
        } else {
            frame_encode
                .WritePixels(frame.height, stride, &frame.pixels_pbgra)
                .map_err(|e| format!("WIC WritePixels failed: {e}"))?;
        }

        frame_encode
            .Commit()
            .map_err(|e| format!("WIC Frame Commit failed: {e}"))?;
        encoder
            .Commit()
            .map_err(|e| format!("WIC Encoder Commit failed: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::document::{AnnotationKind, BoxShape, MosaicMode, PointF};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

    #[test]
    fn composite_annotations_crop_and_atomic_save_roundtrip() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let w = 200u32;
        let h = 150u32;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for px in pixels.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[200, 120, 40, 255]); // PBGRA
        }
        let src = DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: pixels,
            delay_ms: 0,
        };

        let mut doc = AnnotationDocument::default();
        doc.crop = Some(RectF {
            x: 20.0,
            y: 10.0,
            w: 160.0,
            h: 120.0,
        });
        doc.add_item(AnnotationKind::RectBox {
            rect: RectF {
                x: 40.0,
                y: 30.0,
                w: 80.0,
                h: 60.0,
            },
            shape: BoxShape::Rounded,
            color_rgb: 0xF43F5E,
            stroke_width: 4.0,
        });
        doc.add_item(AnnotationKind::Arrow {
            start: PointF { x: 30.0, y: 20.0 },
            end: PointF { x: 100.0, y: 80.0 },
            color_rgb: 0x38BDF8,
            stroke_width: 4.0,
        });
        doc.add_item(AnnotationKind::Mosaic {
            rect: RectF {
                x: 110.0,
                y: 70.0,
                w: 40.0,
                h: 30.0,
            },
            mode: MosaicMode::Pixelate,
            block_size: 8.0,
        });
        doc.add_item(AnnotationKind::Text {
            pos: PointF { x: 50.0, y: 40.0 },
            content: "琉璃测试".to_string(),
            color_rgb: 0xF43F5E,
            font_size: 20.0,
            bg_rgb: None,
        });

        let out = composite_document(&src, &doc).expect("composite_document should succeed");
        assert_eq!((out.width, out.height), (160, 120));

        let tmp = std::env::temp_dir().join("glassview_phase3_test.png");
        let opts = SaveOptions::default();
        save_frame_atomic_with(&tmp, &out, &opts).expect("initial save should succeed");
        // Second save tests ReplaceFileW atomic overwrite path
        save_frame_atomic_with(&tmp, &out, &opts).expect("atomic overwrite should succeed");

        let reloaded = crate::decode::decode_image(&tmp).expect("reloaded PNG should decode");
        assert_eq!((reloaded.width, reloaded.height), (160, 120));
        let _ = std::fs::remove_file(&tmp);
        unsafe {
            CoUninitialize();
        }
    }

    /// A semi-transparent highlighter with a sharp 90° turn must be blended exactly ONCE at the
    /// joint: the corner pixel carries the same tint as a straight mid-segment pixel. A chain of
    /// per-segment `DrawLine` primitives would composite the two overlapping round caps twice
    /// and land ~46% darker (≈74 instead of ≈138 on white).
    #[test]
    fn highlighter_corner_is_blended_once() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let w = 120u32;
        let h = 120u32;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for px in pixels.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[255, 255, 255, 255]); // opaque white background
        }
        let src = DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: pixels,
            delay_ms: 0,
        };

        let mut doc = AnnotationDocument::default();
        doc.add_item(AnnotationKind::Stroke {
            points: vec![
                PointF { x: 20.5, y: 60.5 },
                PointF { x: 40.5, y: 60.5 },
                PointF { x: 60.5, y: 60.5 }, // sharp 90° corner
                PointF { x: 60.5, y: 40.5 },
                PointF { x: 60.5, y: 20.5 },
            ],
            color_rgb: 0x000000,
            stroke_width: 8.0, // highlighter → 25.6 px wide, alpha 0.46
            highlighter: true,
        });

        let out = composite_document(&src, &doc).expect("composite_document should succeed");
        let px = |x: u32, y: u32| -> [u8; 4] {
            let off = ((y * out.width + x) * 4) as usize;
            [
                out.pixels_pbgra[off],
                out.pixels_pbgra[off + 1],
                out.pixels_pbgra[off + 2],
                out.pixels_pbgra[off + 3],
            ]
        };

        // Black at alpha 0.46 over opaque white: 255 * (1 - 0.46) ≈ 138.
        let straight_h = px(40, 60);
        let corner = px(60, 60);
        let straight_v = px(60, 40);
        for (label, p) in [
            ("straight-h", straight_h),
            ("corner", corner),
            ("straight-v", straight_v),
        ] {
            assert_eq!(p[3], 255, "{label} stays opaque");
            for (c, channel) in p.iter().take(3).enumerate() {
                assert!(
                    (132..=144).contains(channel),
                    "{label} channel {c} = {} — expected one 46% blend (~138), not a double-blended joint (~74)",
                    channel
                );
            }
        }
        assert!(
            corner[0].abs_diff(straight_h[0]) <= 3,
            "corner tint matches a straight segment: {corner:?} vs {straight_h:?}"
        );
        assert_eq!(px(5, 5), [255, 255, 255, 255], "untouched area stays white");

        unsafe {
            CoUninitialize();
        }
    }

    // -------------------------------------------------------------------------------------
    // P2-3: WebP export, JPEG quality, EXIF write-back
    // -------------------------------------------------------------------------------------

    fn test_source_exif() -> SourceExif {
        SourceExif {
            make: Some("Canon".into()),
            model: Some("Canon EOS R5".into()),
            datetime: Some("2026:12:20 10:30:00".into()),
            orientation: Some(1),
            exposure_time: Some((1, 250)),
            f_number: Some((28, 10)),
            exposure_program: Some(2),
            iso: Some(400),
            exif_version: Some("0232".into()),
            datetime_original: Some("2026:12:20 10:30:00".into()),
            datetime_digitized: Some("2026:12:20 10:30:00".into()),
            metering_mode: Some(5),
            flash: Some(16),
            focal_length: Some((35, 1)),
            white_balance: Some(0),
            focal_length_35mm: Some(35),
            lens_model: Some("RF24-70mm F2.8 L IS USM".into()),
        }
    }

    fn temp_test_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glassview-p23-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir.join(name)
    }

    /// P2-3: `.webp` is direct-writable and `save_frame_atomic_with` encodes a LOSSLESS
    /// WebP with alpha: transparent, semi-transparent and opaque pixels all survive a
    /// decode round trip, and the second save exercises the ReplaceFileW overwrite path.
    #[test]
    fn webp_lossless_roundtrip_keeps_alpha_and_pixels() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        assert!(is_direct_writable_format(Path::new("a/b/c.webp")));
        assert!(is_direct_writable_format(Path::new("C.WEBP")));

        let w = 37u32;
        let h = 23u32;
        // Premultiplied BGRA pixels with alpha 0 / 64 / 128 / 255 and varied colours.
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let a: u8 = match (x + y) % 4 {
                    0 => 0,
                    1 => 64,
                    2 => 128,
                    _ => 255,
                };
                let r = (40 + x * 5) % 256;
                let g = (80 + y * 9) % 256;
                let b = (200 - x * 3 + y * 2) as i32;
                let b = b.clamp(0, 255) as u32;
                let pm = |c: u32| -> u8 { ((c * a as u32 + 127) / 255) as u8 };
                pixels.push(pm(b));
                pixels.push(pm(g));
                pixels.push(pm(r));
                pixels.push(a);
            }
        }
        let frame = DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: pixels.clone(),
            delay_ms: 0,
        };
        let path = temp_test_path("alpha_lossless.webp");
        let _ = std::fs::remove_file(&path);
        save_frame_atomic_with(&path, &frame, &SaveOptions::default())
            .expect("first WebP save should succeed");
        let bytes = std::fs::read(&path).expect("read webp");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WEBP");
        // Second save goes through ReplaceFileW (target already exists).
        save_frame_atomic_with(&path, &frame, &SaveOptions::default())
            .expect("atomic WebP overwrite should succeed");

        let decoded = crate::decode::decode_image(&path).expect("WebP should decode back");
        assert_eq!(decoded.format_label, "WebP");
        assert_eq!((decoded.width, decoded.height), (w, h));
        let back = &decoded.frames[0].pixels_pbgra;
        assert_eq!(back.len(), pixels.len());
        let mut max_rgb_diff = 0i32;
        let mut max_a_diff = 0i32;
        for (orig, got) in pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(back.as_chunks::<4>().0.iter())
        {
            max_a_diff = max_a_diff.max((orig[3] as i32 - got[3] as i32).abs());
            for c in 0..3 {
                max_rgb_diff = max_rgb_diff.max((orig[c] as i32 - got[c] as i32).abs());
            }
        }
        // Lossless: alpha is bit-exact; the un-premultiply → re-premultiply round trip on
        // semi-transparent pixels may differ by at most 1.
        assert_eq!(max_a_diff, 0, "alpha channel must survive losslessly");
        assert!(
            max_rgb_diff <= 1,
            "lossless WebP round trip drifted by {max_rgb_diff} (premultiplied BGRA)"
        );
        let _ = std::fs::remove_file(&path);

        // Opaque frame: RGB-only path (no alpha channel) round-trips exactly.
        let opaque = DecodedFrame {
            width: 16,
            height: 8,
            pixels_pbgra: [17u8, 120, 230, 255].repeat(16 * 8),
            delay_ms: 0,
        };
        let bytes = encode_webp_lossless(&opaque, None).expect("opaque WebP encode");
        assert_eq!(&bytes[0..4], b"RIFF");
        let p2 = temp_test_path("opaque.webp");
        std::fs::write(&p2, &bytes).unwrap();
        let d2 = crate::decode::decode_image(&p2).expect("opaque WebP should decode");
        assert_eq!(d2.frames[0].pixels_pbgra, opaque.pixels_pbgra);
        let _ = std::fs::remove_file(&p2);
        unsafe {
            CoUninitialize();
        }
    }

    /// P2-3: JPEG export quality goes through WIC's IPropertyBag2 "ImageQuality": the same
    /// noisy picture is clearly larger at quality 100 than at quality 60, and both decode
    /// back to the original dimensions.
    #[test]
    fn jpeg_quality_slider_changes_encoded_size() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let w = 240u32;
        let h = 180u32;
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        let mut state: u32 = 0x1234_5678;
        for y in 0..h {
            for x in 0..w {
                // Deterministic pseudo-noise + smooth gradient: lots of high-frequency detail
                // so JPEG quality has a large, measurable effect on the file size.
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = (state >> 24) as u8;
                let r = ((x * 255 / w) as u8).wrapping_add(n / 2);
                let g = ((y * 255 / h) as u8).wrapping_add(n / 3);
                let b = n;
                pixels.push(b);
                pixels.push(g);
                pixels.push(r);
                pixels.push(255);
            }
        }
        let frame = DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: pixels,
            delay_ms: 0,
        };
        let low = temp_test_path("q60.jpg");
        let high = temp_test_path("q100.jpg");
        let _ = std::fs::remove_file(&low);
        let _ = std::fs::remove_file(&high);
        save_frame_atomic_with(
            &low,
            &frame,
            &SaveOptions {
                jpeg_quality: 60,
                exif: None,
            },
        )
        .expect("JPEG q60 save");
        save_frame_atomic_with(
            &high,
            &frame,
            &SaveOptions {
                jpeg_quality: 100,
                exif: None,
            },
        )
        .expect("JPEG q100 save");
        let low_len = std::fs::metadata(&low).unwrap().len();
        let high_len = std::fs::metadata(&high).unwrap().len();
        assert!(
            high_len > low_len + low_len / 5,
            "quality 100 JPEG ({high_len} B) should be clearly larger than quality 60 ({low_len} B)"
        );
        for p in [&low, &high] {
            let bytes = std::fs::read(p).unwrap();
            assert_eq!(&bytes[0..3], &[0xFF, 0xD8, 0xFF], "JPEG SOI marker");
            let d = crate::decode::decode_image(p).expect("JPEG should decode back");
            assert_eq!((d.width, d.height), (w, h));
        }
        let _ = std::fs::remove_file(&low);
        let _ = std::fs::remove_file(&high);
        unsafe {
            CoUninitialize();
        }
    }

    /// P2-3: EXIF survives a JPEG overwrite (camera / lens / aperture / shutter / ISO /
    /// focal length / capture time) and the written Orientation is reset to 1. The source
    /// is a real WIC JPEG carrying Orientation = 6: the decoder rotates its pixels upright
    /// (48x24 -> 24x48), and the saved file keeps 24x48 pixels with Orientation = 1, so
    /// opening it again never rotates a second time.
    #[test]
    fn exif_written_back_with_orientation_one_no_double_rotation() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let w = 48u32;
        let h = 24u32;
        // Left half red, right half blue (premultiplied BGRA, opaque).
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for _y in 0..h {
            for x in 0..w {
                if x < w / 2 {
                    pixels.extend_from_slice(&[0, 0, 220, 255]);
                } else {
                    pixels.extend_from_slice(&[220, 0, 0, 255]);
                }
            }
        }
        let frame = DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: pixels,
            delay_ms: 0,
        };
        let src_path = temp_test_path("oriented_source.jpg");
        let _ = std::fs::remove_file(&src_path);

        // 1) Write the fixture with the production writer (Orientation = 1 + all tags).
        save_frame_atomic_with(
            &src_path,
            &frame,
            &SaveOptions {
                jpeg_quality: 95,
                exif: Some(test_source_exif()),
            },
        )
        .expect("fixture JPEG with EXIF");

        // 2) Patch the Orientation tag in the APP1 segment from 1 to 6 (rotate 90° CW),
        //    exactly like a portrait phone photo. WIC writes the EXIF block big-endian
        //    ("MM"), so match the big-endian entry (and the little-endian one just in case).
        let mut bytes = std::fs::read(&src_path).unwrap();
        let be = [
            0x01u8, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
        ];
        let le = [
            0x12u8, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        ];
        if let Some(pos) = bytes.windows(be.len()).position(|win| win == be) {
            bytes[pos + 9] = 6;
        } else if let Some(pos) = bytes.windows(le.len()).position(|win| win == le) {
            bytes[pos + 8] = 6;
        } else {
            panic!("Orientation tag must exist in the written EXIF");
        }
        std::fs::write(&src_path, &bytes).unwrap();
        assert_eq!(SourceExif::read_orientation(&src_path), Some(6));

        // 3) Decode like the app does: WIC applies Orientation = 6 -> upright 24x48.
        let decoded = crate::decode::decode_image(&src_path).expect("decode rotated JPEG");
        assert_eq!(
            (decoded.width, decoded.height),
            (24, 48),
            "decoder must rotate the 48x24 pixels upright (24x48)"
        );

        // 4) Save back over the source exactly like perform_save: read EXIF first, then
        //    composite + atomic save with the configured quality.
        let src_exif = SourceExif::read(&src_path);
        assert_eq!(src_exif.orientation, Some(6), "source tag reads back as 6");
        let opts = SaveOptions {
            jpeg_quality: 92,
            exif: Some(src_exif),
        };
        save_frame_atomic_with(&src_path, &decoded.frames[0], &opts).expect("overwrite save");

        // 5) The overwritten file: Orientation reset to 1, no second rotation, EXIF intact.
        assert_eq!(SourceExif::read_orientation(&src_path), Some(1));
        let reopened = crate::decode::decode_image(&src_path).expect("reopen saved JPEG");
        assert_eq!(
            (reopened.width, reopened.height),
            (24, 48),
            "saved pixels stay 24x48 with Orientation 1 — no second rotation"
        );
        let shown = crate::decode::exif::read_image_exif(&src_path);
        assert_eq!(shown.camera.as_deref(), Some("Canon EOS R5"));
        assert_eq!(shown.lens.as_deref(), Some("RF24-70mm F2.8 L IS USM"));
        assert_eq!(shown.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(shown.shutter.as_deref(), Some("1/250 s"));
        assert_eq!(shown.iso.as_deref(), Some("ISO 400"));
        assert_eq!(shown.focal_length.as_deref(), Some("35 mm"));
        assert_eq!(shown.taken_at.as_deref(), Some("2026-12-20 10:30:00"));

        let back = SourceExif::read(&src_path);
        assert_eq!(back.orientation, Some(1));
        assert_eq!(back.make.as_deref(), Some("Canon"));
        assert_eq!(back.model.as_deref(), Some("Canon EOS R5"));
        assert_eq!(back.lens_model.as_deref(), Some("RF24-70mm F2.8 L IS USM"));
        assert_eq!(back.exposure_time, Some((1, 250)));
        assert_eq!(back.f_number, Some((28, 10)));
        assert_eq!(back.iso, Some(400));
        assert_eq!(back.focal_length, Some((35, 1)));
        assert_eq!(
            back.datetime_original.as_deref(),
            Some("2026:12:20 10:30:00")
        );
        // ExifVersion (UNDEFINED 4 bytes) survives as VT_VECTOR|VT_UI1 too.
        assert_eq!(back.exif_version.as_deref(), Some("0232"));
        let _ = std::fs::remove_file(&src_path);
        unsafe {
            CoUninitialize();
        }
    }

    /// Regression: a portrait JPEG (EXIF Orientation = 6) must be probed at the upright
    /// 24×48 dimensions, matching `decode_image`. This is the same fixture shape as the
    /// EXIF round-trip test and covers the real WIC header path used by the stitcher.
    #[test]
    fn exif_orientation_six_probe_matches_upright_decode_dimensions() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let w = 48u32;
        let h = 24u32;
        let src_path = temp_test_path("oriented_probe_source.jpg");
        let _ = std::fs::remove_file(&src_path);
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            pixels.extend_from_slice(&[20, 40, 60, 255]);
        }
        save_frame_atomic_with(
            &src_path,
            &DecodedFrame {
                width: w,
                height: h,
                pixels_pbgra: pixels,
                delay_ms: 0,
            },
            &SaveOptions {
                jpeg_quality: 95,
                exif: Some(test_source_exif()),
            },
        )
        .expect("fixture JPEG with EXIF");
        let mut bytes = std::fs::read(&src_path).unwrap();
        let be = [
            0x01u8, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
        ];
        let le = [
            0x12u8, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        ];
        if let Some(pos) = bytes.windows(be.len()).position(|win| win == be) {
            bytes[pos + 9] = 6;
        } else if let Some(pos) = bytes.windows(le.len()).position(|win| win == le) {
            bytes[pos + 8] = 6;
        } else {
            panic!("Orientation tag must exist in the written EXIF");
        }
        std::fs::write(&src_path, &bytes).unwrap();
        assert_eq!(SourceExif::read_orientation(&src_path), Some(6));

        let probed = crate::decode::probe_dimensions(&src_path).expect("probe oriented JPEG");
        assert_eq!(
            probed,
            (24, 48),
            "stitch probe must apply EXIF orientation 6 (48x24 -> 24x48)"
        );
        let decoded = crate::decode::decode_image(&src_path).expect("decode oriented JPEG");
        assert_eq!((decoded.width, decoded.height), probed);
        let _ = std::fs::remove_file(&src_path);
        unsafe {
            CoUninitialize();
        }
    }

    /// P2-3: EXIF also rides along on Save-As exports: PNG gets an `eXIf` chunk and WebP
    /// an extended `EXIF` chunk (both TIFF-format blocks with Orientation = 1), and both
    /// files still decode.
    #[test]
    fn exif_survives_png_and_webp_exports() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let frame = DecodedFrame {
            width: 20,
            height: 10,
            pixels_pbgra: [10u8, 60, 200, 255].repeat(20 * 10),
            delay_ms: 0,
        };
        let mut src = test_source_exif();
        src.orientation = Some(6); // must be reset to 1 in both exports
        let opts = SaveOptions {
            jpeg_quality: 92,
            exif: Some(src.clone()),
        };

        let png = temp_test_path("with_exif.png");
        let _ = std::fs::remove_file(&png);
        save_frame_atomic_with(&png, &frame, &opts).expect("PNG export with EXIF");
        let png_bytes = std::fs::read(&png).unwrap();
        assert!(
            exif::png_exif_chunk_from_bytes(&png_bytes).is_some(),
            "PNG must carry an eXIf chunk after IHDR"
        );
        let png_exif = SourceExif::read(&png);
        assert_eq!(png_exif.orientation, Some(1));
        assert_eq!(png_exif.make.as_deref(), Some("Canon"));
        assert_eq!(png_exif.model.as_deref(), Some("Canon EOS R5"));
        assert_eq!(
            png_exif.lens_model.as_deref(),
            Some("RF24-70mm F2.8 L IS USM")
        );
        assert_eq!(png_exif.exposure_time, Some((1, 250)));
        assert_eq!(png_exif.f_number, Some((28, 10)));
        assert_eq!(png_exif.iso, Some(400));
        assert_eq!(png_exif.focal_length, Some((35, 1)));
        assert_eq!(
            png_exif.datetime_original.as_deref(),
            Some("2026:12:20 10:30:00")
        );
        let png_decoded = crate::decode::decode_image(&png).expect("PNG with eXIf still decodes");
        assert_eq!((png_decoded.width, png_decoded.height), (20, 10));
        let _ = std::fs::remove_file(&png);

        let webp = temp_test_path("with_exif.webp");
        let _ = std::fs::remove_file(&webp);
        save_frame_atomic_with(&webp, &frame, &opts).expect("WebP export with EXIF");
        let webp_bytes = std::fs::read(&webp).unwrap();
        let mut dec =
            image_webp::WebPDecoder::new(std::io::Cursor::new(&webp_bytes)).expect("WebP parses");
        let raw_exif = dec
            .exif_metadata()
            .expect("EXIF chunk readable")
            .expect("EXIF chunk present");
        assert!(
            raw_exif.starts_with(b"Exif\0\0"),
            "WebP EXIF chunk carries the Exif\\0\\0 prefix"
        );
        let webp_exif = SourceExif::read(&webp);
        assert_eq!(webp_exif.orientation, Some(1));
        assert_eq!(webp_exif.make.as_deref(), Some("Canon"));
        assert_eq!(webp_exif.model.as_deref(), Some("Canon EOS R5"));
        assert_eq!(
            webp_exif.lens_model.as_deref(),
            Some("RF24-70mm F2.8 L IS USM")
        );
        assert_eq!(webp_exif.exposure_time, Some((1, 250)));
        assert_eq!(webp_exif.f_number, Some((28, 10)));
        assert_eq!(webp_exif.iso, Some(400));
        assert_eq!(webp_exif.focal_length, Some((35, 1)));
        assert_eq!(
            webp_exif.datetime_original.as_deref(),
            Some("2026:12:20 10:30:00")
        );
        let webp_decoded =
            crate::decode::decode_image(&webp).expect("WebP with EXIF still decodes");
        assert_eq!((webp_decoded.width, webp_decoded.height), (20, 10));
        let _ = std::fs::remove_file(&webp);

        // A picture without EXIF must not grow an empty metadata block.
        let plain = temp_test_path("no_exif.png");
        let _ = std::fs::remove_file(&plain);
        save_frame_atomic_with(&plain, &frame, &SaveOptions::default()).expect("plain PNG");
        assert!(exif::png_exif_chunk(&plain).is_none());
        let _ = std::fs::remove_file(&plain);
        unsafe {
            CoUninitialize();
        }
    }
}

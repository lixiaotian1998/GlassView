use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA,
    IWICBitmapFrameDecode, IWICBitmapSource, IWICColorContext, IWICColorTransform,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICBitmapTransformFlipHorizontal, WICBitmapTransformFlipVertical, WICBitmapTransformOptions,
    WICBitmapTransformRotate180, WICBitmapTransformRotate270, WICBitmapTransformRotate90,
    WICColorContextExifColorSpace, WICColorContextProfile, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

use super::{DecodedAsset, DecodedFrame};

/// EXIF colour space value for sRGB (EXIF: 1 = sRGB, 2 = Adobe RGB, 0xFFFF = uncalibrated).
const EXIF_COLOR_SPACE_SRGB: u32 = 1;

/// Upper bound for an embedded ICC profile we are willing to pull out of a frame.
const MAX_ICC_PROFILE_BYTES: usize = 4 * 1024 * 1024;

struct ComGuard(bool);
impl ComGuard {
    fn init_mta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub fn decode_with_wic(path: &Path) -> Result<DecodedAsset, String> {
    let _com = ComGuard::init_mta();

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory creation failed: {e}"))?;

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|e| format!("WIC failed to open {}: {e}", path.display()))?;

        let frame = decoder
            .GetFrame(0)
            .map_err(|e| format!("WIC GetFrame(0) failed: {e}"))?;

        // P1-3: colour contexts the frame embeds (PNG iCCP / sRGB / cICP, JPEG APP2 ICC_PROFILE,
        // TIFF, ...). Read from the untouched frame, before any orientation transform wraps it.
        let contexts = read_frame_color_contexts(&factory, &frame);

        // Check EXIF orientation so portrait photos from cameras/phones open upright automatically
        let transform_opt = read_exif_orientation(&frame);
        let oriented: IWICBitmapSource = if transform_opt.0 != 0 {
            let rotator = factory
                .CreateBitmapFlipRotator()
                .map_err(|e| format!("WIC CreateBitmapFlipRotator failed: {e}"))?;
            rotator
                .Initialize(&frame, transform_opt)
                .map_err(|e| format!("WIC FlipRotator Initialize failed: {e}"))?;
            rotator.into()
        } else {
            frame.clone().into()
        };

        // P1-3: a non-sRGB ICC profile (Display P3, AdobeRGB, ProPhoto, ...) is converted to
        // sRGB here; with no profile, an sRGB profile or a profile that cannot be converted
        // the oriented frame is decoded exactly as before.
        let source = color_managed_source(&factory, &oriented, &contexts).unwrap_or(oriented);

        let converter = factory
            .CreateFormatConverter()
            .map_err(|e| format!("WIC CreateFormatConverter failed: {e}"))?;

        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| format!("WIC format convert to PBGRA failed: {e}"))?;

        let mut width = 0u32;
        let mut height = 0u32;
        converter
            .GetSize(&mut width, &mut height)
            .map_err(|e| format!("WIC GetSize failed: {e}"))?;

        if width == 0 || height == 0 {
            return Err("Decoded image has zero dimensions".to_string());
        }

        let stride = width
            .checked_mul(4)
            .ok_or_else(|| "Image stride overflow".to_string())?;
        let byte_len = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| "Image buffer size overflow".to_string())?;

        let mut pixels = vec![0u8; byte_len];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut pixels)
            .map_err(|e| format!("WIC CopyPixels failed: {e}"))?;

        Ok(DecodedAsset {
            width,
            height,
            frames: vec![DecodedFrame {
                width,
                height,
                pixels_pbgra: pixels,
                delay_ms: 0,
            }],
            format_label: "IMAGE".to_string(),
            decode_ms: 0,
            svg_tree: None,
            svg_raster_scale: 1.0,
        })
    }
}

/// Header-only WIC probe: reads the decoded frame size and EXIF orientation without
/// converting or copying pixels. Returned dimensions match the upright frame that
/// `decode_with_wic` would produce.
pub fn probe_with_wic(path: &Path) -> Result<(u32, u32, String), String> {
    let _com = ComGuard::init_mta();
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory creation failed: {e}"))?;
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|e| format!("WIC failed to open {}: {e}", path.display()))?;
        let frame = decoder
            .GetFrame(0)
            .map_err(|e| format!("WIC GetFrame(0) failed: {e}"))?;
        let mut width = 0u32;
        let mut height = 0u32;
        frame
            .GetSize(&mut width, &mut height)
            .map_err(|e| format!("WIC GetSize failed: {e}"))?;
        if width == 0 || height == 0 {
            return Err("Decoded image has zero dimensions".to_string());
        }
        let orientation = read_exif_orientation(&frame);
        // 5..=8 swap the axes after orientation. Orientation 6 maps to Rotate90
        // (the common portrait-phone case) and must be included here too.
        let swapped = orientation.0
            == (WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0)
            || orientation.0 == WICBitmapTransformRotate90.0
            || orientation.0 == WICBitmapTransformRotate270.0
            || orientation.0
                == (WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0);
        if swapped {
            std::mem::swap(&mut width, &mut height);
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_uppercase())
            .unwrap_or_default();
        Ok((width, height, ext))
    }
}

/// Returns the number of frames/pages WIC reports for `path` (for example a multi-page
/// TIFF), or 1 when the container cannot be opened by WIC. Never fails a decode: the
/// caller uses this only to decide whether an in-place save would drop extra pages.
pub fn wic_frame_count(path: &Path) -> u32 {
    let _com = ComGuard::init_mta();
    unsafe {
        let Ok(factory): Result<IWICImagingFactory, _> =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
        else {
            return 1;
        };
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let Ok(decoder) = factory.CreateDecoderFromFilename(
            PCWSTR(wide.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        ) else {
            return 1;
        };
        decoder.GetFrameCount().unwrap_or(1).max(1)
    }
}

#[cfg(test)]
pub(crate) fn encode_multipage_tiff_for_test(path: &Path) -> Result<(), String> {
    use windows::Win32::Foundation::GENERIC_WRITE;
    use windows::Win32::Graphics::Imaging::{
        GUID_ContainerFormatTiff, IWICBitmapEncoder, WICBitmapEncoderNoCache,
    };

    let _com = ComGuard::init_mta();
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| e.to_string())?;
        let stream = factory.CreateStream().map_err(|e| e.to_string())?;
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        stream
            .InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)
            .map_err(|e| e.to_string())?;
        let encoder: IWICBitmapEncoder = factory
            .CreateEncoder(&GUID_ContainerFormatTiff, std::ptr::null())
            .map_err(|e| e.to_string())?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(|e| e.to_string())?;
        for (index, value) in [40u8, 200u8].into_iter().enumerate() {
            let mut options = None;
            let mut frame_encode = None;
            encoder
                .CreateNewFrame(&mut frame_encode, &mut options)
                .map_err(|e| e.to_string())?;
            let frame = frame_encode.ok_or("missing TIFF frame encoder")?;
            frame
                .Initialize(options.as_ref())
                .map_err(|e| e.to_string())?;
            frame.SetSize(2, 2).map_err(|e| e.to_string())?;
            let mut format = GUID_WICPixelFormat32bppPBGRA;
            frame
                .SetPixelFormat(&mut format)
                .map_err(|e| e.to_string())?;
            let mut pixels = vec![0u8; 2 * 2 * 4];
            for (i, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px.copy_from_slice(&[value.wrapping_add(i as u8), 20, 10, 255]);
            }
            frame
                .WritePixels(2, 8, &pixels)
                .map_err(|e| e.to_string())?;
            frame.Commit().map_err(|e| e.to_string())?;
            let _ = index;
        }
        encoder.Commit().map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// P1-3: embedded ICC profile → sRGB colour management
// ---------------------------------------------------------------------------

/// Header facts of an embedded ICC profile, parsed from the raw profile bytes. WIC runs
/// the colour transform itself; this only decides whether a transform is needed and
/// possible, and gives the log lines / tests a readable profile name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IccProfileInfo {
    /// Human-readable profile description (`desc` tag), e.g. "Display P3" or "sRGB IEC61966-2.1".
    pub description: String,
    /// Data colour space from the header: "RGB ", "GRAY", "CMYK", "Lab ", ...
    pub color_space: [u8; 4],
    /// Device class from the header: "mntr" (display), "scnr" (input), "prtr" (output), ...
    pub device_class: [u8; 4],
    /// Profile connection space: "XYZ " or "Lab ".
    pub pcs: [u8; 4],
}

impl IccProfileInfo {
    /// True when WIC's colour transformer can convert from this profile to sRGB: an RGB
    /// display / input / output / colour-space profile whose PCS is XYZ or Lab. Gray, CMYK
    /// and Lab data profiles, device links and abstract profiles are left alone.
    pub fn is_transformable(&self) -> bool {
        self.color_space == *b"RGB "
            && (self.pcs == *b"XYZ " || self.pcs == *b"Lab ")
            && (self.device_class == *b"mntr"
                || self.device_class == *b"scnr"
                || self.device_class == *b"prtr"
                || self.device_class == *b"spac")
    }

    /// True when the profile *is* sRGB, so the pixels are already what a transform to sRGB
    /// would produce — most tagged images are sRGB, and they skip the transform entirely.
    pub fn is_srgb(&self) -> bool {
        let name: String = self
            .description
            .to_ascii_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if name.contains("linear") {
            // "sRGB Linear" / "scRGB"-style profiles are not the sRGB transfer curve.
            return false;
        }
        name.contains("srgb") || name.contains("iec61966")
    }

    /// Whether the decoder has to run the colour transform for this profile.
    pub fn needs_transform(&self) -> bool {
        self.is_transformable() && !self.is_srgb()
    }

    fn color_space_label(&self) -> String {
        String::from_utf8_lossy(&self.color_space)
            .trim()
            .to_string()
    }

    fn device_class_label(&self) -> String {
        String::from_utf8_lossy(&self.device_class)
            .trim()
            .to_string()
    }
}

/// Parses an ICC profile just far enough to tell what it describes: header signature and
/// fields plus the `desc` tag (v4 `mluc` or v2 `textDescriptionType`). Returns `None` for
/// anything that is not a structurally valid ICC profile, so a corrupt embedded profile
/// falls back to the raw pixels instead of failing the decode.
pub fn parse_icc_profile(profile: &[u8]) -> Option<IccProfileInfo> {
    if profile.len() < 132 || profile.get(36..40)? != b"acsp" {
        return None;
    }
    let color_space: [u8; 4] = profile.get(16..20)?.try_into().ok()?;
    let device_class: [u8; 4] = profile.get(12..16)?.try_into().ok()?;
    let pcs: [u8; 4] = profile.get(20..24)?.try_into().ok()?;
    let tag_count = be_u32(&profile[128..132])? as usize;
    let mut description: Option<String> = None;
    for index in 0..tag_count {
        let Some(header) = profile.get(132 + index * 12..132 + index * 12 + 12) else {
            break;
        };
        if &header[0..4] != b"desc" {
            continue;
        }
        let offset = be_u32(&header[4..8])? as usize;
        let size = be_u32(&header[8..12])? as usize;
        if let Some(data) = offset
            .checked_add(size)
            .and_then(|end| profile.get(offset..end))
        {
            description = parse_icc_text_tag(data);
            if description.is_some() {
                break;
            }
        }
    }
    Some(IccProfileInfo {
        description: description.unwrap_or_default(),
        color_space,
        device_class,
        pcs,
    })
}

/// Reads the profile description out of a `desc` tag: ICC v4 `multiLocalizedUnicodeType`
/// ("mluc", UTF-16BE records) or ICC v2 `textDescriptionType` ("desc", an ASCII string).
fn parse_icc_text_tag(data: &[u8]) -> Option<String> {
    let sig = data.get(0..4)?;
    if sig == b"mluc" {
        let records = be_u32(data.get(8..12)?)? as usize;
        let record_size = be_u32(data.get(12..16)?)? as usize;
        if records == 0 || record_size < 12 {
            return None;
        }
        // First record: language (2) + country (2) + string length (4) + string offset (4).
        let length = be_u32(data.get(20..24)?)? as usize;
        let offset = be_u32(data.get(24..28)?)? as usize;
        let bytes = data.get(offset..offset.checked_add(length)?)?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        let text = String::from_utf16_lossy(&units);
        return Some(text.trim_matches('\0').trim().to_string());
    }
    if sig == b"desc" {
        let length = be_u32(data.get(8..12)?)? as usize;
        let bytes = data.get(12..12usize.checked_add(length)?)?;
        let ascii = bytes.split(|b| *b == 0).next().unwrap_or(&[]);
        return Some(String::from_utf8_lossy(ascii).trim().to_string());
    }
    None
}

fn be_u32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

/// P1-3: pulls the colour contexts embedded in the frame (PNG iCCP / sRGB / cICP, JPEG
/// APP2 ICC_PROFILE, TIFF, ...). Returns an empty vector when the image carries none.
pub(crate) unsafe fn read_frame_color_contexts(
    factory: &IWICImagingFactory,
    frame: &IWICBitmapFrameDecode,
) -> Vec<IWICColorContext> {
    // A frame rarely carries more than one context; 8 slots leave room for odd files and
    // GetColorContexts reports the real count back in `actual`.
    const SLOTS: usize = 8;
    let mut slots: Vec<Option<IWICColorContext>> = Vec::with_capacity(SLOTS);
    for _ in 0..SLOTS {
        match factory.CreateColorContext() {
            Ok(ctx) => slots.push(Some(ctx)),
            Err(_) => break,
        }
    }
    if slots.is_empty() {
        return Vec::new();
    }
    let mut actual = 0u32;
    if frame.GetColorContexts(&mut slots, &mut actual).is_err() {
        return Vec::new();
    }
    slots.truncate((actual as usize).min(slots.len()));
    slots.into_iter().flatten().collect()
}

/// Copies one colour context's raw ICC profile bytes. `None` when the context has no
/// profile (EXIF colour-space tag) or WIC refuses to hand it over.
pub(crate) unsafe fn color_context_profile_bytes(ctx: &IWICColorContext) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 8192];
    loop {
        let mut actual = 0u32;
        let result = ctx.GetProfileBytes(&mut buf, &mut actual);
        let needed = actual as usize;
        if result.is_ok() {
            if needed > buf.len() && buf.len() < MAX_ICC_PROFILE_BYTES {
                buf.resize(needed.min(MAX_ICC_PROFILE_BYTES), 0);
                continue;
            }
            let filled = needed.min(buf.len());
            if filled == 0 {
                return None;
            }
            buf.truncate(filled);
            return Some(buf);
        }
        // Too-small buffer: WIC reports the required size in `actual`; when it does not,
        // grow geometrically up to the cap (a handful of iterations at most).
        if needed > buf.len() && needed <= MAX_ICC_PROFILE_BYTES {
            buf.resize(needed, 0);
        } else if buf.len() < MAX_ICC_PROFILE_BYTES {
            buf.resize((buf.len() * 4).min(MAX_ICC_PROFILE_BYTES), 0);
        } else {
            return None;
        }
    }
}

/// The sRGB profile file shipped with Windows — used as a transform destination when WIC
/// does not accept the EXIF sRGB colour space there.
fn system_srgb_profile_path() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir"))?;
    let path = Path::new(&root)
        .join("System32")
        .join("spool")
        .join("drivers")
        .join("color")
        .join("sRGB Color Space Profile.icm");
    path.is_file().then_some(path)
}

/// sRGB destination contexts to try, in order: the sRGB profile that ships with Windows
/// (the canonical IEC 61966-2.1 profile the WIC colour-engine samples use) and then the
/// EXIF sRGB colour space as a file-less fallback.
unsafe fn srgb_destination_contexts(factory: &IWICImagingFactory) -> Vec<IWICColorContext> {
    let mut out = Vec::new();
    if let Some(path) = system_srgb_profile_path() {
        if let Ok(ctx) = factory.CreateColorContext() {
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            if ctx.InitializeFromFilename(PCWSTR(wide.as_ptr())).is_ok() {
                out.push(ctx);
            }
        }
    }
    if let Ok(ctx) = factory.CreateColorContext() {
        if ctx
            .InitializeFromExifColorSpace(EXIF_COLOR_SPACE_SRGB)
            .is_ok()
        {
            out.push(ctx);
        }
    }
    out
}

/// Builds the sRGB colour transform for `source`: reads it through `src_ctx` (the frame's
/// embedded profile) and writes straight-alpha 32bppBGRA — the existing format converter
/// then premultiplies to PBGRA, exactly like the untagged path.
unsafe fn create_srgb_transform(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    src_ctx: &IWICColorContext,
) -> Result<IWICColorTransform, String> {
    let destinations = srgb_destination_contexts(factory);
    if destinations.is_empty() {
        return Err("no sRGB destination colour context is available".to_string());
    }
    let transform = factory
        .CreateColorTransformer()
        .map_err(|e| format!("WIC CreateColorTransformer failed: {e}"))?;
    let mut last_err = String::new();
    for dest in &destinations {
        match transform.Initialize(source, src_ctx, dest, &GUID_WICPixelFormat32bppBGRA) {
            Ok(()) => return Ok(transform),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "WIC IWICColorTransform::Initialize failed: {last_err}"
    ))
}

/// P1-3: returns a bitmap source that presents the oriented frame colour-converted to sRGB
/// when the frame embeds a non-sRGB ICC profile (Display P3, AdobeRGB, ProPhoto, ...).
/// `None` means "keep the frame's pixels as they are": no embedded profile, an sRGB
/// profile, a profile that cannot be converted (gray / CMYK / device link / ...), or a
/// transform that failed to initialise — the decoder then runs the plain pre-P1-3 chain.
unsafe fn color_managed_source(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    contexts: &[IWICColorContext],
) -> Option<IWICBitmapSource> {
    for ctx in contexts {
        let Ok(kind) = ctx.GetType() else { continue };
        let profile = if kind == WICColorContextProfile {
            match color_context_profile_bytes(ctx) {
                Some(bytes) => bytes,
                None => {
                    eprintln!(
                        "[GlassView] ICC: colour context carries no readable profile bytes, pixels kept as-is"
                    );
                    continue;
                }
            }
        } else if kind == WICColorContextExifColorSpace {
            // EXIF colour space tag: no profile bytes to convert from. 1 = sRGB is identity;
            // anything else (Adobe RGB, uncalibrated) stays untransformed like before.
            let space = ctx.GetExifColorSpace().unwrap_or(0);
            if space != EXIF_COLOR_SPACE_SRGB {
                eprintln!(
                    "[GlassView] ICC: EXIF colour space {space} without an embedded profile, pixels kept as-is"
                );
            }
            continue;
        } else {
            continue;
        };
        let Some(info) = parse_icc_profile(&profile) else {
            eprintln!(
                "[GlassView] ICC: embedded colour profile ({} bytes) is not a valid ICC profile, pixels kept as-is",
                profile.len()
            );
            continue;
        };
        if !info.is_transformable() {
            eprintln!(
                "[GlassView] ICC: '{}' ({} / {}) cannot be converted to sRGB, pixels kept as-is",
                info.description,
                info.color_space_label(),
                info.device_class_label()
            );
            continue;
        }
        if !info.needs_transform() {
            // Still transformable, but it is sRGB itself: a transform would be identity.
            eprintln!(
                "[GlassView] ICC: '{}' is sRGB, pixels used as-is",
                info.description
            );
            return None;
        }
        match create_srgb_transform(factory, source, ctx) {
            Ok(transform) => match transform.cast::<IWICBitmapSource>() {
                Ok(managed) => {
                    eprintln!(
                        "[GlassView] ICC: '{}' -> sRGB colour transform applied",
                        info.description
                    );
                    return Some(managed);
                }
                Err(e) => {
                    eprintln!(
                        "[GlassView] ICC: '{}' transform unavailable ({e}), pixels kept as-is",
                        info.description
                    );
                    return None;
                }
            },
            Err(err) => {
                eprintln!(
                    "[GlassView] ICC: applying '{}' failed ({err}), pixels kept as-is",
                    info.description
                );
                return None;
            }
        }
    }
    None
}

pub(crate) unsafe fn read_exif_orientation(
    frame: &windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode,
) -> WICBitmapTransformOptions {
    let Ok(reader) = frame.GetMetadataQueryReader() else {
        return WICBitmapTransformOptions(0);
    };

    // Standard JPEG EXIF orientation query path
    let query = HSTRING::from("/app1/ifd/{ushort=274}");
    let mut val = PROPVARIANT::default();
    if reader.GetMetadataByName(&query, &mut val).is_err() {
        return WICBitmapTransformOptions(0);
    }

    let orientation: u16 = u16::try_from(&val).unwrap_or(1);
    match orientation {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => WICBitmapTransformOptions(
            WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        6 => WICBitmapTransformRotate90,
        7 => WICBitmapTransformOptions(
            WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        8 => WICBitmapTransformRotate270,
        _ => WICBitmapTransformOptions(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------------------------
    // ICC fixture builders — real, structurally valid ICC v4 matrix/TRC profiles built
    // from the header on up, so the tests never depend on a profile file on the machine.
    // ---------------------------------------------------------------------------------

    fn s15(value: f32) -> [u8; 4] {
        ((value * 65536.0).round() as i32).to_be_bytes()
    }

    fn tag_xyz(x: f32, y: f32, z: f32) -> Vec<u8> {
        let mut v = b"XYZ \0\0\0\0".to_vec();
        v.extend_from_slice(&s15(x));
        v.extend_from_slice(&s15(y));
        v.extend_from_slice(&s15(z));
        v
    }

    /// multiLocalizedUnicodeType: one en-US record.
    fn tag_mluc(text: &str) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut v = Vec::new();
        v.extend_from_slice(b"mluc");
        v.extend_from_slice(&[0u8; 4]);
        v.extend_from_slice(&1u32.to_be_bytes()); // one record
        v.extend_from_slice(&12u32.to_be_bytes()); // record size
        v.extend_from_slice(b"enUS");
        v.extend_from_slice(&((units.len() * 2) as u32).to_be_bytes());
        v.extend_from_slice(&28u32.to_be_bytes()); // string offset from the start of the tag
        for u in units {
            v.extend_from_slice(&u.to_be_bytes());
        }
        v
    }

    /// textDescriptionType (ICC v2): ASCII string plus the fixed trailer.
    fn tag_text_desc(text: &str) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(b"desc");
        v.extend_from_slice(&[0u8; 4]);
        v.extend_from_slice(&((text.len() + 1) as u32).to_be_bytes());
        v.extend_from_slice(text.as_bytes());
        v.push(0);
        v.extend_from_slice(&[0u8; 4 + 4 + 2 + 1 + 67]);
        v
    }

    /// parametricCurveType, function 3: the sRGB transfer curve (g, a, b, c, d, e, f).
    fn tag_srgb_parametric_curve() -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(b"para");
        v.extend_from_slice(&[0u8; 4]);
        v.extend_from_slice(&3u16.to_be_bytes());
        v.extend_from_slice(&0u16.to_be_bytes());
        for p in [
            2.4f32,
            1.0 / 1.055,
            0.055 / 1.055,
            1.0 / 12.92,
            0.04045,
            0.0,
            0.0,
        ] {
            v.extend_from_slice(&s15(p));
        }
        v
    }

    /// Display P3 colorants (rXYZ, gXYZ, bXYZ as columns), Bradford-adapted to the D50 PCS.
    const P3_D50: [[f32; 3]; 3] = [
        [0.51507, 0.24117, -0.00105],
        [0.29194, 0.69224, 0.04188],
        [0.15718, 0.06659, 0.78455],
    ];
    /// sRGB colorants, Bradford-adapted to D50.
    const SRGB_D50: [[f32; 3]; 3] = [
        [0.43601, 0.22247, 0.01393],
        [0.38507, 0.71690, 0.09711],
        [0.14311, 0.06063, 0.71434],
    ];

    /// Assembles an ICC v4.3 display profile: header + tag table + desc/cprt/wtpt/rgb
    /// colorants + three sRGB parametric TRCs. `use_v2_desc` writes the v2 'desc' tag.
    fn build_icc(
        description: &str,
        color_space: &[u8; 4],
        colorants: [[f32; 3]; 3],
        use_v2_desc: bool,
    ) -> Vec<u8> {
        let desc = if use_v2_desc {
            tag_text_desc(description)
        } else {
            tag_mluc(description)
        };
        let trc = tag_srgb_parametric_curve();
        let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"desc", desc),
            (b"cprt", tag_mluc("Public Domain")),
            (b"wtpt", tag_xyz(0.9642, 1.0, 0.8249)),
            (
                b"rXYZ",
                tag_xyz(colorants[0][0], colorants[0][1], colorants[0][2]),
            ),
            (
                b"gXYZ",
                tag_xyz(colorants[1][0], colorants[1][1], colorants[1][2]),
            ),
            (
                b"bXYZ",
                tag_xyz(colorants[2][0], colorants[2][1], colorants[2][2]),
            ),
            (b"rTRC", trc.clone()),
            (b"gTRC", trc.clone()),
            (b"bTRC", trc),
        ];

        const HEADER_LEN: usize = 128;
        let table_len = 4 + tags.len() * 12;
        let mut entries: Vec<([u8; 4], u32, u32)> = Vec::new();
        let mut payload: Vec<u8> = Vec::new();
        for (sig, data) in &tags {
            let start = HEADER_LEN + table_len + payload.len();
            entries.push((**sig, start as u32, data.len() as u32));
            payload.extend_from_slice(data);
            while !payload.len().is_multiple_of(4) {
                payload.push(0);
            }
        }
        let total = HEADER_LEN + table_len + payload.len();

        let mut out = vec![0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&(total as u32).to_be_bytes()); // profile size
        out[8..12].copy_from_slice(&0x0430_0000u32.to_be_bytes()); // version 4.3
        out[12..16].copy_from_slice(b"mntr"); // device class
        out[16..20].copy_from_slice(color_space); // data colour space
        out[20..24].copy_from_slice(b"XYZ "); // PCS
        out[24..26].copy_from_slice(&2026u16.to_be_bytes()); // date: 2026-01-01 00:00:00
        out[26..28].copy_from_slice(&1u16.to_be_bytes());
        out[28..30].copy_from_slice(&1u16.to_be_bytes());
        out[36..40].copy_from_slice(b"acsp"); // signature
        out[68..72].copy_from_slice(&s15(0.9642)); // illuminant D50
        out[72..76].copy_from_slice(&s15(1.0));
        out[76..80].copy_from_slice(&s15(0.8249));

        out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
        for (sig, offset, len) in entries {
            out.extend_from_slice(&sig);
            out.extend_from_slice(&offset.to_be_bytes());
            out.extend_from_slice(&len.to_be_bytes());
        }
        out.extend_from_slice(&payload);
        assert_eq!(out.len(), total);
        out
    }

    fn display_p3_profile() -> Vec<u8> {
        build_icc("Display P3", b"RGB ", P3_D50, false)
    }

    fn srgb_named_profile() -> Vec<u8> {
        build_icc("sRGB IEC61966-2.1", b"RGB ", SRGB_D50, false)
    }

    /// Encodes straight-alpha RGBA8 as PNG, optionally with an embedded iCCP profile.
    fn encode_png(width: u32, height: u32, rgba: &[u8], icc: Option<&[u8]>) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            if let Some(profile) = icc {
                // iCCP payload: profile name, NUL, compression method 0, zlib(profile).
                let mut payload = Vec::new();
                payload.extend_from_slice(b"Test profile");
                payload.push(0);
                payload.push(0);
                let mut zlib =
                    flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                use std::io::Write as _;
                zlib.write_all(profile).expect("zlib icc profile");
                payload.extend_from_slice(&zlib.finish().expect("zlib finish"));
                writer
                    .write_chunk(png::chunk::iCCP, &payload)
                    .expect("write iCCP chunk");
            }
            writer.write_image_data(rgba).expect("png data");
            writer.finish().expect("png finish");
        }
        out
    }

    fn decode_temp_png(name: &str, bytes: &[u8]) -> Result<DecodedAsset, String> {
        let path =
            std::env::temp_dir().join(format!("glassview-p13-{}-{}.png", std::process::id(), name));
        std::fs::write(&path, bytes).expect("write temp png");
        let result = decode_with_wic(&path);
        let _ = std::fs::remove_file(&path);
        result
    }

    fn px(asset: &DecodedAsset, x: u32, y: u32) -> [u8; 4] {
        let frame = asset.primary_frame();
        let o = ((y * frame.width + x) * 4) as usize;
        [
            frame.pixels_pbgra[o],
            frame.pixels_pbgra[o + 1],
            frame.pixels_pbgra[o + 2],
            frame.pixels_pbgra[o + 3],
        ]
    }

    // ---------------------------------------------------------------------------------
    // Pure ICC parsing
    // ---------------------------------------------------------------------------------

    #[test]
    fn icc_parser_reads_display_p3_profile() {
        let info = parse_icc_profile(&display_p3_profile()).expect("valid ICC v4 profile");
        assert_eq!(info.description, "Display P3");
        assert_eq!(&info.color_space, b"RGB ");
        assert_eq!(&info.device_class, b"mntr");
        assert_eq!(&info.pcs, b"XYZ ");
        assert!(info.is_transformable());
        assert!(!info.is_srgb());
        assert!(
            info.needs_transform(),
            "Display P3 must go through the sRGB transform"
        );
    }

    #[test]
    fn icc_parser_recognises_srgb_and_skips_non_rgb_profiles() {
        // Built-in sRGB profile: transformable in principle, but a no-op → skipped.
        let srgb = parse_icc_profile(&srgb_named_profile()).expect("valid sRGB profile");
        assert_eq!(srgb.description, "sRGB IEC61966-2.1");
        assert!(srgb.is_transformable());
        assert!(srgb.is_srgb());
        assert!(!srgb.needs_transform());

        // v2 textDescriptionType (what AdobeRGB 1998-style profiles use) is read too.
        let adobe = build_icc(
            "Adobe RGB (1998)",
            b"RGB ",
            [
                [0.6097, 0.3111, 0.0195],
                [0.2053, 0.6257, 0.0609],
                [0.1492, 0.0632, 0.7446],
            ],
            true,
        );
        let info = parse_icc_profile(&adobe).expect("valid v2-desc profile");
        assert_eq!(info.description, "Adobe RGB (1998)");
        assert!(
            info.needs_transform(),
            "Adobe RGB is a wide gamut that needs converting"
        );

        // Gray / CMYK data spaces are never sent through the RGB→sRGB transform.
        let gray =
            parse_icc_profile(&build_icc("Gray Gamma 2.2", b"GRAY", SRGB_D50, false)).unwrap();
        assert!(!gray.is_transformable());
        assert!(!gray.needs_transform());
        let cmyk =
            parse_icc_profile(&build_icc("Coated FOGRA39", b"CMYK", SRGB_D50, false)).unwrap();
        assert!(!cmyk.is_transformable());

        // "sRGB Linear" is linear-light: same primaries, different transfer curve → transform.
        let linear =
            parse_icc_profile(&build_icc("sRGB Linear", b"RGB ", SRGB_D50, false)).unwrap();
        assert!(!linear.is_srgb());
        assert!(linear.needs_transform());
    }

    #[test]
    fn icc_parser_rejects_garbage_and_truncated_profiles() {
        assert!(parse_icc_profile(&[]).is_none());
        assert!(parse_icc_profile(&[0u8; 200]).is_none()); // no 'acsp' signature
        let mut truncated = display_p3_profile();
        truncated.truncate(60);
        assert!(parse_icc_profile(&truncated).is_none());
        // Huge tag count (corrupt table): no panic; the scan stops at the end of the data.
        let mut broken = display_p3_profile();
        broken[128..132].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
        let info = parse_icc_profile(&broken).expect("header still valid");
        assert!(info.needs_transform());
        // Zero tags: header valid but nothing to read → empty description, still converted.
        let mut untagged = display_p3_profile();
        untagged[128..132].copy_from_slice(&0u32.to_be_bytes());
        let info = parse_icc_profile(&untagged).expect("header still valid");
        assert_eq!(info.description, "");
        assert!(
            info.needs_transform(),
            "an unnamed RGB matrix profile is still converted"
        );
    }

    // ---------------------------------------------------------------------------------
    // Real WIC pipeline (Windows Imaging Component + its ICC colour engine)
    // ---------------------------------------------------------------------------------

    /// Display P3 pixel (117, 251, 76) is sRGB green (0, 255, 0) and (234, 51, 35) is
    /// sRGB red (255, 0, 0) — saturated colours whose raw values differ unmistakably from
    /// their sRGB rendering. WIC's colour engine (the WCS CMM) maps gamut-boundary colours
    /// slightly inside sRGB (measured on this host: green → (25, 255, 17), red →
    /// (255, 0, 21)), so the assertions allow a soft-mapping band while still pinning the
    /// conversion: the raw 117/76 and 234/35/51 are far outside it.
    #[test]
    fn wic_converts_display_p3_png_to_srgb() {
        let rgba: Vec<u8> = vec![
            117, 251, 76, 255, // sRGB (0, 255, 0)
            234, 51, 35, 255, // sRGB (255, 0, 0)
            128, 128, 128, 255, // sRGB gray: the D65 white point is shared → stays put
        ];
        let png = encode_png(3, 1, &rgba, Some(&display_p3_profile()));
        let asset = decode_temp_png("p3", &png).expect("P3 PNG must decode");
        assert_eq!((asset.width, asset.height), (3, 1));

        // Premultiplied BGRA. Raw green would be [76, 251, 117, 255].
        let green = px(&asset, 0, 0);
        assert!(
            green[2] <= 40,
            "P3 green: red channel should drop from 117 toward 0, got {green:?}"
        );
        assert!(
            green[1] >= 248,
            "P3 green: green channel should reach ~255, got {green:?}"
        );
        assert!(
            green[0] <= 40,
            "P3 green: blue channel should drop from 76 toward 0, got {green:?}"
        );
        assert_eq!(green[3], 255);

        // Raw red would be [35, 51, 234, 255].
        let red = px(&asset, 1, 0);
        assert!(
            red[2] >= 248,
            "P3 red: red channel should reach ~255, got {red:?}"
        );
        assert!(
            red[1] <= 20,
            "P3 red: green channel should drop from 51 toward 0, got {red:?}"
        );
        assert!(
            red[0] <= 40,
            "P3 red: blue channel should drop from 35 toward 0, got {red:?}"
        );
        assert_eq!(red[3], 255);

        for c in 0..3 {
            assert!(
                (px(&asset, 2, 0)[c] as i32 - 128).abs() <= 3,
                "a neutral gray must stay neutral through the transform: {:?}",
                px(&asset, 2, 0)
            );
        }
    }

    /// The colour transform keeps the alpha channel and the existing format converter
    /// premultiplies afterwards: a 50% P3 green lands as premultiplied sRGB green at a=128
    /// (raw premultiplied P3 would be B=38, R=58 here).
    #[test]
    fn wic_color_transform_preserves_alpha_and_premultiplies() {
        let rgba: Vec<u8> = vec![
            117, 251, 76, 128, // 50% P3 green → sRGB green @ 50%
            117, 251, 76, 0, // fully transparent
        ];
        let png = encode_png(2, 1, &rgba, Some(&display_p3_profile()));
        let asset = decode_temp_png("p3-alpha", &png).expect("P3 + alpha PNG must decode");

        let semi = px(&asset, 0, 0);
        assert_eq!(
            semi[3], 128,
            "alpha must survive the colour transform: {semi:?}"
        );
        assert!(
            semi[1] >= 120,
            "premultiplied green at 50% is ~128, got {semi:?}"
        );
        assert!(
            semi[2] <= 16 && semi[0] <= 16,
            "red/blue premultiplied at 50% ≈ 0 (raw would be 58/38), got {semi:?}"
        );

        let clear = px(&asset, 1, 0);
        assert_eq!(
            clear[3], 0,
            "transparent pixel stays transparent: {clear:?}"
        );
        assert!(clear[0] <= 1 && clear[1] <= 1 && clear[2] <= 1, "{clear:?}");
    }

    /// An sRGB-tagged PNG skips the transform and decodes exactly like the untagged one —
    /// and both equal the premultiplied BGRA of the input pixels.
    #[test]
    fn wic_srgb_tagged_and_untagged_pngs_decode_identically() {
        let rgba: Vec<u8> = vec![10, 20, 30, 255, 200, 120, 40, 128];
        let untagged =
            decode_temp_png("untagged", &encode_png(2, 1, &rgba, None)).expect("untagged");
        let tagged = decode_temp_png(
            "srgb",
            &encode_png(2, 1, &rgba, Some(&srgb_named_profile())),
        )
        .expect("sRGB-tagged");
        assert_eq!(
            untagged.frames[0].pixels_pbgra,
            tagged.frames[0].pixels_pbgra
        );
        assert_eq!(px(&tagged, 0, 0), [30, 20, 10, 255]);
        assert_eq!(px(&tagged, 1, 0), [20, 60, 100, 128]);
    }

    /// Unusable embedded profiles must never fail the decode: a profile that cannot be
    /// converted (gray) or is outright corrupt falls back to the raw pixels, which is
    /// exactly what the untagged PNG of the same pixels decodes to.
    #[test]
    fn wic_unusable_icc_profiles_fall_back_to_raw_pixels() {
        let rgba: Vec<u8> = vec![117, 251, 76, 255, 10, 20, 30, 255];
        let untagged =
            decode_temp_png("raw-ref", &encode_png(2, 1, &rgba, None)).expect("untagged");
        let expected = untagged.frames[0].pixels_pbgra.clone();

        // Gray profile: not transformable → raw pixels.
        let gray = decode_temp_png(
            "gray",
            &encode_png(
                2,
                1,
                &rgba,
                Some(&build_icc("Gray Gamma 2.2", b"GRAY", SRGB_D50, false)),
            ),
        )
        .expect("gray-profile PNG decodes");
        assert_eq!(gray.frames[0].pixels_pbgra, expected);

        // Corrupt profile bytes inside a perfectly valid iCCP chunk.
        let corrupt = decode_temp_png(
            "corrupt",
            &encode_png(2, 1, &rgba, Some(b"this is not an ICC profile at all")),
        );
        match corrupt {
            Ok(asset) => assert_eq!(asset.frames[0].pixels_pbgra, expected),
            Err(err) => panic!("a corrupt ICC profile must not fail the decode: {err}"),
        }
    }

    /// A real 48×24 JPEG carrying EXIF Orientation = 6 (portrait phone photo) must be
    /// probed as upright 24×48, matching `decode_with_wic`. Before the fix, probe_with_wic
    /// omitted Rotate90 from the axis-swap set and reported 48×24.
    #[test]
    fn probe_with_wic_swaps_axes_for_orientation_six() {
        unsafe {
            let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let w = 48u32;
        let h = 24u32;
        let frame = DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: vec![0x80; (w * h * 4) as usize],
            delay_ms: 0,
        };
        let path = std::env::temp_dir().join(format!(
            "glassview-orientation6-probe-{}.jpg",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        crate::io::export::save_frame_atomic_with(
            &path,
            &frame,
            &crate::io::export::SaveOptions {
                jpeg_quality: 95,
                exif: None,
            },
        )
        .expect("write JPEG fixture");

        // A minimal EXIF APP1 block carrying Orientation = 6 (big-endian TIFF header,
        // one IFD0 entry: 0x0112 / SHORT / count 1 / value 6). This makes the fixture
        // independent of whether WIC writes an empty EXIF block when no tags are given.
        let mut app1 = Vec::new();
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(b"MM\0\x2a\0\0\0\x08"); // big-endian TIFF, IFD0 at offset 8
        app1.extend_from_slice(&1u16.to_be_bytes()); // entry count
        app1.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation
        app1.extend_from_slice(&3u16.to_be_bytes()); // SHORT
        app1.extend_from_slice(&1u32.to_be_bytes()); // count 1
        app1.extend_from_slice(&[0, 6, 0, 0]); // value 6, padded to 4 bytes
        app1.extend_from_slice(&0u32.to_be_bytes()); // next IFD = 0
        let mut segment = vec![0xFFu8, 0xE1];
        segment.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        segment.extend_from_slice(&app1);

        // Insert the APP1 segment right after SOI + JFIF APP0 if present.
        let mut bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        let insert_at = if bytes.len() > 4 && bytes[2] == 0xFF && bytes[3] == 0xE0 {
            let len = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
            4 + len
        } else {
            2
        };
        bytes.splice(insert_at..insert_at, segment);
        std::fs::write(&path, &bytes).unwrap();

        let (pw, ph, label) = probe_with_wic(&path).expect("probe oriented JPEG");
        assert_eq!((pw, ph), (24, 48), "probe must swap axes for orientation 6");
        assert_eq!(label, "JPG");
        let decoded = decode_with_wic(&path).expect("decode oriented JPEG");
        assert_eq!(
            (decoded.width, decoded.height),
            (pw, ph),
            "probe and decode must agree on oriented dimensions"
        );
        let _ = std::fs::remove_file(&path);
        unsafe {
            CoUninitialize();
        }
    }
}

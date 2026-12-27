//! P2-1: EXIF / shot-parameter metadata behind the I-key info overlay.
//!
//! Reads camera, lens, exposure time, aperture, ISO, focal length and capture time with
//! the WIC metadata query reader (the same Windows Imaging Component pipeline that
//! decodes the pixels) and adds the embedded ICC profile description that P1-3 already
//! parses for colour management. Everything is best-effort: a missing tag simply stays
//! None and the overlay hides that row, so images without EXIF still get the basic
//! file card and never show empty fields.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{BSTR, HSTRING, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, IWICColorContext, IWICImagingFactory, IWICMetadataQueryReader,
    IWICMetadataQueryWriter, WICColorContextProfile, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::{
    VT_I2, VT_I4, VT_R8, VT_TYPEMASK, VT_UI1, VT_UI2, VT_UI4, VT_UI8, VT_VECTOR,
};

/// Shot parameters + colour space shown in the info overlay. All fields are optional and
/// formatted for display; the UI only renders rows that are present.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageExif {
    /// Camera make + model, e.g. "Canon EOS R5" / "SONY ILCE-7M4".
    pub camera: Option<String>,
    pub lens: Option<String>,
    /// e.g. "f/2.8"
    pub aperture: Option<String>,
    /// e.g. "1/250 s"
    pub shutter: Option<String>,
    /// e.g. "ISO 400"
    pub iso: Option<String>,
    /// e.g. "35 mm"
    pub focal_length: Option<String>,
    /// e.g. "2026-12-20 10:30:00"
    pub taken_at: Option<String>,
    /// Embedded ICC profile description, e.g. "Display P3" / "sRGB IEC61966-2.1".
    pub color_space: Option<String>,
}

impl ImageExif {
    /// True when at least one shooting-parameter row is present (the overlay then shows
    /// the shooting-params card; otherwise that card is hidden entirely).
    pub fn has_shooting_info(&self) -> bool {
        self.camera.is_some()
            || self.lens.is_some()
            || self.aperture.is_some()
            || self.shutter.is_some()
            || self.iso.is_some()
            || self.focal_length.is_some()
            || self.taken_at.is_some()
    }

    /// JSON object embedded in the host -> UI state script. Missing fields are null.
    pub fn to_json(&self) -> String {
        format!(
            "{{\"camera\":{},\"lens\":{},\"aperture\":{},\"shutter\":{},\"iso\":{},\"focal\":{},\"taken_at\":{},\"color_space\":{},\"has_shooting\":{}}}",
            json_opt(&self.camera),
            json_opt(&self.lens),
            json_opt(&self.aperture),
            json_opt(&self.shutter),
            json_opt(&self.iso),
            json_opt(&self.focal_length),
            json_opt(&self.taken_at),
            json_opt(&self.color_space),
            self.has_shooting_info()
        )
    }
}

fn json_opt(value: &Option<String>) -> String {
    match value {
        Some(text) => format!("\"{}\"", json_escape(text)),
        None => "null".to_string(),
    }
}

/// Escapes a string for embedding in a JSON/JS double-quoted literal.
pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Display formatting (pure functions - unit tested without any image files)
// ---------------------------------------------------------------------------

fn trim_float(value: f64, decimals: usize) -> String {
    let text = format!("{:.*}", decimals, value);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// Exposure time: sub-0.3s values read as "1/250 s", slower ones as "0.5 s" / "2 s".
pub fn format_shutter((num, den): (u32, u32)) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let value = num as f64 / den as f64;
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    if value >= 0.3 {
        Some(format!("{} s", trim_float(value, 1)))
    } else {
        let reciprocal = (den as f64 / num as f64).round().max(1.0) as u64;
        Some(format!("1/{reciprocal} s"))
    }
}

/// Aperture: "f/2.8", "f/4", "f/1.8".
pub fn format_aperture((num, den): (u32, u32)) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let value = num as f64 / den as f64;
    if !value.is_finite() || value <= 0.0 || value > 128.0 {
        return None;
    }
    Some(format!("f/{}", trim_float(value, 1)))
}

/// Focal length: "35 mm" for whole millimetres, "4.2 mm" otherwise.
pub fn format_focal_length((num, den): (u32, u32)) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let mm = num as f64 / den as f64;
    if !mm.is_finite() || mm <= 0.0 || mm > 10000.0 {
        return None;
    }
    if (mm - mm.round()).abs() < 0.05 {
        Some(format!("{} mm", mm.round() as u64))
    } else {
        Some(format!("{} mm", trim_float(mm, 1)))
    }
}

/// Camera label from the EXIF Make / Model pair without repeating the brand:
/// ("Canon", "Canon EOS R5") -> "Canon EOS R5", ("Apple", "iPhone 15 Pro") ->
/// "Apple iPhone 15 Pro", ("NIKON CORPORATION", "NIKON D850") -> "NIKON D850".
pub fn join_camera(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let make = make.map(str::trim).filter(|s| !s.is_empty());
    let model = model.map(str::trim).filter(|s| !s.is_empty());
    match (make, model) {
        (Some(mk), Some(md)) => {
            let mk_l = mk.to_ascii_lowercase();
            let md_l = md.to_ascii_lowercase();
            let first_word = mk_l.split_whitespace().next().unwrap_or("");
            let repeats_brand =
                md_l.contains(&mk_l) || (!first_word.is_empty() && md_l.starts_with(first_word));
            if repeats_brand {
                Some(md.to_string())
            } else {
                Some(format!("{mk} {md}"))
            }
        }
        (None, Some(md)) => Some(md.to_string()),
        (Some(mk), None) => Some(mk.to_string()),
        (None, None) => None,
    }
}

/// EXIF DateTimeOriginal is "YYYY:MM:DD HH:MM:SS"; the overlay shows it with date dashes.
/// Unrecognised strings are passed through trimmed so an odd camera format still shows.
pub fn format_exif_datetime(raw: &str) -> Option<String> {
    let text = raw.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if text.is_empty() {
        return None;
    }
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| -> Option<String> {
        let part = bytes.get(range)?;
        if part.iter().all(|b| b.is_ascii_digit()) {
            Some(String::from_utf8_lossy(part).to_string())
        } else {
            None
        }
    };
    if bytes.len() >= 19 {
        if let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(s)) = (
            digits(0..4),
            digits(5..7),
            digits(8..10),
            digits(11..13),
            digits(14..16),
            digits(17..19),
        ) {
            if bytes[10] == b' ' || bytes[10] == b'T' {
                return Some(format!("{y}-{mo}-{d} {h}:{mi}:{s}"));
            }
        }
    }
    Some(text.to_string())
}

// ---------------------------------------------------------------------------
// WIC metadata query reader
// ---------------------------------------------------------------------------

/// IFD0 tag paths: JPEG EXIF APP1 first, then TIFF and PNG eXIf layouts.
fn ifd0_paths(tag: u16) -> Vec<String> {
    vec![
        format!("/app1/ifd/{{ushort={tag}}}"),
        format!("/ifd/{{ushort={tag}}}"),
        format!("/eXIf/ifd/{{ushort={tag}}}"),
        format!("/eXIf/{{ushort={tag}}}"),
    ]
}

/// Exif sub-IFD tag paths (JPEG APP1, TIFF, HEIF and PNG eXIf layouts).
fn exif_ifd_paths(tag: u16) -> Vec<String> {
    vec![
        format!("/app1/ifd/exif/{{ushort={tag}}}"),
        format!("/ifd/exif/{{ushort={tag}}}"),
        format!("/ifd/{{ushort=34665}}/{{ushort={tag}}}"),
        format!("/eXIf/exif/{{ushort={tag}}}"),
        format!("/eXIf/{{ushort=34665}}/{{ushort={tag}}}"),
    ]
}

/// Reads the shot metadata of the file at path. Never fails: formats WIC cannot open
/// (SVG, PSD, QOI, ...) or files without EXIF simply return the default (all None).
///
/// P2-5: WIC cannot open WebP on a stock Windows install, and its PNG decoder does not
/// surface the `eXIf` chunk — so the I-key overlay used to show no shooting parameters for
/// PNG / WebP files exported with EXIF even though P2-3 had written them. Whenever WIC
/// leaves the shooting rows empty, the raw tags are read from the container instead
/// (PNG `eXIf` / WebP `EXIF` chunk, or WIC again for JPEG / TIFF via `SourceExif::read`)
/// and formatted with the very same helpers, closing the export → reopen → `I` read-back
/// loop for JPEG, PNG and WebP alike.
pub fn read_image_exif(path: &Path) -> ImageExif {
    let mut out = read_image_exif_wic(path);
    if !out.has_shooting_info() {
        let src = SourceExif::read(path);
        if !src.is_empty() {
            fill_shooting_from_source(&mut out, &src);
        }
    }
    out
}

/// WIC-only pass of [`read_image_exif`]: EXIF through the metadata query reader plus the
/// embedded ICC profile description. Formats WIC cannot open (WebP without the codec pack,
/// SVG, PSD, ...) or files without metadata yield the default / partial result.
fn read_image_exif_wic(path: &Path) -> ImageExif {
    let _com = ComGuard::init_mta();
    unsafe {
        let Ok(factory) = CoCreateInstance::<_, IWICImagingFactory>(
            &CLSID_WICImagingFactory,
            None,
            CLSCTX_INPROC_SERVER,
        ) else {
            return ImageExif::default();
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
            return ImageExif::default();
        };
        let Ok(frame) = decoder.GetFrame(0) else {
            return ImageExif::default();
        };

        let mut out = ImageExif::default();
        // Colour space: the embedded ICC profile description (the same profile P1-3 feeds
        // into the sRGB colour transform). None = no profile embedded (decoder assumes sRGB).
        let contexts = super::wic::read_frame_color_contexts(&factory, &frame);
        out.color_space = color_space_from_contexts(&contexts);

        let Ok(reader) = frame.GetMetadataQueryReader() else {
            return out;
        };

        let make = query_string(&reader, &ifd0_paths(0x010F));
        let model = query_string(&reader, &ifd0_paths(0x0110));
        out.camera = join_camera(make.as_deref(), model.as_deref());
        // 0xA434 LensModel
        out.lens = query_string(&reader, &exif_ifd_paths(0xA434));
        // 0x829D FNumber, 0x829A ExposureTime, 0x920A FocalLength
        out.aperture = query_rational(&reader, &exif_ifd_paths(0x829D)).and_then(format_aperture);
        out.shutter = query_rational(&reader, &exif_ifd_paths(0x829A)).and_then(format_shutter);
        // 0x8827 ISOSpeedRatings
        out.iso = query_iso(&reader, &exif_ifd_paths(0x8827)).map(|v| format!("ISO {v}"));
        out.focal_length =
            query_rational(&reader, &exif_ifd_paths(0x920A)).and_then(format_focal_length);
        // 0x9003 DateTimeOriginal
        out.taken_at =
            query_string(&reader, &exif_ifd_paths(0x9003)).and_then(|s| format_exif_datetime(&s));
        out
    }
}

/// P2-5: formats the raw `SourceExif` tags (PNG `eXIf` / WebP `EXIF` payload) into the
/// overlay's display strings, filling only the rows WIC could not provide. Mirrors the
/// formatting of the WIC pass row for row, so a saved PNG / WebP shows exactly what the
/// source JPEG showed.
fn fill_shooting_from_source(out: &mut ImageExif, src: &SourceExif) {
    if out.camera.is_none() {
        out.camera = join_camera(src.make.as_deref(), src.model.as_deref());
    }
    if out.lens.is_none() {
        out.lens = src
            .lens_model
            .as_deref()
            .map(|s| s.trim_matches(|c: char| c == '\0' || c.is_whitespace()))
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
    if out.aperture.is_none() {
        out.aperture = src.f_number.and_then(format_aperture);
    }
    if out.shutter.is_none() {
        out.shutter = src.exposure_time.and_then(format_shutter);
    }
    if out.iso.is_none() {
        out.iso = src.iso.filter(|v| *v > 0).map(|v| format!("ISO {v}"));
    }
    if out.focal_length.is_none() {
        out.focal_length = src.focal_length.and_then(format_focal_length);
    }
    if out.taken_at.is_none() {
        out.taken_at = src
            .datetime_original
            .as_deref()
            .and_then(format_exif_datetime);
    }
}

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

fn color_space_from_contexts(contexts: &[IWICColorContext]) -> Option<String> {
    unsafe {
        for ctx in contexts {
            let Ok(kind) = ctx.GetType() else { continue };
            if kind != WICColorContextProfile {
                continue;
            }
            let Some(bytes) = super::wic::color_context_profile_bytes(ctx) else {
                continue;
            };
            let Some(info) = super::wic::parse_icc_profile(&bytes) else {
                continue;
            };
            let desc = info.description.trim();
            if !desc.is_empty() {
                return Some(desc.to_string());
            }
        }
    }
    None
}

/// First query path that resolves to a PROPVARIANT wins.
unsafe fn query_prop(reader: &IWICMetadataQueryReader, paths: &[String]) -> Option<PROPVARIANT> {
    for p in paths {
        let mut val = PROPVARIANT::default();
        let name = HSTRING::from(p.as_str());
        if reader.GetMetadataByName(&name, &mut val).is_ok() {
            return Some(val);
        }
    }
    None
}

fn query_string(reader: &IWICMetadataQueryReader, paths: &[String]) -> Option<String> {
    let val = unsafe { query_prop(reader, paths) }?;
    let bstr = BSTR::try_from(&val).ok()?;
    let text = bstr.to_string();
    let cleaned = text
        .trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Splits the 64-bit value WIC returns for an EXIF RATIONAL (VT_UI8). WIC reads the two
/// little-endian ULONGs of the RATIONAL as one LE u64, so the low 32 bits are the
/// numerator and the high 32 bits are the denominator: RATIONAL(28, 10) -> 0x0000000A_0000001C
/// -> (28, 10). Verified against a real WIC JPEG fixture in the tests below.
pub fn split_rational(raw: u64) -> (u32, u32) {
    (raw as u32, (raw >> 32) as u32)
}

fn query_rational(reader: &IWICMetadataQueryReader, paths: &[String]) -> Option<(u32, u32)> {
    let val = unsafe { query_prop(reader, paths) }?;
    let raw = val.as_raw();
    unsafe {
        let vt = raw.Anonymous.Anonymous.vt;
        let u = raw.Anonymous.Anonymous.Anonymous;
        if (vt & VT_VECTOR.0) != 0 {
            // Some writers (e.g. Pillow) store ExposureTime / FNumber / FocalLength as a
            // pair of SHORTs (type 3, count 2) instead of a RATIONAL. WIC then hands back a
            // vector of two values: (numerator, denominator).
            let elem = vt & VT_TYPEMASK.0;
            if elem == VT_UI2.0 {
                let ca = u.caui;
                if ca.cElems >= 2 && !ca.pElems.is_null() {
                    let num = *ca.pElems as u32;
                    let den = *ca.pElems.add(1) as u32;
                    return Some((num, den));
                }
            } else if elem == VT_UI4.0 {
                let ca = u.caul;
                if ca.cElems >= 2 && !ca.pElems.is_null() {
                    let num = *ca.pElems;
                    let den = *ca.pElems.add(1);
                    return Some((num, den));
                }
            }
            return None;
        }
        if vt == VT_UI8.0 {
            Some(split_rational(u.uhVal))
        } else if vt == VT_UI4.0 {
            Some((u.ulVal, 1))
        } else if vt == VT_I4.0 {
            Some((u.lVal.max(0) as u32, 1))
        } else if vt == VT_UI2.0 {
            Some((u.uiVal as u32, 1))
        } else if vt == VT_R8.0 {
            // Some codecs expose EXIF rationals as doubles (e.g. 0.004 s, 2.8).
            let v = u.dblVal;
            if v.is_finite() && v > 0.0 {
                Some(((v * 1_000_000.0).round() as u32, 1_000_000))
            } else {
                None
            }
        } else {
            None
        }
    }
}

fn query_iso(reader: &IWICMetadataQueryReader, paths: &[String]) -> Option<u32> {
    let val = unsafe { query_prop(reader, paths) }?;
    let raw = val.as_raw();
    unsafe {
        let vt = raw.Anonymous.Anonymous.vt;
        let u = raw.Anonymous.Anonymous.Anonymous;
        if (vt & VT_VECTOR.0) != 0 {
            let elem = vt & VT_TYPEMASK.0;
            if elem == VT_UI2.0 {
                let ca = u.caui;
                if ca.cElems >= 1 && !ca.pElems.is_null() {
                    return Some(*ca.pElems as u32);
                }
            } else if elem == VT_UI4.0 {
                let ca = u.caul;
                if ca.cElems >= 1 && !ca.pElems.is_null() {
                    return Some(*ca.pElems);
                }
            }
            return None;
        }
        if vt == VT_UI2.0 {
            Some(u.uiVal as u32)
        } else if vt == VT_UI4.0 {
            Some(u.ulVal)
        } else if vt == VT_I2.0 {
            Some(u.iVal.max(0) as u32)
        } else {
            u32::try_from(&val).ok()
        }
    }
}

// ---------------------------------------------------------------------------
// P2-3: EXIF preservation on save / export
// ---------------------------------------------------------------------------

/// Raw EXIF tags lifted from the source image so they can be written back when the
/// (already upright, composited) pixels are saved or exported. Values stay in their raw
/// typed form — strings, rationals, shorts — rather than the formatted display strings
/// above, so each tag survives a trip through WIC (JPEG/TIFF) or a TIFF-format EXIF block
/// (PNG `eXIf` / WebP `EXIF`) verbatim.
///
/// `orientation` is recorded for diagnostics only. The decoder already rotated the pixels
/// upright from the source orientation, so every writer here ALWAYS emits Orientation = 1 —
/// writing the source orientation back would rotate the saved image a second time in every
/// other viewer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceExif {
    /// IFD0 Make (0x010F)
    pub make: Option<String>,
    /// IFD0 Model (0x0110)
    pub model: Option<String>,
    /// IFD0 DateTime (0x0132), "YYYY:MM:DD HH:MM:SS"
    pub datetime: Option<String>,
    /// IFD0 Orientation (0x0112) as found in the source — NEVER written back as-is.
    pub orientation: Option<u16>,
    /// Exif ExposureTime (0x829A) — (numerator, denominator)
    pub exposure_time: Option<(u32, u32)>,
    /// Exif FNumber (0x829D)
    pub f_number: Option<(u32, u32)>,
    /// Exif ExposureProgram (0x8822)
    pub exposure_program: Option<u16>,
    /// Exif ISOSpeedRatings (0x8827)
    pub iso: Option<u32>,
    /// Exif ExifVersion (0x9000), four ASCII bytes such as "0232"
    pub exif_version: Option<String>,
    /// Exif DateTimeOriginal (0x9003)
    pub datetime_original: Option<String>,
    /// Exif DateTimeDigitized (0x9004)
    pub datetime_digitized: Option<String>,
    /// Exif MeteringMode (0x9207)
    pub metering_mode: Option<u16>,
    /// Exif Flash (0x9209)
    pub flash: Option<u16>,
    /// Exif FocalLength (0x920A)
    pub focal_length: Option<(u32, u32)>,
    /// Exif WhiteBalance (0xA403)
    pub white_balance: Option<u16>,
    /// Exif FocalLengthIn35mmFilm (0xA405)
    pub focal_length_35mm: Option<u16>,
    /// Exif LensModel (0xA434)
    pub lens_model: Option<String>,
}

/// One TIFF IFD entry on its way into `SourceExif::to_tiff_block`.
struct TiffTag {
    tag: u16,
    typ: u16,
    count: u32,
    /// Payload bytes: `count * type_size` bytes, little-endian values.
    data: Vec<u8>,
}

const TIFF_ASCII: u16 = 2;
const TIFF_SHORT: u16 = 3;
const TIFF_LONG: u16 = 4;
const TIFF_RATIONAL: u16 = 5;
const TIFF_UNDEFINED: u16 = 7;

impl SourceExif {
    /// True when the source carried no EXIF at all (nothing to write back).
    pub fn is_empty(&self) -> bool {
        self.make.is_none()
            && self.model.is_none()
            && self.datetime.is_none()
            && self.orientation.is_none()
            && self.exposure_time.is_none()
            && self.f_number.is_none()
            && self.exposure_program.is_none()
            && self.iso.is_none()
            && self.exif_version.is_none()
            && self.datetime_original.is_none()
            && self.datetime_digitized.is_none()
            && self.metering_mode.is_none()
            && self.flash.is_none()
            && self.focal_length.is_none()
            && self.white_balance.is_none()
            && self.focal_length_35mm.is_none()
            && self.lens_model.is_none()
    }

    /// Reads the writable EXIF tags of `path`. PNG `eXIf` chunks and WebP `EXIF` chunks are
    /// parsed straight from the container bytes (WIC cannot open WebP, and PNG eXIf support
    /// varies); JPEG / TIFF go through the same WIC metadata query reader the info overlay
    /// uses. Never fails: a file without EXIF yields the empty default.
    pub fn read(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "png" => {
                if let Some(block) = png_exif_chunk(path) {
                    let parsed = Self::from_tiff_block(&block);
                    if !parsed.is_empty() {
                        return parsed;
                    }
                }
                Self::default()
            }
            "webp" => webp_source_exif(path).unwrap_or_default(),
            _ => Self::read_with_wic(path),
        }
    }

    fn read_with_wic(path: &Path) -> Self {
        let _com = ComGuard::init_mta();
        unsafe {
            let Ok(factory) = CoCreateInstance::<_, IWICImagingFactory>(
                &CLSID_WICImagingFactory,
                None,
                CLSCTX_INPROC_SERVER,
            ) else {
                return Self::default();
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
                return Self::default();
            };
            let Ok(frame) = decoder.GetFrame(0) else {
                return Self::default();
            };
            let Ok(reader) = frame.GetMetadataQueryReader() else {
                return Self::default();
            };
            Self::from_wic_reader(&reader)
        }
    }

    fn from_wic_reader(reader: &IWICMetadataQueryReader) -> Self {
        let mut out = Self::default();
        out.make = query_string(reader, &ifd0_paths(0x010F));
        out.model = query_string(reader, &ifd0_paths(0x0110));
        out.datetime = query_string(reader, &ifd0_paths(0x0132));
        out.orientation = query_u32(reader, &ifd0_paths(0x0112)).map(|v| v as u16);
        out.exposure_time = query_rational(reader, &exif_ifd_paths(0x829A));
        out.f_number = query_rational(reader, &exif_ifd_paths(0x829D));
        out.exposure_program = query_u32(reader, &exif_ifd_paths(0x8822)).map(|v| v as u16);
        out.iso = query_iso(reader, &exif_ifd_paths(0x8827));
        out.exif_version = query_string(reader, &exif_ifd_paths(0x9000))
            .filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()))
            .or_else(|| {
                // UNDEFINED(4) tags such as ExifVersion come back as VT_VECTOR|VT_UI1.
                query_bytes(reader, &exif_ifd_paths(0x9000))
                    .and_then(|b| String::from_utf8(b).ok())
                    .filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()))
            });
        out.datetime_original = query_string(reader, &exif_ifd_paths(0x9003));
        out.datetime_digitized = query_string(reader, &exif_ifd_paths(0x9004));
        out.metering_mode = query_u32(reader, &exif_ifd_paths(0x9207)).map(|v| v as u16);
        out.flash = query_u32(reader, &exif_ifd_paths(0x9209)).map(|v| v as u16);
        out.focal_length = query_rational(reader, &exif_ifd_paths(0x920A));
        out.white_balance = query_u32(reader, &exif_ifd_paths(0xA403)).map(|v| v as u16);
        out.focal_length_35mm = query_u32(reader, &exif_ifd_paths(0xA405)).map(|v| v as u16);
        out.lens_model = query_string(reader, &exif_ifd_paths(0xA434));
        out
    }

    /// The EXIF orientation tag of the file at `path` (1..=8), `None` when the file carries
    /// no orientation tag or cannot be read. Test-only helper: after a save through this
    /// module the tag must read back as 1 (never the source's orientation).
    #[cfg(test)]
    pub fn read_orientation(path: &Path) -> Option<u16> {
        let _com = ComGuard::init_mta();
        unsafe {
            let factory = CoCreateInstance::<_, IWICImagingFactory>(
                &CLSID_WICImagingFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .ok()?;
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
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            if let Ok(reader) = frame.GetMetadataQueryReader() {
                if let Some(v) = query_u32(&reader, &ifd0_paths(0x0112)) {
                    return Some(v as u16);
                }
            }
        }
        let src = Self::read(path);
        src.orientation
    }

    /// Serialises the tags into a standalone TIFF-format EXIF block (little-endian "II*\0"
    /// header + IFD0 + Exif IFD). This is exactly the payload of a PNG `eXIf` chunk and —
    /// prefixed with "Exif\0\0" — the payload of a WebP `EXIF` chunk. Orientation is always
    /// written as 1.
    pub fn to_tiff_block(&self) -> Vec<u8> {
        let ascii = |tag: u16, value: &Option<String>| -> Option<TiffTag> {
            let text = value.as_ref()?;
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(0);
            Some(TiffTag {
                tag,
                typ: TIFF_ASCII,
                count: bytes.len() as u32,
                data: bytes,
            })
        };
        let short = |tag: u16, value: Option<u16>| -> Option<TiffTag> {
            let v = value?;
            Some(TiffTag {
                tag,
                typ: TIFF_SHORT,
                count: 1,
                data: v.to_le_bytes().to_vec(),
            })
        };
        let rational = |tag: u16, value: Option<(u32, u32)>| -> Option<TiffTag> {
            let (num, den) = value?;
            let mut data = Vec::with_capacity(8);
            data.extend_from_slice(&num.to_le_bytes());
            data.extend_from_slice(&den.to_le_bytes());
            Some(TiffTag {
                tag,
                typ: TIFF_RATIONAL,
                count: 1,
                data,
            })
        };

        let mut ifd0: Vec<TiffTag> = Vec::new();
        ifd0.extend(ascii(0x010F, &self.make));
        ifd0.extend(ascii(0x0110, &self.model));
        // Orientation = 1: pixels were already rotated upright when they were decoded.
        ifd0.push(TiffTag {
            tag: 0x0112,
            typ: TIFF_SHORT,
            count: 1,
            data: 1u16.to_le_bytes().to_vec(),
        });
        ifd0.extend(ascii(0x0132, &self.datetime));

        let mut exif: Vec<TiffTag> = Vec::new();
        exif.extend(rational(0x829A, self.exposure_time));
        exif.extend(rational(0x829D, self.f_number));
        exif.extend(short(0x8822, self.exposure_program));
        exif.extend(short(
            0x8827,
            self.iso.map(|v| v.min(u16::MAX as u32) as u16),
        ));
        let version = self
            .exif_version
            .clone()
            .filter(|v| v.len() == 4)
            .unwrap_or_else(|| "0232".to_string());
        exif.push(TiffTag {
            tag: 0x9000,
            typ: TIFF_UNDEFINED,
            count: 4,
            data: version.into_bytes(),
        });
        exif.extend(ascii(0x9003, &self.datetime_original));
        exif.extend(ascii(0x9004, &self.datetime_digitized));
        exif.extend(short(0x9207, self.metering_mode));
        exif.extend(short(0x9209, self.flash));
        exif.extend(rational(0x920A, self.focal_length));
        exif.extend(short(0xA403, self.white_balance));
        exif.extend(short(0xA405, self.focal_length_35mm));
        exif.extend(ascii(0xA434, &self.lens_model));

        let ifd0_entries = ifd0.len() + usize::from(!exif.is_empty());
        let ifd0_size = 2 + 12 * ifd0_entries + 4;
        let exif_offset = 8 + ifd0_size;
        let exif_size = if exif.is_empty() {
            0
        } else {
            2 + 12 * exif.len() + 4
        };
        let data_start = exif_offset + exif_size;

        if !exif.is_empty() {
            // Exif IFD pointer (0x8769): LONG, inline 4-byte offset.
            ifd0.push(TiffTag {
                tag: 0x8769,
                typ: TIFF_LONG,
                count: 1,
                data: (exif_offset as u32).to_le_bytes().to_vec(),
            });
        }
        ifd0.sort_by_key(|t| t.tag);
        exif.sort_by_key(|t| t.tag);

        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        let mut data: Vec<u8> = Vec::new();
        write_tiff_ifd_le(&mut out, &mut data, &ifd0, data_start);
        if !exif.is_empty() {
            write_tiff_ifd_le(&mut out, &mut data, &exif, data_start);
        }
        out.extend_from_slice(&data);
        out
    }

    /// Parses a TIFF-format EXIF block (the inverse of `to_tiff_block`; understands both
    /// little- and big-endian headers). Unrecognised tags are skipped; garbage yields the
    /// empty default.
    pub fn from_tiff_block(bytes: &[u8]) -> Self {
        let mut out = Self::default();
        if bytes.len() < 8 {
            return out;
        }
        let le = match &bytes[0..2] {
            b"II" => true,
            b"MM" => false,
            _ => return out,
        };
        if tiff_rd16(bytes, 2, le) != Some(42) {
            return out;
        }
        let Some(ifd0) = tiff_rd32(bytes, 4, le) else {
            return out;
        };
        if let Some(exif_ifd) = parse_tiff_ifd(bytes, le, ifd0 as usize, false, &mut out) {
            parse_tiff_ifd(bytes, le, exif_ifd as usize, true, &mut out);
        }
        out
    }
}

fn write_tiff_ifd_le(
    out: &mut Vec<u8>,
    data: &mut Vec<u8>,
    entries: &[TiffTag],
    data_start: usize,
) {
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.tag.to_le_bytes());
        out.extend_from_slice(&e.typ.to_le_bytes());
        out.extend_from_slice(&e.count.to_le_bytes());
        if e.data.len() <= 4 {
            out.extend_from_slice(&e.data);
            out.resize(out.len() + (4 - e.data.len()), 0);
        } else {
            let offset = data_start + data.len();
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            data.extend_from_slice(&e.data);
            if data.len() % 2 == 1 {
                data.push(0);
            }
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes()); // next IFD offset
}

fn tiff_rd16(bytes: &[u8], off: usize, le: bool) -> Option<u16> {
    let b = bytes.get(off..off + 2)?;
    Some(if le {
        u16::from_le_bytes([b[0], b[1]])
    } else {
        u16::from_be_bytes([b[0], b[1]])
    })
}

fn tiff_rd32(bytes: &[u8], off: usize, le: bool) -> Option<u32> {
    let b = bytes.get(off..off + 4)?;
    Some(if le {
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    } else {
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    })
}

/// Walks one TIFF IFD. Returns the Exif IFD pointer (tag 0x8769) when present in IFD0.
fn parse_tiff_ifd(
    bytes: &[u8],
    le: bool,
    ifd_off: usize,
    exif: bool,
    out: &mut SourceExif,
) -> Option<u32> {
    let count = tiff_rd16(bytes, ifd_off, le)? as usize;
    let type_size = |typ: u16| -> usize {
        match typ {
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => 1,
        }
    };
    let entry_bytes = |entry: usize, typ: u16, count: u32| -> Option<Vec<u8>> {
        let size = type_size(typ).checked_mul(count as usize)?;
        if size <= 4 {
            bytes.get(entry + 8..entry + 8 + size).map(|s| s.to_vec())
        } else {
            let off = tiff_rd32(bytes, entry + 8, le)? as usize;
            bytes.get(off..off + size).map(|s| s.to_vec())
        }
    };
    let as_ascii = |v: &[u8]| -> Option<String> {
        let end = v.iter().position(|b| *b == 0).unwrap_or(v.len());
        let s = String::from_utf8_lossy(&v[..end]).trim().to_string();
        (!s.is_empty()).then_some(s)
    };
    let as_u32 = |v: &[u8]| -> Option<u32> {
        match v.len() {
            2 => Some(tiff_rd16(v, 0, le)? as u32),
            4 => tiff_rd32(v, 0, le),
            _ => None,
        }
    };
    let as_rational = |v: &[u8]| -> Option<(u32, u32)> {
        if v.len() < 8 {
            return None;
        }
        Some((tiff_rd32(v, 0, le)?, tiff_rd32(v, 4, le)?))
    };

    let mut exif_ptr = None;
    for i in 0..count {
        let entry = ifd_off + 2 + i * 12;
        let Some(tag) = tiff_rd16(bytes, entry, le) else {
            break;
        };
        let Some(typ) = tiff_rd16(bytes, entry + 2, le) else {
            break;
        };
        let Some(cnt) = tiff_rd32(bytes, entry + 4, le) else {
            break;
        };
        if !exif && tag == 0x8769 {
            exif_ptr = tiff_rd32(bytes, entry + 8, le);
            continue;
        }
        let Some(v) = entry_bytes(entry, typ, cnt) else {
            continue;
        };
        if !exif {
            match tag {
                0x010F => out.make = as_ascii(&v),
                0x0110 => out.model = as_ascii(&v),
                0x0112 => out.orientation = as_u32(&v).map(|x| x as u16),
                0x0132 => out.datetime = as_ascii(&v),
                _ => {}
            }
        } else {
            match tag {
                0x829A => out.exposure_time = as_rational(&v),
                0x829D => out.f_number = as_rational(&v),
                0x8822 => out.exposure_program = as_u32(&v).map(|x| x as u16),
                0x8827 => out.iso = as_u32(&v),
                0x9000 => {
                    out.exif_version = std::str::from_utf8(&v[..v.len().min(4)])
                        .ok()
                        .map(|s| s.trim_matches('\0').to_string())
                        .filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()));
                }
                0x9003 => out.datetime_original = as_ascii(&v),
                0x9004 => out.datetime_digitized = as_ascii(&v),
                0x9207 => out.metering_mode = as_u32(&v).map(|x| x as u16),
                0x9209 => out.flash = as_u32(&v).map(|x| x as u16),
                0x920A => out.focal_length = as_rational(&v),
                0xA403 => out.white_balance = as_u32(&v).map(|x| x as u16),
                0xA405 => out.focal_length_35mm = as_u32(&v).map(|x| x as u16),
                0xA434 => out.lens_model = as_ascii(&v),
                _ => {}
            }
        }
    }
    exif_ptr
}

fn query_u32(reader: &IWICMetadataQueryReader, paths: &[String]) -> Option<u32> {
    let val = unsafe { query_prop(reader, paths) }?;
    let raw = val.as_raw();
    unsafe {
        let vt = raw.Anonymous.Anonymous.vt;
        let u = raw.Anonymous.Anonymous.Anonymous;
        if (vt & VT_VECTOR.0) != 0 {
            let elem = vt & VT_TYPEMASK.0;
            if elem == VT_UI2.0 {
                let ca = u.caui;
                if ca.cElems >= 1 && !ca.pElems.is_null() {
                    return Some(*ca.pElems as u32);
                }
            } else if elem == VT_UI4.0 {
                let ca = u.caul;
                if ca.cElems >= 1 && !ca.pElems.is_null() {
                    return Some(*ca.pElems);
                }
            }
            return None;
        }
        if vt == VT_UI2.0 {
            Some(u.uiVal as u32)
        } else if vt == VT_UI4.0 {
            Some(u.ulVal)
        } else if vt == VT_I2.0 {
            Some(u.iVal.max(0) as u32)
        } else if vt == VT_I4.0 {
            Some(u.lVal.max(0) as u32)
        } else if vt == VT_UI8.0 {
            Some(u.uhVal as u32)
        } else {
            None
        }
    }
}

/// Reads a `VT_VECTOR | VT_UI1` PROPVARIANT (UNDEFINED / BYTE EXIF tags such as
/// ExifVersion) as raw bytes.
fn query_bytes(reader: &IWICMetadataQueryReader, paths: &[String]) -> Option<Vec<u8>> {
    let val = unsafe { query_prop(reader, paths) }?;
    let raw = val.as_raw();
    unsafe {
        let vt = raw.Anonymous.Anonymous.vt;
        if (vt & VT_VECTOR.0) != 0 && (vt & VT_TYPEMASK.0) == VT_UI1.0 {
            let ca = raw.Anonymous.Anonymous.Anonymous.caub;
            if ca.cElems >= 1 && !ca.pElems.is_null() {
                return Some(std::slice::from_raw_parts(ca.pElems, ca.cElems as usize).to_vec());
            }
        }
        None
    }
}

/// Reads the `eXIf` chunk payload (a TIFF-format EXIF block) out of a PNG file. Walks the
/// chunk headers and seeks past the pixel data instead of loading the whole file, so the
/// I-key overlay stays instant even on a very large PNG (P2-5: `read_image_exif` now calls
/// this for every PNG that WIC reports no shooting parameters for).
pub(crate) fn png_exif_chunk(path: &Path) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let mut sig = [0u8; 8];
    file.read_exact(&mut sig).ok()?;
    if &sig != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut pos: u64 = 8;
    loop {
        let mut head = [0u8; 8];
        file.read_exact(&mut head).ok()?;
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64;
        let kind = &head[4..8];
        pos = pos.checked_add(8)?;
        if kind == b"eXIf" {
            // A sanity cap: an EXIF block is kilobytes, never a second copy of the pixels.
            if len == 0 || len > 32 * 1024 * 1024 {
                return None;
            }
            let mut data = vec![0u8; len as usize];
            file.read_exact(&mut data).ok()?;
            return Some(data);
        }
        if kind == b"IEND" {
            return None;
        }
        // Skip the chunk payload and its 4-byte CRC.
        pos = pos.checked_add(len)?.checked_add(4)?;
        if file.seek(SeekFrom::Start(pos)).is_err() {
            return None;
        }
    }
}

/// Same as `png_exif_chunk` on an in-memory PNG (used by the export tests).
#[cfg(test)]
pub(crate) fn png_exif_chunk_from_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 8 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start.checked_add(len)?;
        if data_end + 4 > bytes.len() {
            return None;
        }
        if kind == b"eXIf" {
            return Some(bytes[data_start..data_end].to_vec());
        }
        if kind == b"IEND" {
            break;
        }
        pos = data_end + 4;
    }
    None
}

/// Pulls the `EXIF` chunk payload out of a WebP file by walking the RIFF chunks and seeking
/// past the image data (P2-5: streaming, so the I-key overlay never loads a multi-megabyte
/// animation into memory just to read a few hundred bytes of EXIF). WIC cannot read WebP on
/// a stock Windows install, so this container walk is the only WebP metadata source.
fn webp_exif_chunk(path: &Path) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 12];
    file.read_exact(&mut head).ok()?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WEBP" {
        return None;
    }
    let riff_end =
        8u64.checked_add(u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as u64)?;
    let mut pos: u64 = 12;
    while pos + 8 <= riff_end {
        let mut ch = [0u8; 8];
        file.read_exact(&mut ch).ok()?;
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        pos = pos.checked_add(8)?;
        if &ch[0..4] == b"EXIF" {
            if size == 0 || size > 32 * 1024 * 1024 {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            file.read_exact(&mut data).ok()?;
            return Some(data);
        }
        // RIFF chunks are padded to an even size.
        pos = pos.checked_add(size)?.checked_add(size & 1)?;
        if file.seek(SeekFrom::Start(pos)).is_err() {
            return None;
        }
    }
    None
}

/// Parses the WebP `EXIF` chunk of `path` into raw tags.
fn webp_source_exif(path: &Path) -> Option<SourceExif> {
    let meta = webp_exif_chunk(path)?;
    let block = meta.strip_prefix(b"Exif\0\0").unwrap_or(&meta);
    let src = SourceExif::from_tiff_block(block);
    (!src.is_empty()).then_some(src)
}

/// Builds a `VT_LPWSTR` PROPVARIANT (WIC's native string type for EXIF ASCII tags). The
/// buffer is allocated with `CoTaskMemAlloc`, so `PropVariantClear` (run by the
/// PROPVARIANT destructor) frees it like any other COM string.
unsafe fn propvariant_lpwstr(text: &str) -> PROPVARIANT {
    use windows::core::imp;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();
    let ptr = CoTaskMemAlloc(bytes) as *mut u16;
    if ptr.is_null() {
        return PROPVARIANT::default();
    }
    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
    const VT_LPWSTR: u16 = 31;
    let raw = imp::PROPVARIANT {
        Anonymous: imp::PROPVARIANT_0 {
            Anonymous: imp::PROPVARIANT_0_0 {
                vt: VT_LPWSTR,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: imp::PROPVARIANT_0_0_0 { pwszVal: ptr },
            },
        },
    };
    PROPVARIANT::from_raw(raw)
}

/// Builds a `VT_VECTOR | VT_UI1` PROPVARIANT — WIC's shape for UNDEFINED EXIF tags such
/// as ExifVersion (four ASCII bytes). Freed by `PropVariantClear` like any COM allocation.
unsafe fn propvariant_blob(bytes: &[u8]) -> PROPVARIANT {
    use windows::core::imp;
    if bytes.is_empty() {
        return PROPVARIANT::default();
    }
    let ptr = CoTaskMemAlloc(bytes.len()) as *mut u8;
    if ptr.is_null() {
        return PROPVARIANT::default();
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    const VT_VECTOR_UI1: u16 = 0x1000 | 17; // VT_VECTOR | VT_UI1
    let raw = imp::PROPVARIANT {
        Anonymous: imp::PROPVARIANT_0 {
            Anonymous: imp::PROPVARIANT_0_0 {
                vt: VT_VECTOR_UI1,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: imp::PROPVARIANT_0_0_0 {
                    caub: imp::CAUB {
                        cElems: bytes.len() as u32,
                        pElems: ptr,
                    },
                },
            },
        },
    };
    PROPVARIANT::from_raw(raw)
}

unsafe fn set_wic_tag(writer: &IWICMetadataQueryWriter, path: &str, value: &PROPVARIANT) -> bool {
    writer
        .SetMetadataByName(&HSTRING::from(path), value)
        .is_ok()
}

unsafe fn wic_put_string(
    writer: &IWICMetadataQueryWriter,
    path: &str,
    value: &Option<String>,
) -> bool {
    match value {
        Some(text) => {
            let pv = propvariant_lpwstr(text);
            set_wic_tag(writer, path, &pv)
        }
        None => false,
    }
}

unsafe fn wic_put_short(writer: &IWICMetadataQueryWriter, path: &str, value: Option<u16>) -> bool {
    match value {
        Some(v) => {
            let pv = PROPVARIANT::from(v);
            set_wic_tag(writer, path, &pv)
        }
        None => false,
    }
}

unsafe fn wic_put_rational(
    writer: &IWICMetadataQueryWriter,
    path: &str,
    value: Option<(u32, u32)>,
) -> bool {
    match value {
        // WIC packs EXIF RATIONAL as VT_UI8: low 32 bits numerator, high 32 bits denominator.
        Some((num, den)) if den != 0 => {
            let pv = PROPVARIANT::from(((den as u64) << 32) | num as u64);
            set_wic_tag(writer, path, &pv)
        }
        _ => false,
    }
}

/// Writes `src` through an encoder's metadata query writer. `jpeg_layout` selects the JPEG
/// paths (`/app1/ifd/...`, `/app1/ifd/exif/...`); TIFF uses `/ifd/...`. Orientation is
/// always written as 1 (see `SourceExif`). Individual tag failures are ignored — EXIF is
/// best-effort metadata; the returned count tells the caller whether anything landed.
pub(crate) unsafe fn write_source_exif_wic(
    writer: &IWICMetadataQueryWriter,
    src: &SourceExif,
    jpeg_layout: bool,
) -> usize {
    let prefix = if jpeg_layout { "/app1/ifd" } else { "/ifd" };
    let sub = format!("{prefix}/exif");
    let top = |tag: u16| format!("{prefix}/{{ushort={tag}}}");
    let deep = |tag: u16| format!("{sub}/{{ushort={tag}}}");
    let mut ok = 0usize;
    let mut bump = |landed: bool| {
        if landed {
            ok += 1;
        }
    };

    // Orientation = 1: the saved pixels are already upright.
    bump(wic_put_short(writer, &top(0x0112), Some(1)));
    bump(wic_put_string(writer, &top(0x010F), &src.make));
    bump(wic_put_string(writer, &top(0x0110), &src.model));
    bump(wic_put_string(writer, &top(0x0132), &src.datetime));
    bump(wic_put_rational(writer, &deep(0x829A), src.exposure_time));
    bump(wic_put_rational(writer, &deep(0x829D), src.f_number));
    bump(wic_put_short(writer, &deep(0x8822), src.exposure_program));
    bump(wic_put_short(
        writer,
        &deep(0x8827),
        src.iso.map(|v| v.min(u16::MAX as u32) as u16),
    ));
    if let Some(ver) = src.exif_version.as_ref().filter(|v| v.len() == 4) {
        let pv = propvariant_blob(ver.as_bytes());
        bump(set_wic_tag(writer, &deep(0x9000), &pv));
    }
    bump(wic_put_string(
        writer,
        &deep(0x9003),
        &src.datetime_original,
    ));
    bump(wic_put_string(
        writer,
        &deep(0x9004),
        &src.datetime_digitized,
    ));
    bump(wic_put_short(writer, &deep(0x9207), src.metering_mode));
    bump(wic_put_short(writer, &deep(0x9209), src.flash));
    bump(wic_put_rational(writer, &deep(0x920A), src.focal_length));
    bump(wic_put_short(writer, &deep(0xA403), src.white_balance));
    bump(wic_put_short(writer, &deep(0xA405), src.focal_length_35mm));
    bump(wic_put_string(writer, &deep(0xA434), &src.lens_model));
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutter_formatting_reads_fractions_and_seconds() {
        assert_eq!(format_shutter((1, 250)).as_deref(), Some("1/250 s"));
        assert_eq!(format_shutter((10, 2500)).as_deref(), Some("1/250 s"));
        assert_eq!(format_shutter((1, 4)).as_deref(), Some("1/4 s"));
        assert_eq!(format_shutter((6, 10)).as_deref(), Some("0.6 s"));
        assert_eq!(format_shutter((13, 10)).as_deref(), Some("1.3 s"));
        assert_eq!(format_shutter((2, 1)).as_deref(), Some("2 s"));
        assert_eq!(format_shutter((30, 1)).as_deref(), Some("30 s"));
        assert_eq!(format_shutter((0, 250)), None);
        assert_eq!(format_shutter((1, 0)), None);
    }

    #[test]
    fn aperture_focal_and_iso_formatting() {
        assert_eq!(format_aperture((28, 10)).as_deref(), Some("f/2.8"));
        assert_eq!(format_aperture((40, 10)).as_deref(), Some("f/4"));
        assert_eq!(format_aperture((178, 100)).as_deref(), Some("f/1.8"));
        assert_eq!(format_aperture((0, 1)), None);
        assert_eq!(format_aperture((1, 0)), None);

        assert_eq!(format_focal_length((350, 10)).as_deref(), Some("35 mm"));
        assert_eq!(format_focal_length((42, 10)).as_deref(), Some("4.2 mm"));
        assert_eq!(format_focal_length((24, 1)).as_deref(), Some("24 mm"));
        assert_eq!(format_focal_length((0, 0)), None);
    }

    #[test]
    fn camera_label_joins_without_repeating_brand() {
        assert_eq!(
            join_camera(Some("Canon"), Some("Canon EOS R5")).as_deref(),
            Some("Canon EOS R5")
        );
        assert_eq!(
            join_camera(Some("NIKON CORPORATION"), Some("NIKON D850")).as_deref(),
            Some("NIKON D850")
        );
        assert_eq!(
            join_camera(Some("Apple"), Some("iPhone 15 Pro")).as_deref(),
            Some("Apple iPhone 15 Pro")
        );
        assert_eq!(
            join_camera(Some("SONY"), Some("ILCE-7M4")).as_deref(),
            Some("SONY ILCE-7M4")
        );
        assert_eq!(join_camera(None, Some("  ")).as_deref(), None);
        assert_eq!(
            join_camera(None, Some("Pixel 9")).as_deref(),
            Some("Pixel 9")
        );
        assert_eq!(join_camera(Some("Leica"), None).as_deref(), Some("Leica"));
    }

    #[test]
    fn exif_datetime_swaps_date_separators() {
        assert_eq!(
            format_exif_datetime("2026:12:20 10:30:00").as_deref(),
            Some("2026-12-20 10:30:00")
        );
        assert_eq!(
            format_exif_datetime(" 2026:01:02 03:04:05\0").as_deref(),
            Some("2026-01-02 03:04:05")
        );
        assert_eq!(format_exif_datetime("   ").as_deref(), None);
        // Unknown camera formats still display rather than vanishing.
        assert_eq!(
            format_exif_datetime("2026/12/20 10:30").as_deref(),
            Some("2026/12/20 10:30")
        );
    }

    #[test]
    fn exif_json_embeds_nulls_and_escapes_strings() {
        let empty = ImageExif::default();
        assert!(!empty.has_shooting_info());
        let json = empty.to_json();
        assert!(json.contains("\"camera\":null"));
        assert!(json.contains("\"has_shooting\":false"));

        let exif = ImageExif {
            camera: Some("Canon \"EOS\" R5".to_string()),
            lens: Some("RF24-70mm F2.8 L IS USM".to_string()),
            aperture: Some("f/2.8".to_string()),
            shutter: Some("1/250 s".to_string()),
            iso: Some("ISO 400".to_string()),
            focal_length: Some("35 mm".to_string()),
            taken_at: Some("2026-12-20 10:30:00".to_string()),
            color_space: Some("Display P3".to_string()),
        };
        assert!(exif.has_shooting_info());
        let json = exif.to_json();
        assert!(json.contains("\"camera\":\"Canon \\\"EOS\\\" R5\""));
        assert!(json.contains("\"aperture\":\"f/2.8\""));
        assert!(json.contains("\"color_space\":\"Display P3\""));
        assert!(json.contains("\"has_shooting\":true"));
    }

    #[test]
    fn split_rational_reads_low_word_numerator() {
        // WIC packs RATIONAL(num, den) as a LE u64: low word = num, high word = den.
        assert_eq!(split_rational(250u64 << 32 | 1), (1, 250));
        assert_eq!(split_rational(10u64 << 32 | 28), (28, 10));
    }

    #[test]
    fn read_image_exif_of_a_missing_file_is_empty_and_never_panics() {
        let missing = std::env::temp_dir().join("glassview-exif-missing-xyz.png");
        let _ = std::fs::remove_file(&missing);
        let exif = read_image_exif(&missing);
        assert_eq!(exif, ImageExif::default());
        assert!(!exif.has_shooting_info());
    }

    /// Real WIC metadata read: a 16x16 JPEG with a hand-built EXIF APP1 segment (Make Canon /
    /// Model Canon EOS R5 / Lens RF24-70mm F2.8 L IS USM / f/2.8 / 1/250 s / ISO 400 / 35 mm /
    /// 2026:12:20 10:30:00). Proves the EXIF query paths and the PROPVARIANT decoding
    /// (rationals, inline SHORT ISO, ASCII strings) against the real Windows Imaging Component.
    const EXIF_JPEG_B64: &str = "/9j/4QDrRXhpZgAASUkqAAgAAAAEAA8BAgAGAAAAPgAAABABAgANAAAARAAAABIBAwABAAAAAQAAAGmHBAABAAAAUQAAAAAAAABDYW5vbgBDYW5vbiBFT1MgUjUABgCaggUAAQAAAJ8AAACdggUAAQAAAKcAAAAniAMAAQAAAJABAAADkAIAFAAAALcAAAAKkgUAAQAAAK8AAAA0pAIAGAAAAMsAAAAAAAAAAQAAAPoAAAAcAAAACgAAAF4BAAAKAAAAMjAyNjoxMjoyMCAxMDozMDowMABSRjI0LTcwbW0gRjIuOCBMIElTIFVTTQD/4AAQSkZJRgABAQEAYABgAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4RDgsLEBYQERMUFRUVDA8XGBYUGBIUFRT/2wBDAQMEBAUEBQkFBQkUDQsNFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBT/wAARCAAQABADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwD0v9jv9mjw78ZtM1fxR4tWW+0uzvfsNtp0Fy0SyuIt0hm2gNtHmwldjg5Vtwxwdj9uz9lPwd4Q+FN9498HaXFoN7p96kupQR3EnkzwzyCPEcR3KjLK8e1U2IEMnBwgEn7BH7Rnhvw54U1zwZ4u8RWWhfY7n7fp1xrGoCGF4pAFkhjMmETa679u7LGdyF+VjXQ/8FCv2l/DOgfBbWPBfh/xJZ6h4p1m6/sy6ttK1EGewhjcNc+cI87c7RAYnKFhK/3gjivHpU6P1a9le3zufo+PxmZf23bmly8ysrvl5dL+W2/n6H//2Q==";

    fn b64_decode(input: &str) -> Vec<u8> {
        let val = |c: u8| -> u8 {
            match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                _ => 63,
            }
        };
        let mut out = Vec::new();
        for chunk in input.trim().as_bytes().chunks(4) {
            if chunk.len() < 4 || chunk[0] == b'=' {
                break;
            }
            let n = ((val(chunk[0]) as u32) << 18)
                | ((val(chunk[1]) as u32) << 12)
                | ((val(chunk[2]) as u32) << 6)
                | val(chunk[3]) as u32;
            out.push((n >> 16) as u8);
            if chunk[2] != b'=' {
                out.push((n >> 8) as u8);
            }
            if chunk[3] != b'=' {
                out.push(n as u8);
            }
        }
        out
    }

    #[test]
    fn read_image_exif_decodes_a_real_jpeg_with_exif() {
        let bytes = b64_decode(EXIF_JPEG_B64);
        assert_eq!(&bytes[..3], &[0xFF, 0xD8, 0xFF]);
        let path =
            std::env::temp_dir().join(format!("glassview-exif-real-{}.jpg", std::process::id()));
        std::fs::write(&path, &bytes).expect("write fixture");
        let exif = read_image_exif(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(exif.camera.as_deref(), Some("Canon EOS R5"));
        assert_eq!(exif.lens.as_deref(), Some("RF24-70mm F2.8 L IS USM"));
        assert_eq!(exif.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(exif.shutter.as_deref(), Some("1/250 s"));
        assert_eq!(exif.iso.as_deref(), Some("ISO 400"));
        assert_eq!(exif.focal_length.as_deref(), Some("35 mm"));
        assert_eq!(exif.taken_at.as_deref(), Some("2026-12-20 10:30:00"));
        assert!(exif.has_shooting_info());
        // No iCCP/ICC_PROFILE chunk in this JPEG: the decoder treats it as sRGB.
        assert_eq!(exif.color_space, None);
    }

    /// P2-3: some writers (Pillow) store ExposureTime / FNumber / FocalLength as a pair of
    /// SHORTs (EXIF type 3, count 2) instead of a RATIONAL. WIC hands that back as a
    /// VT_VECTOR|VT_UI2, so the rational reader must accept the (num, den) pair too —
    /// otherwise those rows vanish from the overlay and are lost on save.
    const PIL_SHORT_RATIONALS_JPEG_B64: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/4QCuRXhpZgAATU0AKgAAAAgABAEPAAIAAAAHAAAAPgEQAAIAAAAJAAAARgESAAMAAAABAAEAAIdpAAQAAAABAAAAUAAAAABQaWxDYW0AAFBpbENhbSBYAAAABYKaAAMAAAACAAEAfYKdAAMAAAACABQACognAAMAAAABAMgAAJADAAIAAAAUAAAAkpIKAAMAAAACADIAAQAAAAAyMDI2OjAxOjAyIDAzOjA0OjA1AP/bAEMABgQFBgUEBgYFBgcHBggKEAoKCQkKFA4PDBAXFBgYFxQWFhodJR8aGyMcFhYgLCAjJicpKikZHy0wLSgwJSgpKP/bAEMBBwcHCggKEwoKEygaFhooKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKP/AABEIABAAEAMBIgACEQEDEQH/xAAfAAABBQEBAQEBAQAAAAAAAAAAAQIDBAUGBwgJCgv/xAC1EAACAQMDAgQDBQUEBAAAAX0BAgMABBEFEiExQQYTUWEHInEUMoGRoQgjQrHBFVLR8CQzYnKCCQoWFxgZGiUmJygpKjQ1Njc4OTpDREVGR0hJSlNUVVZXWFlaY2RlZmdoaWpzdHV2d3h5eoOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4eLj5OXm5+jp6vHy8/T19vf4+fr/xAAfAQADAQEBAQEBAQEBAAAAAAAAAQIDBAUGBwgJCgv/xAC1EQACAQIEBAMEBwUEBAABAncAAQIDEQQFITEGEkFRB2FxEyIygQgUQpGhscEJIzNS8BVictEKFiQ04SXxFxgZGiYnKCkqNTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqCg4SFhoeIiYqSk5SVlpeYmZqio6Slpqeoqaqys7S1tre4ubrCw8TFxsfIycrS09TV1tfY2dri4+Tl5ufo6ery8/T19vf4+fr/2gAMAwEAAhEDEQA/AJ6KKK+xPnD/2Q==";

    #[test]
    fn read_image_exif_decodes_short_pair_rationals() {
        let bytes = b64_decode(PIL_SHORT_RATIONALS_JPEG_B64);
        assert_eq!(&bytes[..3], &[0xFF, 0xD8, 0xFF]);
        let path =
            std::env::temp_dir().join(format!("glassview-exif-pil-{}.jpg", std::process::id()));
        std::fs::write(&path, &bytes).expect("write fixture");
        let exif = read_image_exif(&path);
        let raw = SourceExif::read(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(exif.camera.as_deref(), Some("PilCam X"));
        assert_eq!(exif.shutter.as_deref(), Some("1/125 s"));
        assert_eq!(exif.aperture.as_deref(), Some("f/2"));
        assert_eq!(exif.focal_length.as_deref(), Some("50 mm"));
        assert_eq!(exif.iso.as_deref(), Some("ISO 200"));
        assert_eq!(exif.taken_at.as_deref(), Some("2026-01-02 03:04:05"));
        assert_eq!(raw.exposure_time, Some((1, 125)));
        assert_eq!(raw.f_number, Some((20, 10)));
        assert_eq!(raw.focal_length, Some((50, 1)));
    }

    #[test]
    fn read_image_exif_of_a_plain_png_yields_no_shooting_rows() {
        // A valid PNG with no EXIF and no ICC: WIC opens it, every EXIF field stays None,
        // so the overlay shows only the basic file card (no empty rows).
        let mut rgba = Vec::new();
        for _ in 0..4 * 4 {
            rgba.extend_from_slice(&[10, 120, 220, 255]);
        }
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 4, 4);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().expect("png header");
            w.write_image_data(&rgba).expect("png data");
            w.finish().expect("png finish");
        }
        let path =
            std::env::temp_dir().join(format!("glassview-exif-plain-{}.png", std::process::id()));
        std::fs::write(&path, &png_bytes).expect("write fixture");
        let exif = read_image_exif(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(exif, ImageExif::default());
        assert!(!exif.has_shooting_info());
    }

    /// The Canon EOS R5 tag set used by the P2-3 export fixtures (mirrors test_source_exif
    /// in src/io/export.rs).
    fn canon_source_exif() -> SourceExif {
        SourceExif {
            make: Some("Canon".into()),
            model: Some("Canon EOS R5".into()),
            datetime: Some("2026:12:20 10:30:00".into()),
            orientation: Some(6),
            exposure_time: Some((1, 250)),
            f_number: Some((28, 10)),
            exposure_program: Some(2),
            iso: Some(400),
            exif_version: Some("0232".into()),
            datetime_original: Some("2026:12:20 10:30:00".into()),
            datetime_digitized: Some("2026:12:20 10:30:01".into()),
            metering_mode: Some(5),
            flash: Some(16),
            focal_length: Some((35, 1)),
            white_balance: Some(0),
            focal_length_35mm: Some(35),
            lens_model: Some("RF24-70mm F2.8 L IS USM".into()),
        }
    }

    /// A valid 4×4 RGBA PNG (signature + IHDR + IDAT + IEND) with no metadata chunks.
    fn tiny_png_bytes() -> Vec<u8> {
        let mut rgba = Vec::new();
        for _ in 0..4 * 4 {
            rgba.extend_from_slice(&[10, 120, 220, 255]);
        }
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 4, 4);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().expect("png header");
            w.write_image_data(&rgba).expect("png data");
            w.finish().expect("png finish");
        }
        png_bytes
    }

    /// P2-5: a PNG exported by 琉璃看图 (P2-3) carries its EXIF in an `eXIf` chunk that WIC
    /// does not surface — `read_image_exif` must fall back to the container chunk so the
    /// I-key overlay shows the same shooting rows as the source JPEG.
    #[test]
    fn read_image_exif_reads_png_exif_chunk_after_export() {
        let src = canon_source_exif();
        let mut png_bytes = tiny_png_bytes();
        // Insert the eXIf chunk right after IHDR (8-byte signature + 25-byte IHDR chunk).
        let block = src.to_tiff_block();
        let mut chunk = Vec::with_capacity(12 + block.len());
        chunk.extend_from_slice(&(block.len() as u32).to_be_bytes());
        chunk.extend_from_slice(b"eXIf");
        chunk.extend_from_slice(&block);
        let mut crc = flate2::Crc::new();
        crc.update(b"eXIf");
        crc.update(&block);
        chunk.extend_from_slice(&crc.sum().to_be_bytes());
        let at = 8 + 25;
        png_bytes.splice(at..at, chunk);

        let path =
            std::env::temp_dir().join(format!("glassview-exif-png-{}.png", std::process::id()));
        std::fs::write(&path, &png_bytes).expect("write png fixture");
        let exif = read_image_exif(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(exif.camera.as_deref(), Some("Canon EOS R5"));
        assert_eq!(exif.lens.as_deref(), Some("RF24-70mm F2.8 L IS USM"));
        assert_eq!(exif.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(exif.shutter.as_deref(), Some("1/250 s"));
        assert_eq!(exif.iso.as_deref(), Some("ISO 400"));
        assert_eq!(exif.focal_length.as_deref(), Some("35 mm"));
        assert_eq!(exif.taken_at.as_deref(), Some("2026-12-20 10:30:00"));
        assert!(exif.has_shooting_info());
    }

    /// P2-5: WebP is not decodable by WIC on a stock Windows install, so `read_image_exif`
    /// used to return nothing for a WebP exported with EXIF. The container `EXIF` chunk must
    /// feed the overlay through the same formatting helpers.
    #[test]
    fn read_image_exif_reads_webp_exif_chunk_after_export() {
        let src = canon_source_exif();
        let mut out: Vec<u8> = Vec::new();
        {
            let mut enc = image_webp::WebPEncoder::new(&mut out);
            let mut payload = b"Exif\0\0".to_vec();
            payload.extend_from_slice(&src.to_tiff_block());
            enc.set_exif_metadata(payload);
            enc.encode(
                &[10u8, 60, 200, 255].repeat(4),
                2,
                2,
                image_webp::ColorType::Rgba8,
            )
            .expect("encode webp fixture");
        }
        let path =
            std::env::temp_dir().join(format!("glassview-exif-webp-{}.webp", std::process::id()));
        std::fs::write(&path, &out).expect("write webp fixture");
        let exif = read_image_exif(&path);
        let raw = SourceExif::read(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(raw.make.as_deref(), Some("Canon"));
        assert_eq!(exif.camera.as_deref(), Some("Canon EOS R5"));
        assert_eq!(exif.lens.as_deref(), Some("RF24-70mm F2.8 L IS USM"));
        assert_eq!(exif.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(exif.shutter.as_deref(), Some("1/250 s"));
        assert_eq!(exif.iso.as_deref(), Some("ISO 400"));
        assert_eq!(exif.focal_length.as_deref(), Some("35 mm"));
        assert_eq!(exif.taken_at.as_deref(), Some("2026-12-20 10:30:00"));
        assert!(exif.has_shooting_info());
    }

    /// P2-5: the fallback formats raw tags exactly like the WIC pass, keeps the colour
    /// space WIC already found, and never overwrites a row WIC did provide.
    #[test]
    fn fill_shooting_from_source_matches_wic_formatting_and_keeps_existing_rows() {
        let src = canon_source_exif();
        let mut out = ImageExif {
            color_space: Some("Display P3".into()),
            ..Default::default()
        };
        fill_shooting_from_source(&mut out, &src);
        assert_eq!(out.color_space.as_deref(), Some("Display P3"));
        assert_eq!(out.camera.as_deref(), Some("Canon EOS R5"));
        assert_eq!(out.lens.as_deref(), Some("RF24-70mm F2.8 L IS USM"));
        assert_eq!(out.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(out.shutter.as_deref(), Some("1/250 s"));
        assert_eq!(out.iso.as_deref(), Some("ISO 400"));
        assert_eq!(out.focal_length.as_deref(), Some("35 mm"));
        assert_eq!(out.taken_at.as_deref(), Some("2026-12-20 10:30:00"));
        assert!(out.has_shooting_info());

        // Rows WIC already provided are never overwritten.
        let mut partial = ImageExif {
            camera: Some("WIC Camera".into()),
            iso: Some("ISO 64".into()),
            ..Default::default()
        };
        fill_shooting_from_source(&mut partial, &src);
        assert_eq!(partial.camera.as_deref(), Some("WIC Camera"));
        assert_eq!(partial.iso.as_deref(), Some("ISO 64"));
        assert_eq!(partial.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(partial.lens.as_deref(), Some("RF24-70mm F2.8 L IS USM"));

        // An empty SourceExif fills nothing.
        let mut empty = ImageExif::default();
        fill_shooting_from_source(&mut empty, &SourceExif::default());
        assert_eq!(empty, ImageExif::default());
    }

    /// P2-3: the TIFF-format EXIF block (PNG `eXIf` / WebP `EXIF` payload) round-trips every
    /// tag verbatim and ALWAYS resets Orientation to 1, even when the source said 6 (pixels
    /// were already rotated upright at decode time).
    #[test]
    fn source_exif_tiff_block_roundtrips_and_forces_orientation_one() {
        let src = SourceExif {
            make: Some("Canon".into()),
            model: Some("Canon EOS R5".into()),
            datetime: Some("2026:12:20 10:30:00".into()),
            orientation: Some(6),
            exposure_time: Some((1, 250)),
            f_number: Some((28, 10)),
            exposure_program: Some(2),
            iso: Some(400),
            exif_version: Some("0232".into()),
            datetime_original: Some("2026:12:20 10:30:00".into()),
            datetime_digitized: Some("2026:12:20 10:30:01".into()),
            metering_mode: Some(5),
            flash: Some(16),
            focal_length: Some((35, 1)),
            white_balance: Some(0),
            focal_length_35mm: Some(35),
            lens_model: Some("RF24-70mm F2.8 L IS USM".into()),
        };
        assert!(!src.is_empty());
        let block = src.to_tiff_block();
        assert_eq!(&block[0..2], b"II");
        assert_eq!(&block[2..4], &[42, 0]);

        let back = SourceExif::from_tiff_block(&block);
        assert_eq!(back.make, src.make);
        assert_eq!(back.model, src.model);
        assert_eq!(back.datetime, src.datetime);
        assert_eq!(back.exposure_time, src.exposure_time);
        assert_eq!(back.f_number, src.f_number);
        assert_eq!(back.exposure_program, src.exposure_program);
        assert_eq!(back.iso, src.iso);
        assert_eq!(back.exif_version, src.exif_version);
        assert_eq!(back.datetime_original, src.datetime_original);
        assert_eq!(back.datetime_digitized, src.datetime_digitized);
        assert_eq!(back.metering_mode, src.metering_mode);
        assert_eq!(back.flash, src.flash);
        assert_eq!(back.focal_length, src.focal_length);
        assert_eq!(back.white_balance, src.white_balance);
        assert_eq!(back.focal_length_35mm, src.focal_length_35mm);
        assert_eq!(back.lens_model, src.lens_model);
        // The source said 6; the written block must say 1.
        assert_eq!(src.orientation, Some(6));
        assert_eq!(back.orientation, Some(1));

        // Garbage or truncated blocks never panic and yield the empty default.
        assert!(SourceExif::from_tiff_block(&[]).is_empty());
        assert!(SourceExif::from_tiff_block(b"nope").is_empty());
        assert!(SourceExif::from_tiff_block(b"II*\0\xff\xff\xff\xff").is_empty());
        let mut cut = block.clone();
        cut.truncate(block.len() - 5);
        let _ = SourceExif::from_tiff_block(&cut);
    }

    #[test]
    fn source_exif_of_missing_or_plain_file_is_empty() {
        let missing = std::env::temp_dir().join("glassview-source-exif-missing.jpg");
        let _ = std::fs::remove_file(&missing);
        assert!(SourceExif::read(&missing).is_empty());
        assert_eq!(SourceExif::read_orientation(&missing), None);
    }
}

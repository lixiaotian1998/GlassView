//! P3-3: native printing — Win32 `PrintDlgW` common dialog + GDI device-context output.
//!
//! `Ctrl+P` / context-menu 打印 renders the current document composite (crop, rotation,
//! annotations — `export::composite_document`) and sends it straight to the printer DC the
//! system print dialog hands back: no temporary file, no extra crate. The picture is
//! scaled uniformly to fit the printer's printable area and centred on the page (never
//! stretched). Cancelling the dialog returns `Ok(PrintOutcome::Cancelled)` silently.
//!
//! The layout maths (`printable_area`, `fit_to_printable`), the premultiplied-BGRA →
//! opaque-BGRX paper flattening (`flatten_pbgra_to_bgrx`) and the actual GDI blit
//! (`blit_frame_to_dc`, exercised in tests against a memory DC + DIB section) are split
//! out so every piece is unit tested without a printer.

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GlobalFree, HWND};
use windows::Win32::Graphics::Gdi::{
    GetDeviceCaps, SetBrushOrgEx, SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HALFTONE, HDC, HORZRES, SRCCOPY, VERTRES,
};
use windows::Win32::Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, PrintDlgW, PD_HIDEPRINTTOFILE, PD_NOPAGENUMS, PD_NOSELECTION,
    PD_NOWARNING, PD_RETURNDC, PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW,
};

use crate::decode::DecodedFrame;

/// A rectangle in printer device pixels (kept in f64 for exact proportional maths; rounded
/// once, right before the GDI call).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl PrintRect {
    /// Integer `(x, y, w, h)` destination rectangle for `StretchDIBits`. A zero-size rect
    /// stays zero-sized (the caller refuses to print it).
    pub fn to_i32(self) -> (i32, i32, i32, i32) {
        (
            self.x.round() as i32,
            self.y.round() as i32,
            self.w.round().max(0.0) as i32,
            self.h.round().max(0.0) as i32,
        )
    }
}

/// What happened when the print dialog was shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrintOutcome {
    /// The job was handed to the print spooler (StartDoc … EndDoc all succeeded).
    Printed,
    /// The user closed / cancelled the dialog: nothing was printed and nothing is announced.
    Cancelled,
}

/// The printable area of a page in GDI device pixels from `GetDeviceCaps(HORZRES/VERTRES)`.
///
/// P3-4 fix: the device origin `(0, 0)` of a printer DC *is* the top-left corner of the
/// printable area, so the printable rectangle is `[0, HORZRES) × [0, VERTRES)`.
/// `PHYSICALOFFSETX/Y` is only the hardware margin between that origin and the physical
/// paper edge — adding it to the DC drawing origin shifted the picture right/down and made
/// `offset + size > HORZRES`, clipping the right/bottom edge on every printer that reports
/// a real unprintable margin. Negative driver values clamp to zero so a broken driver can
/// never yield a negative rect.
pub fn printable_area(horz_res: i32, vert_res: i32) -> PrintRect {
    PrintRect {
        x: 0.0,
        y: 0.0,
        w: horz_res.max(0) as f64,
        h: vert_res.max(0) as f64,
    }
}

/// True when `dest` (device pixels: x, y, w, h) lies completely inside the printer DC's
/// printable rectangle `[0, horz_res) × [0, vert_res)` — the boundary invariant a print
/// destination must always satisfy so nothing is hardware-clipped.
pub fn dest_within_printable(dest: (i32, i32, i32, i32), horz_res: i32, vert_res: i32) -> bool {
    let (x, y, w, h) = dest;
    w > 0 && h > 0 && x >= 0 && y >= 0 && x + w <= horz_res && y + h <= vert_res
}

/// Aspect-preserving, centred fit of an `img_w × img_h` picture inside `area`: one scale
/// factor for both axes (never stretches), the result centred inside the printable area.
/// Degenerate inputs (zero image or zero area) yield a zero-sized rect.
pub fn fit_to_printable(img_w: u32, img_h: u32, area: PrintRect) -> PrintRect {
    if img_w == 0 || img_h == 0 || area.w <= 0.0 || area.h <= 0.0 {
        return PrintRect {
            x: area.x,
            y: area.y,
            w: 0.0,
            h: 0.0,
        };
    }
    let iw = img_w as f64;
    let ih = img_h as f64;
    let scale = (area.w / iw).min(area.h / ih);
    let w = iw * scale;
    let h = ih * scale;
    PrintRect {
        x: area.x + (area.w - w) * 0.5,
        y: area.y + (area.h - h) * 0.5,
        w,
        h,
    }
}

/// Flattens premultiplied BGRA pixels onto white paper → opaque BGRX (top-down DIB layout
/// for `StretchDIBits`, alpha byte 255). Transparent pixels print as paper white instead of
/// an undefined colour, partially transparent ones are blended over white exactly.
pub fn flatten_pbgra_to_bgrx(pbgra: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFFu8; pbgra.len()];
    for (src, dst) in pbgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<4>().0.iter_mut())
    {
        let inv = 255 - src[3];
        // Premultiplied colour is ≤ alpha, so colour + (255 - alpha) ≤ 255: no overflow.
        dst[0] = src[0].saturating_add(inv);
        dst[1] = src[1].saturating_add(inv);
        dst[2] = src[2].saturating_add(inv);
        dst[3] = 255;
    }
    out
}

/// Blits `frame` (flattened onto white as a top-down 32-bpp DIB) into `dest` on `hdc` with
/// HALFTONE stretching. Used for the printer DC and, in tests, for a memory DC.
pub fn blit_frame_to_dc(
    hdc: HDC,
    frame: &DecodedFrame,
    dest: (i32, i32, i32, i32),
) -> Result<(), String> {
    let (dx, dy, dw, dh) = dest;
    if frame.width == 0 || frame.height == 0 || dw <= 0 || dh <= 0 {
        return Err("无效的打印目标区域".to_string());
    }
    let expected = frame.width as usize * frame.height as usize * 4;
    if frame.pixels_pbgra.len() != expected {
        return Err("图像像素数据不完整".to_string());
    }
    let dib = flatten_pbgra_to_bgrx(&frame.pixels_pbgra);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: frame.width as i32,
            // Negative height: top-down DIB (row 0 of the buffer is the top row).
            biHeight: -(frame.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: expected as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        SetStretchBltMode(hdc, HALFTONE);
        let _ = SetBrushOrgEx(hdc, 0, 0, None);
        let copied = StretchDIBits(
            hdc,
            dx,
            dy,
            dw,
            dh,
            0,
            0,
            frame.width as i32,
            frame.height as i32,
            Some(dib.as_ptr() as *const c_void),
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        if copied == 0 {
            return Err("StretchDIBits 失败".to_string());
        }
    }
    Ok(())
}

/// Draws one page on an already-opened printer DC: reads the printable area, fits the
/// picture proportionally, then brackets the blit in StartDoc / StartPage / EndPage /
/// EndDoc (AbortDoc on failure so a half-written job never reaches the spooler).
pub fn print_on_dc(hdc: HDC, frame: &DecodedFrame, doc_name: &str) -> Result<(), String> {
    unsafe {
        // P3-4 fix: the printable rectangle starts at the DC origin (0, 0) — never add
        // PHYSICALOFFSETX/Y here (see `printable_area`).
        let horz_res = GetDeviceCaps(hdc, HORZRES);
        let vert_res = GetDeviceCaps(hdc, VERTRES);
        let area = printable_area(horz_res, vert_res);
        let mut dest = fit_to_printable(frame.width, frame.height, area).to_i32();
        // Rounding guard: keep the rounded destination strictly inside the printable rect.
        if dest.0 >= 0 && dest.0 + dest.2 > horz_res {
            dest.2 = (horz_res - dest.0).max(0);
        }
        if dest.1 >= 0 && dest.1 + dest.3 > vert_res {
            dest.3 = (vert_res - dest.1).max(0);
        }
        if dest.2 <= 0 || dest.3 <= 0 {
            return Err("打印机可打印区域无效".to_string());
        }
        if !dest_within_printable(dest, horz_res, vert_res) {
            return Err("打印区域超出可打印范围".to_string());
        }
        let title: Vec<u16> = doc_name.encode_utf16().chain(std::iter::once(0)).collect();
        let doc_info = DOCINFOW {
            cbSize: std::mem::size_of::<DOCINFOW>() as i32,
            lpszDocName: PCWSTR(title.as_ptr()),
            ..Default::default()
        };
        if StartDocW(hdc, &doc_info) <= 0 {
            return Err("无法开始打印任务".to_string());
        }
        let page = (|| -> Result<(), String> {
            if StartPage(hdc) <= 0 {
                return Err("StartPage 失败".to_string());
            }
            let blit = blit_frame_to_dc(hdc, frame, dest);
            if blit.is_err() {
                let _ = EndPage(hdc);
                return blit;
            }
            if EndPage(hdc) <= 0 {
                return Err("EndPage 失败".to_string());
            }
            Ok(())
        })();
        match page {
            Ok(()) => {
                if EndDoc(hdc) <= 0 {
                    return Err("EndDoc 失败".to_string());
                }
                Ok(())
            }
            Err(err) => {
                let _ = AbortDoc(hdc);
                Err(err)
            }
        }
    }
}

fn free_print_dialog_handles(pd: &PRINTDLGW) {
    unsafe {
        for h in [pd.hDevMode, pd.hDevNames] {
            if !h.is_invalid() {
                let _ = GlobalFree(h);
            }
        }
    }
}

/// Shows the native Windows print dialog (`PrintDlgW`) and prints `frame` on the device
/// context it returns. Cancelling the dialog is not an error: `Ok(Cancelled)` and the
/// caller stays silent. The dialog's `hDevMode` / `hDevNames` globals and the DC are
/// released on every path.
pub fn print_frame(
    hwnd: HWND,
    frame: &DecodedFrame,
    doc_name: &str,
) -> Result<PrintOutcome, String> {
    if frame.width == 0 || frame.height == 0 {
        return Err("图像尺寸无效".to_string());
    }
    unsafe {
        let mut pd = PRINTDLGW {
            lStructSize: std::mem::size_of::<PRINTDLGW>() as u32,
            hwndOwner: hwnd,
            // One picture, one page: no page-range controls, no "print to file" box; the
            // printer driver handles the copy count from the dialog's DEVMODE.
            Flags: PD_RETURNDC
                | PD_NOSELECTION
                | PD_NOPAGENUMS
                | PD_HIDEPRINTTOFILE
                | PD_NOWARNING
                | PD_USEDEVMODECOPIESANDCOLLATE,
            ..Default::default()
        };
        if !PrintDlgW(&mut pd).as_bool() {
            let err = CommDlgExtendedError();
            free_print_dialog_handles(&pd);
            return if err.0 == 0 {
                // No extended error: the user simply cancelled the dialog.
                Ok(PrintOutcome::Cancelled)
            } else {
                Err(format!("打印对话框失败 (0x{:08X})", err.0))
            };
        }
        let hdc = pd.hDC;
        if hdc.is_invalid() {
            free_print_dialog_handles(&pd);
            return Err("未获取到打印机设备上下文".to_string());
        }
        let result = print_on_dc(hdc, frame, doc_name);
        let _ = windows::Win32::Graphics::Gdi::DeleteDC(hdc);
        free_print_dialog_handles(&pd);
        result.map(|()| PrintOutcome::Printed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC as GdiDeleteDC, DeleteObject, SelectObject,
    };

    fn frame_solid(w: u32, h: u32, b: u8, g: u8, r: u8, a: u8) -> DecodedFrame {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            px.extend_from_slice(&[b, g, r, a]);
        }
        DecodedFrame {
            width: w,
            height: h,
            pixels_pbgra: px,
            delay_ms: 0,
        }
    }

    /// P3-4 fix: the printable rectangle starts at the printer DC origin (0, 0) and spans
    /// HORZRES × VERTRES — PHYSICALOFFSETX/Y is the hardware margin against the physical
    /// paper edge and is NOT part of the DC drawing coordinates.
    #[test]
    fn printable_area_starts_at_the_dc_origin_and_clamps_broken_drivers() {
        // Typical 300-dpi A4 printable area: [0, 2480) × [0, 3508).
        let area = printable_area(2480, 3508);
        assert_eq!(
            area,
            PrintRect {
                x: 0.0,
                y: 0.0,
                w: 2480.0,
                h: 3508.0
            }
        );
        assert_eq!(
            printable_area(5100, 6600),
            PrintRect {
                x: 0.0,
                y: 0.0,
                w: 5100.0,
                h: 6600.0
            }
        );
        // Garbage from a broken driver is clamped to zero, never negative.
        assert_eq!(
            printable_area(-1, 0),
            PrintRect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0
            }
        );
        // A page-sized picture fills the whole printable rect exactly: origin stays (0, 0)
        // and the far edge lands on HORZRES/VERTRES (never offset + HORZRES).
        let dest = fit_to_printable(2480, 3508, area).to_i32();
        assert_eq!(dest, (0, 0, 2480, 3508));
        assert!(dest_within_printable(dest, 2480, 3508));
    }

    /// P3-4 fix: boundary invariant — whatever the picture size, the fitted destination
    /// stays strictly inside the printer DC's printable rect [0, HORZRES) × [0, VERTRES).
    /// Regression lock for the old PHYSICALOFFSETX/Y origin bug: a laser printer reporting
    /// a 100/120 px hardware margin used to place the picture at (100, 120) with a full
    /// 2480×3508 size → x+w = 2580 > 2480 → right/bottom edge hardware-clipped.
    #[test]
    fn fitted_destination_never_leaves_the_printable_rectangle() {
        // (HORZRES, VERTRES, PHYSICALOFFSETX, PHYSICALOFFSETY) — offsets are informational.
        let drivers = [
            (2480, 3508, 100, 120),
            (5100, 6600, 0, 0),
            (2400, 3300, 60, 80),
            (7016, 4960, 141, 141),
        ];
        let pictures = [
            (1u32, 1u32),
            (4000, 3000),
            (3000, 4000),
            (1920, 1080),
            (1080, 1920),
            (100, 7000),
            (2480, 3508),
            (7016, 4960),
        ];
        for (h, v, _ox, _oy) in drivers {
            let area = printable_area(h, v);
            assert_eq!(
                (area.x, area.y),
                (0.0, 0.0),
                "DC origin is the printable corner"
            );
            for (iw, ih) in pictures {
                let dest = fit_to_printable(iw, ih, area).to_i32();
                assert!(
                    dest_within_printable(dest, h, v),
                    "{iw}x{ih} on {h}x{v}: dest={dest:?}"
                );
                assert!(
                    dest.0 >= 0 && dest.1 >= 0,
                    "{iw}x{ih}: negative origin {dest:?}"
                );
                assert!(
                    dest.0 + dest.2 <= h && dest.1 + dest.3 <= v,
                    "{iw}x{ih}: {dest:?} exceeds {h}x{v}"
                );
            }
            // The old bug formula (offset + HORZRES) violates the invariant.
            assert!(!dest_within_printable((100, 120, h, v), h, v));
        }
        // A zero-size or negative destination is never "within" the printable rect.
        assert!(!dest_within_printable((0, 0, 0, 10), 100, 100));
        assert!(!dest_within_printable((-1, 0, 10, 10), 100, 100));
        assert!(!dest_within_printable((0, 0, 101, 10), 100, 100));
    }

    #[test]
    fn fit_to_printable_scales_uniformly_and_centres_on_the_page() {
        let area = printable_area(2480, 3508);
        // Landscape 4000x3000 on a portrait page: width-limited, centred vertically.
        let fit = fit_to_printable(4000, 3000, area);
        assert!((fit.w - 2480.0).abs() < 1e-6);
        assert!((fit.h - 1860.0).abs() < 1e-6);
        assert!((fit.x - 0.0).abs() < 1e-6);
        assert!((fit.y - ((3508.0 - 1860.0) / 2.0)).abs() < 1e-6);
        // Aspect ratio is preserved exactly (no stretch).
        assert!(((fit.w / fit.h) - (4000.0 / 3000.0)).abs() < 1e-9);
        // Portrait 600x2000 on the same page: height-limited, centred horizontally.
        let tall = fit_to_printable(600, 2000, area);
        assert!((tall.h - 3508.0).abs() < 1e-6);
        assert!((tall.w - 1052.4).abs() < 1e-6);
        assert!((tall.x - ((2480.0 - 1052.4) / 2.0)).abs() < 1e-6);
        assert!(((tall.w / tall.h) - 0.3).abs() < 1e-9);
        // A picture with the page's exact aspect fills the printable area completely.
        let same = fit_to_printable(2480, 3508, area);
        assert_eq!(same, area);
        // Square picture in a landscape area: height-limited, centred horizontally.
        let sq = fit_to_printable(500, 500, printable_area(5100, 3300));
        assert_eq!(
            sq,
            PrintRect {
                x: (5100.0 - 3300.0) / 2.0,
                y: 0.0,
                w: 3300.0,
                h: 3300.0
            }
        );
        // Sweep: the fitted rect always sits inside the area, keeps the aspect and fills
        // one dimension completely.
        for (iw, ih) in [
            (1u32, 1u32),
            (4000, 3000),
            (3000, 4000),
            (1920, 1080),
            (1080, 1920),
            (100, 7000),
        ] {
            let a = printable_area(2400, 3300);
            let f = fit_to_printable(iw, ih, a);
            assert!(f.x >= a.x - 1e-6 && f.y >= a.y - 1e-6);
            assert!(f.x + f.w <= a.x + a.w + 1e-6 && f.y + f.h <= a.y + a.h + 1e-6);
            let want = iw as f64 / ih as f64;
            assert!(((f.w / f.h) - want).abs() / want < 1e-9, "{iw}x{ih}");
            let fills_w = (f.w - a.w).abs() < 1e-6;
            let fills_h = (f.h - a.h).abs() < 1e-6;
            assert!(
                fills_w || fills_h,
                "{iw}x{ih} should touch two opposite margins"
            );
        }
        // Degenerate inputs give an empty rect instead of NaN / negative sizes.
        assert_eq!(fit_to_printable(0, 100, area).w, 0.0);
        assert_eq!(fit_to_printable(100, 100, printable_area(0, 0)).h, 0.0);
    }

    #[test]
    fn to_i32_rounds_the_layout_to_device_pixels() {
        let r = PrintRect {
            x: 100.4,
            y: 99.6,
            w: 2480.4,
            h: 1860.5,
        };
        assert_eq!(r.to_i32(), (100, 100, 2480, 1861));
        let zero = PrintRect {
            x: 0.0,
            y: 0.0,
            w: 0.2,
            h: 0.2,
        };
        assert_eq!(zero.to_i32(), (0, 0, 0, 0));
    }

    #[test]
    fn flatten_pbgra_to_bgrx_blends_transparency_onto_white_paper() {
        // Opaque red stays red; alpha byte becomes 255.
        let opaque = flatten_pbgra_to_bgrx(&[0, 0, 255, 255]);
        assert_eq!(opaque, vec![0, 0, 255, 255]);
        // Fully transparent → white paper.
        let clear = flatten_pbgra_to_bgrx(&[0, 0, 0, 0]);
        assert_eq!(clear, vec![255, 255, 255, 255]);
        // Half-transparent premultiplied red (128, 0, 0, 128) → 128 + 127 = 255 red over white.
        let half = flatten_pbgra_to_bgrx(&[0, 0, 128, 128]);
        assert_eq!(half, vec![127, 127, 255, 255]);
        // Premultiplied blue at 25% (B=64, A=64): 64 + 191 = 255 blue, G/R = 191.
        let quarter = flatten_pbgra_to_bgrx(&[64, 0, 0, 64]);
        assert_eq!(quarter, vec![255, 191, 191, 255]);
        // Mixed buffer: two pixels, one opaque green, one fully transparent.
        let mixed = flatten_pbgra_to_bgrx(&[0, 255, 0, 255, 0, 0, 0, 0]);
        assert_eq!(mixed, vec![0, 255, 0, 255, 255, 255, 255, 255]);
        // Sweep: every output pixel is opaque and never exceeds 255 for valid premultiplied input.
        let src: Vec<u8> = (0..=255u8).flat_map(|a| [a / 3, a / 2, a, a]).collect();
        let out = flatten_pbgra_to_bgrx(&src);
        assert_eq!(out.len(), src.len());
        for px in out.as_chunks::<4>().0 {
            assert_eq!(px[3], 255);
        }
    }

    /// GDI end-to-end (no printer needed): a 400x300 memory DC + DIB section receives a
    /// 100x50 solid-red frame through `blit_frame_to_dc` with the fit computed from
    /// `printable_area(400, 300, 0, 0)` — the red block must land exactly in the centred
    /// 400x200 band (rows 50..249) and the rest must stay paper white. This is the very
    /// StretchDIBits call the printer DC gets.
    #[test]
    fn blit_frame_to_dc_draws_the_fitted_picture_into_a_memory_dc() {
        unsafe {
            let page_w = 400i32;
            let page_h = 300i32;
            let hdc = CreateCompatibleDC(None);
            assert!(!hdc.is_invalid(), "CreateCompatibleDC failed");
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: page_w,
                    biHeight: -page_h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0)
                .expect("CreateDIBSection failed");
            let old = SelectObject(hdc, hbmp);
            // Paper: fill the whole page white (BGRX 255,255,255,255).
            let page =
                std::slice::from_raw_parts_mut(bits as *mut u8, (page_w * page_h * 4) as usize);
            page.fill(0xFF);

            let frame = frame_solid(100, 50, 0, 0, 255, 255); // opaque red
            let area = printable_area(page_w, page_h);
            let dest = fit_to_printable(frame.width, frame.height, area).to_i32();
            // 100x50 in 400x300 → scale 4 → 400x200 centred: (0, 50, 400, 200).
            assert_eq!(dest, (0, 50, 400, 200));
            blit_frame_to_dc(hdc, &frame, dest).expect("blit_frame_to_dc failed");

            // StretchDIBits with a 32-bpp BI_RGB DIB writes B, G, R and leaves the 4th byte
            // untouched by GDI — only the colour channels are compared.
            let px = |x: i32, y: i32| -> [u8; 3] {
                let i = ((y * page_w + x) * 4) as usize;
                [page[i], page[i + 1], page[i + 2]]
            };
            // Inside the red band (first row 50, last row 249) → opaque red.
            assert_eq!(px(0, 50), [0, 0, 255], "top-left of the fitted rect");
            assert_eq!(px(200, 150), [0, 0, 255], "centre");
            assert_eq!(px(399, 249), [0, 0, 255], "bottom-right of the fitted rect");
            // Just outside → untouched paper white (the picture was centred, not stretched).
            assert_eq!(px(200, 49), [255, 255, 255], "row above the fitted rect");
            assert_eq!(px(200, 250), [255, 255, 255], "row below the fitted rect");

            let _ = SelectObject(hdc, old);
            let _ = DeleteObject(hbmp);
            let _ = GdiDeleteDC(hdc);
        }
    }

    /// GDI: a transparent frame prints as white paper (flattened), and the fitted picture
    /// is centred inside the printable rectangle [0, HORZRES) × [0, VERTRES) whose origin
    /// is the DC origin (P3-4 fix — no hardware-margin offset is ever added).
    #[test]
    fn blit_frame_to_dc_prints_transparency_as_paper_white_inside_the_printable_area() {
        unsafe {
            let page_w = 400i32;
            let page_h = 300i32;
            let hdc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: page_w,
                    biHeight: -page_h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0)
                .expect("CreateDIBSection failed");
            let old = SelectObject(hdc, hbmp);
            let page =
                std::slice::from_raw_parts_mut(bits as *mut u8, (page_w * page_h * 4) as usize);
            page.fill(0x00); // black background: anything not drawn stays black
            let px = |x: i32, y: i32| -> [u8; 3] {
                let i = ((y * page_w + x) * 4) as usize;
                let p = bits as *const u8;
                [*p.add(i), *p.add(i + 1), *p.add(i + 2)]
            };

            // Fully transparent frame → prints as opaque white paper in its band.
            let clear = frame_solid(100, 50, 0, 0, 0, 0);
            blit_frame_to_dc(hdc, &clear, (0, 0, 400, 300)).unwrap();
            assert_eq!(px(200, 150), [255, 255, 255], "transparent prints white");

            // Printable rectangle = the whole 300x200 DC: the fitted square is centred on
            // the DC origin — no PHYSICALOFFSETX/Y offset is added to the drawing origin.
            let area = printable_area(300, 200);
            assert_eq!(
                area,
                PrintRect {
                    x: 0.0,
                    y: 0.0,
                    w: 300.0,
                    h: 200.0
                }
            );
            let frame = frame_solid(10, 10, 255, 0, 0, 255); // opaque blue
            let dest = fit_to_printable(frame.width, frame.height, area).to_i32();
            // 10x10 square → 200x200 (height-limited) centred in the 300-wide printable area:
            // x = (300 - 200) / 2 = 50, y = 0 — never pushed right/down by a hardware margin.
            assert_eq!(dest, (50, 0, 200, 200));
            assert!(dest_within_printable(dest, 300, 200));
            page.fill(0x00);
            blit_frame_to_dc(hdc, &frame, dest).unwrap();
            assert_eq!(
                px(49, 100),
                [0, 0, 0],
                "left of the fitted square untouched"
            );
            assert_eq!(
                px(50, 0),
                [255, 0, 0],
                "fitted square top-left at the DC origin row"
            );
            assert_eq!(px(249, 199), [255, 0, 0], "fitted square bottom-right");
            assert_eq!(
                px(250, 100),
                [0, 0, 0],
                "right of the fitted square untouched"
            );
            assert_eq!(px(0, 100), [0, 0, 0], "DC origin column untouched");

            let _ = SelectObject(hdc, old);
            let _ = DeleteObject(hbmp);
            let _ = GdiDeleteDC(hdc);
        }
    }
}

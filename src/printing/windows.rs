//! Native confirmation and GDI spooling on the dedicated print thread.
use super::{Job, Source};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, ERROR_PRINT_CANCELLED, GetLastError, GlobalFree, HWND},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HDC,
            HORZRES, LOGPIXELSX, LOGPIXELSY, SP_APPABORT, SP_USERABORT, SRCCOPY, StretchDIBits,
            VERTRES,
        },
        Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::Controls::Dialogs::{
            CommDlgExtendedError, PD_COLLATE, PD_HIDEPRINTTOFILE, PD_NOPAGENUMS, PD_NOSELECTION,
            PD_RETURNDC, PD_USEDEVMODECOPIESANDCOLLATE, PDERR_NODEFAULTPRN, PDERR_NODEVICES,
            PDERR_PRINTERNOTFOUND, PRINTDLGW, PrintDlgW,
        },
    },
    core::PCWSTR,
};

const FAILED: &str = "print.failed";
const CANCELLED: &str = "print.cancelled";
const DIALOG: &str = "print.dialog_error";
const BAND_PIXELS: u32 = 4 * 1024 * 1024;

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Printer {
    dialog: PRINTDLGW,
    started: bool,
}

impl Drop for Printer {
    fn drop(&mut self) {
        // PrintDlgW transfers ownership of both global allocations and the DC.
        unsafe {
            let dc = self.dialog.hDC;
            if self.started {
                AbortDoc(dc);
            }
            if !dc.is_invalid() {
                let _ = DeleteDC(dc);
            }
            for mem in [self.dialog.hDevMode, self.dialog.hDevNames] {
                if !mem.is_invalid() {
                    let _ = GlobalFree(Some(mem));
                }
            }
        }
    }
}

impl Printer {
    fn choose(job: &Job) -> Result<Self, &'static str> {
        // With no initial DEVMODE, nCopies seeds the edit control. The driver
        // owns the final copy count and collation, including duplex jobs.
        let mut printer = Self {
            dialog: PRINTDLGW {
                lStructSize: size_of::<PRINTDLGW>() as u32,
                hwndOwner: HWND(job.owner as _),
                Flags: PD_RETURNDC
                    | PD_USEDEVMODECOPIESANDCOLLATE
                    | PD_COLLATE
                    | PD_NOSELECTION
                    | PD_NOPAGENUMS
                    | PD_HIDEPRINTTOFILE,
                nCopies: job.copies,
                nMinPage: 1,
                nMaxPage: job.pages.len().min(u16::MAX as usize) as u16,
                ..Default::default()
            },
            started: false,
        };
        if !unsafe { PrintDlgW(&mut printer.dialog) }.as_bool() {
            return Err(match unsafe { CommDlgExtendedError() } {
                PDERR_NODEVICES | PDERR_NODEFAULTPRN | PDERR_PRINTERNOTFOUND => "print.no_printer",
                e if e.0 == 0 => CANCELLED,
                _ => DIALOG,
            });
        }
        if printer.dialog.hDC.is_invalid() {
            return Err(DIALOG);
        }
        Ok(printer)
    }
}

struct Paper {
    // Printer pixels measured from the printable origin, excluding hard margins.
    width: i32,
    height: i32,
    dpi_x: i32,
    dpi_y: i32,
}

#[derive(Debug, PartialEq)]
struct Layout {
    full: (u32, u32),
    crop: (u32, u32, u32, u32),
    dest: (i32, i32, i32, i32),
    rotation: u8,
}

impl Paper {
    fn layout(
        &self,
        size: (f32, f32),
        fit: bool,
        auto_rotate: bool,
        max_dpi: u32,
    ) -> Result<Layout, &'static str> {
        if [self.width, self.height, self.dpi_x, self.dpi_y]
            .iter()
            .any(|&v| v <= 0)
            || max_dpi == 0
            || ![size.0, size.1].iter().all(|v| v.is_finite() && *v > 0.)
        {
            return Err(FAILED);
        }
        // Compare physical dimensions: some printers have unequal X and Y dpi.
        let (mut w, mut h) = (size.0 as f64 / 72., size.1 as f64 / 72.);
        let scale = |w: f64, h: f64| {
            let x = self.width as f64 / self.dpi_x as f64;
            let y = self.height as f64 / self.dpi_y as f64;
            (x / w).min(y / h)
        };
        let rotate = auto_rotate && scale(h, w) > scale(w, h);
        if rotate {
            std::mem::swap(&mut w, &mut h);
        }
        let factor = if fit { scale(w, h) } else { 1. };
        // Actual-size output can exceed the sheet. Rasterize only the visible
        // center and retain the original page coordinates for PDFium.
        let axis = |inches: f64, pixels: i32, dpi: i32| {
            let source_dpi = max_dpi.min(dpi as u32) as f64;
            let full = (inches * factor * source_dpi).round().max(1.);
            if full > (1 << 20) as f64 {
                return Err(FAILED);
            }
            let full = full as u32;
            let available = (pixels as f64 / dpi as f64 * source_dpi).round() as u32;
            let visible = full.min(available.max(1));
            let output = ((inches * factor * dpi as f64).round() as i32).clamp(1, pixels);
            Ok((
                full,
                (full - visible) / 2,
                visible,
                (pixels - output) / 2,
                output,
            ))
        };
        let (fw, x, sw, left, dw) = axis(w, self.width, self.dpi_x)?;
        let (fh, y, sh, top, dh) = axis(h, self.height, self.dpi_y)?;
        Ok(Layout {
            full: (fw, fh),
            crop: (x, y, sw, sh),
            dest: (left, top, dw, dh),
            rotation: u8::from(rotate),
        })
    }
}

impl Layout {
    fn draw(&self, dc: HDC, pages: &Source, page: usize) -> Result<(), &'static str> {
        let (x, y, width, height) = self.crop;
        let (left, top, dw, dh) = self.dest;
        // Map shared band edges once in page coordinates to avoid rounding gaps.
        let edge = |row: u32| top + (i64::from(row) * i64::from(dh) / i64::from(height)) as i32;
        let mut row = 0;
        while row < height {
            check(pages)?;
            let rows = (height - row).min(BAND_PIXELS / width);
            let region = (x, y + row, width, rows);
            let bgra = pages.raster(page, self.full, region, self.rotation)?;
            if bgra.len() != (width * rows * 4) as usize {
                return Err(FAILED);
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(rows as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            check(pages)?;
            // The negative DIB height selects top-down BGRA. Both source and
            // destination extents stay positive, so GDI does not mirror the page.
            status(unsafe {
                StretchDIBits(
                    dc,
                    left,
                    edge(row),
                    dw,
                    edge(row + rows) - edge(row),
                    0,
                    0,
                    width as i32,
                    rows as i32,
                    Some(bgra.as_ptr().cast()),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                )
            })?;
            row += rows;
        }
        Ok(())
    }
}

fn check(pages: &Source) -> Result<(), &'static str> {
    if pages.cancelled() {
        Err(CANCELLED)
    } else {
        Ok(())
    }
}

fn status(code: i32) -> Result<(), &'static str> {
    if code > 0 {
        Ok(())
    } else if matches!(code, SP_USERABORT | SP_APPABORT)
        || matches!(
            unsafe { GetLastError() },
            ERROR_CANCELLED | ERROR_PRINT_CANCELLED
        )
    {
        Err(CANCELLED)
    } else {
        Err(FAILED)
    }
}

pub(super) fn run(job: &Job, pages: &Source) -> Result<(), &'static str> {
    check(pages)?;
    if job.pages.is_empty() || job.copies == 0 {
        return Err(FAILED);
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .map_err(|_| DIALOG)?;
    let _apartment = Apartment;
    let mut printer = Printer::choose(job)?;
    check(pages)?;
    let dc = printer.dialog.hDC;
    let cap = |index| unsafe { GetDeviceCaps(Some(dc), index) };
    let paper = Paper {
        width: cap(HORZRES),
        height: cap(VERTRES),
        dpi_x: cap(LOGPIXELSX),
        dpi_y: cap(LOGPIXELSY),
    };
    let title: Vec<_> = job.title.encode_utf16().chain([0]).collect();
    let doc = DOCINFOW {
        cbSize: size_of::<DOCINFOW>() as i32,
        lpszDocName: PCWSTR(title.as_ptr()),
        // NULL output lets virtual printers prompt for a file name.
        ..Default::default()
    };
    for (i, &page) in job.pages.iter().enumerate() {
        check(pages)?;
        let layout = paper.layout(pages.size(page)?, job.fit, job.auto_rotate, pages.max_dpi())?;
        if !printer.started {
            check(pages)?;
            status(unsafe { StartDocW(dc, &doc) })?;
            printer.started = true;
        }
        check(pages)?;
        status(unsafe { StartPage(dc) })?;
        layout.draw(dc, pages, page)?;
        check(pages)?;
        status(unsafe { EndPage(dc) })?;
        pages.progress(i + 1, job.pages.len());
    }
    check(pages)?;
    status(unsafe { EndDoc(dc) })?;
    printer.started = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: Paper = Paper {
        width: 5100,
        height: 6600,
        dpi_x: 600,
        dpi_y: 600,
    };

    #[test]
    fn fit_turns_landscape_only_if_it_uses_more_paper() {
        let size = (792., 612.);
        let fit = LETTER.layout(size, true, true, 300).unwrap();
        assert_eq!(fit.rotation, 1);
        assert_eq!(fit.full, (2550, 3300));
        assert_eq!(fit.dest, (0, 0, 5100, 6600));
        let fixed = LETTER.layout(size, true, false, 150).unwrap();
        assert_eq!(fixed.rotation, 0);
        assert_eq!(fixed.full, (1275, 985));
        assert_eq!(fixed.dest, (0, 1329, 5100, 3941));
    }

    #[test]
    fn actual_size_centers_the_crop_and_honors_restricted_dpi() {
        let layout = LETTER.layout((720., 360.), false, false, 150).unwrap();
        assert_eq!(layout.full, (1500, 750));
        assert_eq!(layout.crop, (112, 0, 1275, 750));
        assert_eq!(layout.dest, (0, 1800, 5100, 3000));
    }

    #[test]
    fn orientation_uses_inches_not_pixels() {
        let paper = Paper {
            dpi_y: 300,
            height: 3300,
            ..LETTER
        };
        let layout = paper.layout((612., 792.), true, true, 300).unwrap();
        assert_eq!(layout.rotation, 0);
        assert_eq!(layout.dest, (0, 0, 5100, 3300));
        assert_eq!(layout.full, (2550, 3300));
    }

    #[test]
    fn rejects_invalid_sizes_before_spooling() {
        assert!(LETTER.layout((f32::NAN, 72.), true, true, 300).is_err());
        assert!(LETTER.layout((0., 72.), false, true, 300).is_err());
        let broken = Paper { dpi_y: 0, ..LETTER };
        assert!(broken.layout((72., 72.), true, true, 300).is_err());
    }
}

//! Hit-test on a context click. Only decode after the user chooses Copy image.
use super::*;
use crate::protocol::{ImageHit, MAX_IMAGE_PIXELS, Point};

const IMAGE: i32 = 3;
const FORM: i32 = 5;
const UNREADABLE: &str = "pdf.extract_image";

#[cfg(feature = "pro")]
impl Document<'_> {
    // A selectable folio or header does not rule out a scanned body. Walk
    // forms as well as top-level images, without decoding any bitmap here.
    pub(crate) fn has_scan(&self, index: usize) -> bool {
        self.page(index)
            .is_ok_and(|page| self.has_raster(page.0, 0, &mut 32_768))
    }

    fn has_raster(&self, parent: Handle, depth: u8, budget: &mut usize) -> bool {
        let api = self.api;
        // SAFETY: child objects are borrowed only while the page is open.
        unsafe {
            let count = if depth == 0 {
                (api.FPDFPage_CountObjects)(parent)
            } else {
                (api.FPDFFormObj_CountObjects)(parent)
            };
            for i in 0..count {
                if *budget == 0 {
                    return false;
                }
                *budget -= 1;
                let object = if depth == 0 {
                    (api.FPDFPage_GetObject)(parent, i)
                } else {
                    (api.FPDFFormObj_GetObject)(parent, i as c_ulong)
                };
                if object.is_null() {
                    continue;
                }
                match (api.FPDFPageObj_GetType)(object) {
                    IMAGE => {
                        let (mut w, mut h) = (0, 0);
                        if (api.FPDFImageObj_GetImagePixelSize)(object, &mut w, &mut h) != 0
                            && w.min(h) >= 12
                            && w.max(h) >= 96
                        {
                            return true;
                        }
                    }
                    FORM if depth < 16 && self.has_raster(object, depth + 1, budget) => {
                        return true;
                    }
                    _ => {}
                }
            }
        }
        false
    }
}

// Transform a point into the object's local coordinates. Image XObjects
// occupy a unit square even when rotated, mirrored or skewed by a form.
fn local_point([a, b, c, d, e, f]: [f32; 6], at: (f64, f64)) -> Option<(f64, f64)> {
    let [a, b, c, d, e, f] = [a, b, c, d, e, f].map(f64::from);
    let (x, y) = (at.0 - e, at.1 - f);
    let det = a * d - b * c;
    let (u, v) = ((d * x - c * y) / det, (a * y - b * x) / det);
    (u.is_finite() && v.is_finite()).then_some((u, v))
}

fn check_dimensions(width: u32, height: u32) -> Result<(), PdfError> {
    if width == 0 || height == 0 {
        return Err(UNREADABLE.into());
    }
    if width.saturating_mul(height) > MAX_IMAGE_PIXELS {
        return Err("pdf.image_limit".into());
    }
    Ok(())
}

impl Document<'_> {
    pub(crate) fn image_at(
        &self,
        index: usize,
        at: Point,
        copy: bool,
    ) -> Result<ImageHit, PdfError> {
        if copy {
            self.check_copy_permission()
                .map_err(|_| "pdf.no_copy_image")?;
        }
        let page = self.page(index)?;
        let at = self.page_point(page.0, at).ok_or(UNREADABLE)?;
        let mut remaining = 100_000;
        let Some(object) = self.image_object(page.0, at, 0, &mut remaining) else {
            return Ok(ImageHit::None);
        };
        if !copy {
            return Ok(ImageHit::Present);
        }
        let api = self.api;
        let (mut width, mut height) = (0, 0);
        if unsafe { (api.FPDFImageObj_GetImagePixelSize)(object, &mut width, &mut height) } == 0 {
            return Err(UNREADABLE.into());
        }
        check_dimensions(width, height)?;
        // Ask for the embedded pixels at their native size. A screenshot or
        // page rendering would include surrounding text and depend on zoom.
        let bitmap = Owned::new(
            unsafe { (api.FPDFImageObj_GetBitmap)(object) },
            api.FPDFBitmap_Destroy,
            UNREADABLE,
        )?;
        let (w, h, stride, format, data) = unsafe {
            (
                (api.FPDFBitmap_GetWidth)(bitmap.0),
                (api.FPDFBitmap_GetHeight)(bitmap.0),
                (api.FPDFBitmap_GetStride)(bitmap.0),
                (api.FPDFBitmap_GetFormat)(bitmap.0),
                (api.FPDFBitmap_GetBuffer)(bitmap.0),
            )
        };
        let channels = match format {
            1 => 1,     // Gray
            2 => 3,     // BGR
            3..=5 => 4, // BGRx, BGRA, premultiplied BGRA
            _ => return Err(UNREADABLE.into()),
        };
        if w != width as i32 || h != height as i32 || stride < w * channels || data.is_null() {
            return Err(UNREADABLE.into());
        }
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for row in (0..height as usize).rev() {
            // PDFium owns each row until bitmap drops. Never read padding.
            let line = unsafe {
                std::slice::from_raw_parts(
                    data.cast::<u8>().add(row * stride as usize),
                    (w * channels) as usize,
                )
            };
            for px in line.chunks_exact(channels as usize) {
                if channels == 1 {
                    pixels.extend_from_slice(&[px[0], px[0], px[0], 255]);
                } else {
                    pixels.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
        }
        Ok(ImageHit::Bitmap {
            width,
            height,
            pixels,
        })
    }

    fn image_object(
        &self,
        parent: Handle,
        at: (f64, f64),
        depth: u8,
        remaining: &mut usize,
    ) -> Option<Handle> {
        let api = self.api;
        // Objects are borrowed from the page. Reverse paint order gives
        // overlapping pictures precedence and the budget bounds nested forms.
        unsafe {
            let count = if depth == 0 {
                (api.FPDFPage_CountObjects)(parent)
            } else {
                (api.FPDFFormObj_CountObjects)(parent)
            };
            for index in (0..count).rev() {
                *remaining = remaining.checked_sub(1)?;
                let object = if depth == 0 {
                    (api.FPDFPage_GetObject)(parent, index)
                } else {
                    (api.FPDFFormObj_GetObject)(parent, index as c_ulong)
                };
                if object.is_null() {
                    continue;
                }
                let kind = (api.FPDFPageObj_GetType)(object);
                let mut matrix = [0.; 6];
                if !matches!(kind, IMAGE | FORM)
                    || (api.FPDFPageObj_GetMatrix)(object, &mut matrix) == 0
                {
                    continue;
                }
                let Some((x, y)) = local_point(matrix, at) else {
                    continue;
                };
                if kind == IMAGE && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
                    return Some(object);
                }
                if kind == FORM
                    && depth < 16
                    && let Some(image) = self.image_object(object, (x, y), depth + 1, remaining)
                {
                    return Some(image);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_hit_test_accounts_for_rotation_and_rejects_degenerate_transforms() {
        let matrix = [0., 20., -40., 0., 60., 30.];
        assert_eq!(local_point(matrix, (50., 40.)), Some((0.5, 0.25)));
        assert_eq!(local_point(matrix, (10., 40.)), Some((0.5, 1.25)));
        assert!(local_point([0.; 6], (0., 0.)).is_none());
        assert!(local_point(matrix, (f64::NAN, 0.)).is_none());
        assert!(check_dimensions(4000, 3000).is_ok());
        assert!(check_dimensions(u32::MAX, u32::MAX).is_err());
        assert!(check_dimensions(0, 20).is_err());
    }

    #[test]
    #[ignore = "Requires the platform PDFium library under runtime/"]
    fn nested_form_image_returns_original_pixels_only_on_copy() {
        use std::fmt::Write;
        let _exclusive = ENGINE_TEST.lock().unwrap();
        let stream = |attrs: &str, data: &str| {
            format!(
                "<< {attrs} /Length {} >>\nstream\n{data}\nendstream",
                data.len()
            )
        };
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            concat!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] ",
                "/Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>"
            )
            .to_owned(),
            stream("", "q 1 0 0 1 20 30 cm /F Do Q"),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 30 30] /Resources << /XObject << /I 6 0 R >> >>",
                "q 30 0 0 30 0 0 cm /I Do Q",
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /ASCIIHexDecode",
                "ff000000ff00>",
            ),
        ];
        let mut pdf = String::from("%PDF-1.5\n");
        let mut xref = String::from("xref\n0 7\n0000000000 65535 f \n");
        for (n, object) in objects.iter().enumerate() {
            writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", n + 1).unwrap();
        }
        let offset = pdf.len();
        writeln!(
            pdf,
            "{xref}trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF"
        )
        .unwrap();
        let path =
            std::env::temp_dir().join(format!("pdf-reader-image-{}.pdf", std::process::id()));
        std::fs::write(&path, pdf).unwrap();
        let engine = Engine::new().unwrap();
        let doc = engine.open(&path, None).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            doc.image_at(0, (0.1, 0.5), false).unwrap(),
            ImageHit::None
        ));
        let search = doc.find(0, "missing", Default::default()).unwrap();
        assert!(!search.has_text && search.groups.is_empty());
        let point = (0.35, 0.55);
        assert!(matches!(
            doc.image_at(0, point, false).unwrap(),
            ImageHit::Present
        ));
        let ImageHit::Bitmap {
            width,
            height,
            pixels,
        } = doc.image_at(0, point, true).unwrap()
        else {
            panic!("copy should return a bitmap");
        };
        assert_eq!((width, height), (1, 2));
        assert_eq!(pixels, [0, 255, 0, 255, 0, 0, 255, 255]);
    }
}

//! AppKit gives the viewport a flipped (top-left origin) CGContext for one
//! draw pass. Core Text and CGImage require a local, bottom-left origin.
use super::{Point, Rect, Tile};
use nsh_platform_macos::{
    objc2::rc::Retained,
    objc2_app_kit::{NSFont, NSFontWeightBold, NSFontWeightRegular, NSFontWeightSemibold},
};
use objc2_core_foundation::{
    CFBoolean, CFData, CFMutableAttributedString, CFRange, CFRetained, CFString, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{
    CGAffineTransformIdentity, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGContext,
    CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGPath, kCGColorSpaceSRGB,
};
use objc2_core_text::{
    CTFont, CTLine, CTLineTruncationType, kCTFontAttributeName,
    kCTForegroundColorFromContextAttributeName,
};
use std::{collections::HashMap, ptr};

pub type Dc = CGContext;
pub type Image = CFRetained<CGImage>;

fn rect((x, y, w, h): Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(x.into(), y.into()),
        CGSize::new(w.max(0.).into(), h.max(0.).into()),
    )
}

fn rgb(c: u32) -> [f64; 3] {
    [c >> 16, c >> 8, c].map(|v| f64::from(v & 255) / 255.)
}

#[derive(Default)]
pub struct TextFormats {
    fonts: HashMap<(u32, bool), CFRetained<CTFont>>,
    units: Vec<u16>,
}

impl TextFormats {
    fn font(&mut self, size: u32, bold: bool) -> &CTFont {
        self.fonts.entry((size, bold)).or_insert_with(|| {
            // SAFETY: AppKit exports these weights as immutable constants.
            let weight = unsafe {
                if bold {
                    NSFontWeightBold
                } else if size >= 18 {
                    NSFontWeightSemibold
                } else {
                    NSFontWeightRegular
                }
            };
            let font = NSFont::systemFontOfSize_weight(size.into(), weight);
            let raw = Retained::into_raw(font).cast::<CTFont>();
            // SAFETY: NSFont and CTFont are toll-free bridged. Transfer the
            // retained reference to Core Foundation without changing its count.
            unsafe { CFRetained::from_raw(ptr::NonNull::new(raw).expect("non-null NSFont")) }
        })
    }

    fn line(
        &mut self,
        s: &str,
        size: u32,
        emphasis: Option<(u32, u32)>,
    ) -> Option<CFRetained<CTLine>> {
        // Search offsets use UTF-16. Preserve even a leading U+FEFF as a
        // character rather than interpreting it as a file byte order mark.
        self.units.clear();
        self.units.extend(s.encode_utf16());
        let length = self.units.len() as isize;
        let whole = CFRange {
            location: 0,
            length,
        };
        let attrs = CFMutableAttributedString::new(None, 0)?;
        // SAFETY: CFString copies the live UTF-16 slice. Attribute ranges
        // are bounded by its length and keys receive a CTFont or CFBoolean.
        unsafe {
            let content = CFString::with_characters(None, self.units.as_ptr(), length)?;
            CFMutableAttributedString::replace_string(
                Some(&attrs),
                CFRange {
                    location: 0,
                    length: 0,
                },
                Some(&content),
            );
            CFMutableAttributedString::set_attribute(
                Some(&attrs),
                whole,
                Some(kCTForegroundColorFromContextAttributeName),
                Some(CFBoolean::new(true).as_ref()),
            );
            CFMutableAttributedString::set_attribute(
                Some(&attrs),
                whole,
                Some(kCTFontAttributeName),
                Some(self.font(size, false).as_ref()),
            );
            if let Some((start, len)) = emphasis
                && len > 0
                && (start as isize) < length
            {
                let range = CFRange {
                    location: start as isize,
                    length: (len as isize).min(length - start as isize),
                };
                CFMutableAttributedString::set_attribute(
                    Some(&attrs),
                    range,
                    Some(kCTFontAttributeName),
                    Some(self.font(size, true).as_ref()),
                );
            }
            Some(CTLine::with_attributed_string(&attrs))
        }
    }
}

pub struct Canvas<'a> {
    dc: &'a Dc,
    types: &'a mut TextFormats,
    pub dpi: f32,
}

impl<'a> Canvas<'a> {
    pub fn new(dc: &'a Dc, types: &'a mut TextFormats) -> Result<Self, ()> {
        let transform = Dc::ctm(Some(dc));
        let scale = transform.a.hypot(transform.b) as f32;
        if !scale.is_finite() || scale <= 0. {
            return Err(());
        }
        Ok(Self {
            dc,
            types,
            dpi: scale.clamp(0.5, 8.),
        })
    }

    fn ink(&self, c: u32, alpha: f32) {
        let [r, g, b] = rgb(c);
        Dc::set_rgb_fill_color(Some(self.dc), r, g, b, alpha.into());
    }

    pub fn fill(&self, r: Rect, c: u32) {
        self.tint(r, c, 1.);
    }

    pub fn tint(&self, r: Rect, c: u32, a: f32) {
        self.ink(c, a);
        Dc::fill_rect(Some(self.dc), rect(r));
    }

    pub fn round(&self, r: Rect, radius: f32, c: u32) {
        if r.2 <= 0. || r.3 <= 0. {
            return;
        }
        let radius = f64::from(radius.min(r.2.min(r.3) * 0.5));
        // SAFETY: null requests an untransformed path.
        let path = unsafe { CGPath::with_rounded_rect(rect(r), radius, radius, ptr::null()) };
        self.ink(c, 1.);
        let dc = Some(self.dc);
        Dc::begin_path(dc);
        Dc::add_path(dc, Some(&path));
        Dc::fill_path(dc);
    }

    pub fn chevron(&self, (x, y): Point, folded: bool, ink: u32) {
        let (x, y) = (x as f64, y as f64);
        let [(x1, y1), (x2, y2), (x3, y3)] = if folded {
            [(x - 2., y - 4.), (x + 2., y), (x - 2., y + 4.)]
        } else {
            [(x - 4., y - 2.), (x, y + 2.), (x + 4., y - 2.)]
        };
        let [r, g, b] = rgb(ink);
        let dc = Some(self.dc);
        Dc::set_rgb_stroke_color(dc, r, g, b, 1.);
        Dc::set_line_width(dc, 1.6);
        Dc::begin_path(dc);
        Dc::move_to_point(dc, x1, y1);
        Dc::add_line_to_point(dc, x2, y2);
        Dc::add_line_to_point(dc, x3, y3);
        Dc::stroke_path(dc);
    }

    pub fn clip(&self, r: Rect) {
        Dc::save_g_state(Some(self.dc));
        Dc::clip_to_rect(Some(self.dc), rect(r));
    }

    pub fn end_clip(&self) {
        Dc::restore_g_state(Some(self.dc));
    }

    pub fn text(&mut self, s: &str, r: Rect, c: u32, size: u32, center: bool) {
        self.draw_label(s, r, c, size, center, None);
    }

    pub fn excerpt(&mut self, s: &str, r: Rect, c: u32, start: u32, len: u32) {
        self.draw_label(
            s,
            r,
            c,
            crate::typography::BODY as u32,
            false,
            Some((start, len)),
        );
    }

    fn draw_label(
        &mut self,
        s: &str,
        r: Rect,
        c: u32,
        size: u32,
        center: bool,
        emphasis: Option<(u32, u32)>,
    ) {
        if s.is_empty() || r.2 <= 0. || r.3 <= 0. {
            return;
        }
        let Some(mut line) = self.types.line(s, size, emphasis) else {
            return;
        };
        let (mut ascent, mut descent) = (0., 0.);
        // SAFETY: both outputs are writable and leading is optional.
        let width = unsafe { line.typographic_bounds(&mut ascent, &mut descent, ptr::null_mut()) };
        let available = f64::from(r.2);
        if !center && width > available
            && let Some(token) = self.types.line("…", size, None)
            // SAFETY: valid line and token with positive available width.
            && let Some(short) = unsafe {
                line.truncated_line(available, CTLineTruncationType::End, Some(&token))
            }
        {
            line = short;
        }
        let x = f64::from(r.0) + if center { (available - width) / 2. } else { 0. };
        let y = f64::from(r.1) + (f64::from(r.3) + ascent - descent) / 2.;
        let dc = Some(self.dc);
        self.clip(r);
        self.ink(c, 1.);
        Dc::translate_ctm(dc, x, y);
        Dc::scale_ctm(dc, 1., -1.);
        // CGContext's text matrix is separate from its saved graphics state.
        let previous = Dc::text_matrix(dc);
        // SAFETY: the identity constant is immutable and the context and
        // Core Text line remain alive for the entire draw call.
        unsafe {
            Dc::set_text_matrix(dc, CGAffineTransformIdentity);
            Dc::set_text_position(dc, 0., 0.);
            line.draw(self.dc);
        }
        Dc::set_text_matrix(dc, previous);
        self.end_clip();
    }

    pub fn upload(&self, t: Tile, bytes: &[u8]) -> Option<Image> {
        let (_, _, w, h) = t.region;
        let (w, h) = (w as usize, h as usize);
        let stride = w.checked_mul(4)?;
        if w == 0 || h == 0 || stride.checked_mul(h)? != bytes.len() {
            return None;
        }
        // CFData owns a copy, so the worker's buffer need not outlive this call.
        let data = CFData::from_bytes(bytes);
        let provider = CGDataProvider::with_cf_data(Some(&data))?;
        // SAFETY: immutable sRGB constant and tightly packed, validated rows
        // of opaque PDFium BGRA pixels. A null decode array uses identity.
        unsafe {
            let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
            CGImage::new(
                w,
                h,
                8,
                32,
                stride,
                Some(&space),
                CGBitmapInfo(
                    CGImageAlphaInfo::NoneSkipFirst.0 | CGImageByteOrderInfo::Order32Little.0,
                ),
                Some(&provider),
                ptr::null(),
                true,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
    }

    pub fn image(&self, (x, y, w, h): Rect, bitmap: &Image) {
        // Snap both edges so adjacent high-zoom tiles meet on a device pixel.
        let snap = |v: f32| f64::from((v * self.dpi).round() / self.dpi);
        let (left, right, top, bottom) = (snap(x), snap(x + w), snap(y), snap(y + h));
        if right <= left || bottom <= top {
            return;
        }
        let dc = Some(self.dc);
        Dc::save_g_state(dc);
        Dc::translate_ctm(dc, left, bottom);
        Dc::scale_ctm(dc, 1., -1.);
        let target = CGRect::new(CGPoint::ZERO, CGSize::new(right - left, bottom - top));
        Dc::draw_image(dc, target, Some(bitmap));
        Dc::restore_g_state(dc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_graphics::CGBitmapContextCreate;

    fn render(w: usize, h: usize, draw: impl FnOnce(&mut Canvas)) -> Vec<u8> {
        let mut bytes = vec![0_u8; w * h * 4];
        // SAFETY: the context's 32-bit rows have the exact capacity of
        // bytes, and the context is released before the buffer is read.
        let dc = unsafe {
            let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB)).unwrap();
            CGBitmapContextCreate(
                bytes.as_mut_ptr().cast(),
                w,
                h,
                8,
                w * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
            )
            .unwrap()
        };
        Dc::translate_ctm(Some(&dc), 0., h as f64);
        Dc::scale_ctm(Some(&dc), 2., -2.);
        let mut types = TextFormats::default();
        draw(&mut Canvas::new(&dc, &mut types).unwrap());
        drop(dc);
        bytes
    }

    #[test]
    fn flipped_retina_canvas_preserves_pdfium_rows_and_channels() {
        let bytes = render(2, 2, |c| {
            assert_eq!(c.dpi, 2.);
            let tile = Tile {
                rotation: 0,
                page: 0,
                full: (2, 2),
                region: (0, 0, 2, 2),
                thumb: false,
            };
            assert!(c.upload(tile, &[0; 15]).is_none());
            let bgra = [0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
            let image = c.upload(tile, &bgra).unwrap();
            c.image((0., 0., 1., 1.), &image);
        });
        assert_eq!(
            bytes,
            [
                0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255
            ]
        );
    }

    #[test]
    fn excerpt_clips_and_draws_a_utf16_match_after_a_surrogate_pair() {
        let pixels = nsh_platform_macos::objc2::rc::autoreleasepool(|_| {
            render(200, 64, |c| {
                c.excerpt("📖 搜索 PDF Reader", (0., 0., 74., 32.), 0xffffff, 3, 2);
            })
        });
        assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
        assert!(
            pixels
                .as_chunks::<{ 200 * 4 }>()
                .0
                .iter()
                .all(|row| row[148 * 4..].iter().all(|&v| v == 0))
        );
    }
}

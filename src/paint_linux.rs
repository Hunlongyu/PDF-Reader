//! One GTK draw pass in logical pixels. GSK can supply a recording surface
//! at scale 1 even on HiDPI displays, so the widget supplies the output scale.
use super::{Point, Rect, Tile};
use nsh_platform_linux::gtk4::{self, cairo, pango};
use std::f64::consts::FRAC_PI_2;

pub struct Dc<'a> {
    pub context: &'a cairo::Context,
    pub scale: f32,
}

pub type Image = cairo::ImageSurface;

#[derive(Default)]
pub struct TextFormats {
    layout: Option<pango::Layout>,
    font: Option<pango::FontDescription>,
}

fn ui_font() -> pango::FontDescription {
    // Match NSH's system-ui family. Offscreen tests need no GTK display.
    let mut font = pango::FontDescription::new();
    let family = gtk4::is_initialized_main_thread()
        .then(gtk4::Settings::default)
        .flatten()
        .and_then(|settings| settings.gtk_font_name())
        .and_then(|name| pango::FontDescription::from_string(&name).family());
    font.set_family(family.as_deref().unwrap_or("sans-serif"));
    font
}

// PDFium offsets count UTF-16 units, whereas Pango attributes use UTF-8 bytes.
fn match_bytes(text: &str, start: u32, len: u32) -> Option<(u32, u32)> {
    if len == 0 {
        return None;
    }
    let end = start.saturating_add(len);
    let mut units = 0;
    let mut first = None;
    for (byte, ch) in text.char_indices() {
        units += ch.len_utf16() as u32;
        if units > start {
            first.get_or_insert(byte as u32);
        }
        if units >= end {
            return Some((first?, (byte + ch.len_utf8()) as u32));
        }
    }
    Some((first?, text.len() as u32))
}

pub struct Canvas<'a> {
    dc: &'a cairo::Context,
    types: &'a mut TextFormats,
    pub dpi: f32,
}

impl<'a> Canvas<'a> {
    pub fn new(dc: &Dc<'a>, types: &'a mut TextFormats) -> Result<Self, ()> {
        if !dc.scale.is_finite() || dc.scale <= 0. || dc.context.status().is_err() {
            return Err(());
        }
        if let Some(layout) = &types.layout {
            pangocairo::functions::update_layout(dc.context, layout);
        }
        Ok(Self {
            dc: dc.context,
            types,
            dpi: dc.scale.clamp(0.5, 8.),
        })
    }

    fn ink(&self, c: u32, alpha: f32) {
        let [r, g, b] = [c >> 16, c >> 8, c].map(|v| f64::from(v & 255) / 255.);
        self.dc.set_source_rgba(r, g, b, alpha.into());
    }

    fn rect(&self, (x, y, w, h): Rect) {
        self.dc
            .rectangle(x.into(), y.into(), w.max(0.).into(), h.max(0.).into());
    }

    pub fn fill(&self, r: Rect, c: u32) {
        self.tint(r, c, 1.);
    }

    pub fn tint(&self, r: Rect, c: u32, a: f32) {
        self.ink(c, a);
        self.rect(r);
        let _ = self.dc.fill();
    }

    pub fn round(&self, (x, y, w, h): Rect, radius: f32, c: u32) {
        if w <= 0. || h <= 0. {
            return;
        }
        let [x, y, w, h] = [x, y, w, h].map(f64::from);
        let r = f64::from(radius).clamp(0., w.min(h) * 0.5);
        self.ink(c, 1.);
        self.dc.new_sub_path();
        self.dc.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.);
        self.dc.arc(x + w - r, y + h - r, r, 0., FRAC_PI_2);
        self.dc.arc(x + r, y + h - r, r, FRAC_PI_2, 2. * FRAC_PI_2);
        self.dc.arc(x + r, y + r, r, 2. * FRAC_PI_2, 3. * FRAC_PI_2);
        self.dc.close_path();
        let _ = self.dc.fill();
    }

    pub fn chevron(&self, (x, y): Point, folded: bool, ink: u32) {
        let (x, y) = (f64::from(x), f64::from(y));
        let [(a, b), (c, d), (e, f)] = if folded {
            [(x - 2., y - 4.), (x + 2., y), (x - 2., y + 4.)]
        } else {
            [(x - 4., y - 2.), (x, y + 2.), (x + 4., y - 2.)]
        };
        self.ink(ink, 1.);
        self.dc.set_line_width(1.6);
        self.dc.set_line_join(cairo::LineJoin::Round);
        self.dc.move_to(a, b);
        self.dc.line_to(c, d);
        self.dc.line_to(e, f);
        let _ = self.dc.stroke();
    }

    pub fn clip(&self, r: Rect) {
        let _ = self.dc.save();
        self.rect(r);
        self.dc.clip();
    }

    pub fn end_clip(&self) {
        let _ = self.dc.restore();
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
            match_bytes(s, start, len),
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
        self.clip(r);
        self.ink(c, 1.);
        let layout = self.types.layout.get_or_insert_with(|| {
            let layout = pangocairo::functions::create_layout(self.dc);
            layout.set_single_paragraph_mode(true);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            layout
        });
        let font = self.types.font.get_or_insert_with(ui_font);
        let scale = f64::from(pango::SCALE);
        font.set_absolute_size(f64::from(size) * scale);
        font.set_weight(if size >= 18 {
            pango::Weight::Semibold
        } else {
            pango::Weight::Normal
        });
        layout.set_font_description(Some(font));
        layout.set_width((f64::from(r.2) * scale) as i32);
        layout.set_alignment(if center {
            pango::Alignment::Center
        } else {
            pango::Alignment::Left
        });
        if s.contains('\0') {
            layout.set_text(&s.replace('\0', " "));
        } else {
            layout.set_text(s);
        }
        let attrs = emphasis.map(|(start, end)| {
            let attrs = pango::AttrList::new();
            let mut weight = pango::AttrInt::new_weight(pango::Weight::Bold);
            weight.set_start_index(start);
            weight.set_end_index(end);
            attrs.insert(weight);
            attrs
        });
        layout.set_attributes(attrs.as_ref());
        let y = f64::from(r.1) + (f64::from(r.3) - f64::from(layout.size().1) / scale) * 0.5;
        let dpi = f64::from(self.dpi);
        self.dc.move_to(r.0.into(), (y * dpi).round() / dpi);
        pangocairo::functions::show_layout(self.dc, layout);
        self.end_clip();
    }

    pub fn upload_owned(&self, tile: Tile, bytes: Vec<u8>) -> Option<Image> {
        let width = i32::try_from(tile.region.2).ok()?;
        let height = i32::try_from(tile.region.3).ok()?;
        let stride = width.checked_mul(4)?;
        if width == 0 || height == 0 || height.checked_mul(stride)? as usize != bytes.len() {
            return None;
        }
        // Cairo RGB24 uses native-endian 0xXXRRGGBB, ignoring the alpha byte.
        // On little-endian hosts PDFium's compact BGRA buffer already matches.
        #[cfg(target_endian = "big")]
        let bytes = {
            let mut bytes = bytes;
            for pixel in bytes.chunks_exact_mut(4) {
                pixel.reverse();
            }
            bytes
        };
        Image::create_for_data(bytes, cairo::Format::Rgb24, width, height, stride).ok()
    }

    pub fn image(&self, (x, y, w, h): Rect, bitmap: &Image) {
        // Both tiles sharing an edge must place it on the same device pixel.
        let dpi = f64::from(self.dpi);
        let snap = |v: f32| (f64::from(v) * dpi).round() / dpi;
        let (left, right, top, bottom) = (snap(x), snap(x + w), snap(y), snap(y + h));
        let (width, height) = (right - left, bottom - top);
        if width <= 0. || height <= 0. {
            return;
        }
        let dc = self.dc;
        let _ = dc.save();
        dc.rectangle(left, top, width, height);
        dc.clip();
        dc.translate(left, top);
        dc.scale(
            width / f64::from(bitmap.width()),
            height / f64::from(bitmap.height()),
        );
        if dc.set_source_surface(bitmap, 0., 0.).is_ok() {
            // Keep edge pixels opaque when scaling a preview between zooms.
            let source = dc.source();
            source.set_extend(cairo::Extend::Pad);
            source.set_filter(cairo::Filter::Bilinear);
            let _ = dc.paint();
        }
        let _ = dc.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(w: i32, h: i32, draw: impl FnOnce(&mut Canvas)) -> Vec<u32> {
        let image = Image::create(cairo::Format::ARgb32, w, h).unwrap();
        image.set_device_scale(2., 2.);
        let context = cairo::Context::new(&image).unwrap();
        let dc = Dc {
            context: &context,
            scale: 2.,
        };
        let mut fonts = TextFormats::default();
        draw(&mut Canvas::new(&dc, &mut fonts).unwrap());
        context.status().unwrap();
        drop(context);
        image
            .take_data()
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_ne_bytes)
            .collect()
    }

    #[test]
    fn scaled_tiles_reuse_pdfium_bgra_and_ignore_alpha() {
        let pixels = render(2, 2, |c| {
            assert_eq!(c.dpi, 2.);
            let tile = Tile {
                rotation: 0,
                page: 0,
                full: (2, 2),
                region: (0, 0, 2, 2),
                thumb: false,
            };
            assert!(c.upload_owned(tile, vec![0; 15]).is_none());
            let bgra = vec![0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
            let ptr = bgra.as_ptr();
            let image = c.upload_owned(tile, bgra).unwrap();
            image
                .with_data(|data| assert_eq!(ptr, data.as_ptr()))
                .unwrap();
            c.image((0., 0., 1., 1.), &image);
        });
        assert_eq!(pixels, [0xffff0000, 0xff00ff00, 0xff0000ff, 0xffffffff]);
    }

    #[test]
    fn preview_scaling_leaves_no_transparent_seam_between_tiles() {
        let pixels = render(12, 4, |c| {
            let tile = Tile {
                rotation: 0,
                page: 0,
                full: (2, 1),
                region: (0, 0, 1, 1),
                thumb: false,
            };
            let image = c.upload_owned(tile, vec![255; 4]).unwrap();
            c.image((0., 0., 3.3, 2.), &image);
            c.image((3.3, 0., 2.7, 2.), &image);
        });
        assert!(pixels.iter().all(|&p| p == 0xffffffff));
    }

    #[test]
    fn excerpt_uses_utf16_offsets_and_clips_to_rail() {
        let text = "📖 搜索 PDF Reader";
        assert_eq!(match_bytes(text, 3, 2), Some((5, 11)));
        assert_eq!(match_bytes(text, 1, 1), Some((0, 4)));
        assert_eq!(match_bytes(text, 2, 0), None);
        assert_eq!(match_bytes(text, 100, 2), None);
        let pixels = render(200, 64, |c| {
            c.excerpt(text, (0., 0., 74., 32.), 0xffffff, 3, 2);
        });
        assert!(pixels.iter().any(|&p| p != 0));
        assert!(
            pixels
                .as_chunks::<200>()
                .0
                .iter()
                .all(|row| row[148..].iter().all(|&p| p == 0))
        );
    }
}

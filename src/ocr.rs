//! Offline recognition. Only the installer can access the network; the renderer
//! accepts pixels and loads pinned, verified model data from the active profile.
pub(crate) mod cache;
mod geometry;
pub(crate) mod models;
pub(crate) mod search;

use crate::protocol::{PdfError, Rect};
use std::path::Path;

pub(crate) const MODEL_DIR: &str = "PDF_READER_OCR_DIR";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tier {
    #[default]
    Tiny,
    Small,
    Medium,
}

impl Tier {
    pub(crate) const ALL: [Self; 3] = [Self::Tiny, Self::Small, Self::Medium];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Tiny => "tiny",
            Self::Small => "small",
            Self::Medium => "medium",
        }
    }

    pub(crate) fn from_key(key: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|t| Some(t.key()) == key)
            .unwrap_or_default()
    }

    fn engine(self) -> qppocr::Tier {
        match self {
            Self::Tiny => qppocr::Tier::Tiny,
            Self::Small => qppocr::Tier::Small,
            Self::Medium => qppocr::Tier::Medium,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Line {
    pub text: String,
    pub rect: Rect,
    pub chars: Vec<Rect>,
}

impl Line {
    // CTC timing can leave the start of the first glyph outside every
    // character box. Fit the row to its detected edges while retaining the
    // relative widths of the glyphs and spaces. Leave rotated runs alone.
    fn align_edges(&mut self) {
        let (x, y, width, height) = self.rect;
        let Some(&(left, _, _, _)) = self.chars.first() else {
            return;
        };
        let &(u, _, w, _) = self.chars.last().unwrap();
        let span = u + w - left;
        if span < width * 0.5
            || span > width * 1.01
            || self.chars.len() != self.text.chars().count()
            || self.chars.iter().any(|&(_, top, a, b)| {
                a <= 0. || b <= 0. || (top + b * 0.5 - y - height * 0.5).abs() > height * 0.25
            })
            || self.chars.windows(2).any(|pair| pair[0].0 > pair[1].0)
        {
            return;
        }
        let project = |v: f32| x + ((v - left) / span).clamp(0., 1.) * width;
        for r in &mut self.chars {
            let end = project(r.0 + r.2);
            r.0 = project(r.0);
            r.2 = end - r.0;
        }
    }
}

pub(crate) struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub(crate) struct Engine(qppocr::Engine);

impl Engine {
    pub fn open(dir: &Path, tier: Tier) -> Result<Self, PdfError> {
        let source = models::load(dir, tier)?;
        qppocr::Engine::builder()
            .tier(tier.engine())
            .detect_orientation(false)
            .threads(2)
            .build_with(source)
            .map(Self)
            .map_err(|_| PdfError::new("pro.ocr.invalid"))
    }

    pub fn recognize(&self, bitmap: Bitmap) -> Result<Vec<Line>, PdfError> {
        let Bitmap {
            width,
            height,
            mut bgra,
        } = bitmap;
        // PDFium provides opaque BGRA. Reuse the allocation for packed RGB.
        for i in 0..bgra.len() / 4 {
            let (b, g, r) = (bgra[i * 4], bgra[i * 4 + 1], bgra[i * 4 + 2]);
            bgra[i * 3..i * 3 + 3].copy_from_slice(&[r, g, b]);
        }
        bgra.truncate(bgra.len() / 4 * 3);
        let image = qppocr::rgb_from_bytes(width, height, bgra)
            .map_err(|_| PdfError::new("pro.ocr.failed"))?;
        let result = self
            .0
            .run(&image)
            .map_err(|_| PdfError::new("pro.ocr.failed"))?;
        let bounds = |points: [[f32; 2]; 4]| {
            let (mut left, mut top, mut right, mut bottom) = (1f32, 1f32, 0f32, 0f32);
            for [x, y] in points {
                let x = (x / width as f32).clamp(0., 1.);
                let y = (y / height as f32).clamp(0., 1.);
                left = left.min(x);
                top = top.min(y);
                right = right.max(x);
                bottom = bottom.max(y);
            }
            (left, top, right - left, bottom - top)
        };
        let mut lines = Vec::new();
        let mut bytes = 0;
        let mut pixel_budget = width as usize * height as usize * 3;
        for line in result.lines {
            let rect = bounds(line.pts);
            if rect.2 <= 0. || rect.3 <= 0. || line.text.trim().is_empty() {
                continue;
            }
            bytes += line.text.len() + 1;
            if bytes > 256 * 1024 {
                return Err("pdf.selection_limit".into());
            }
            let mut row = Line {
                text: line.text,
                rect,
                chars: line.chars.into_iter().map(|c| bounds(c.pts)).collect(),
            };
            row.align_edges();
            geometry::refine(&mut row, &image, &mut pixel_budget);
            lines.push(row);
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inset_first_glyph_uses_the_entire_detected_row() {
        let mut line = Line {
            text: "溪谷".into(),
            rect: (0.1, 0.2, 0.1, 0.05),
            chars: vec![(0.12, 0.2, 0.04, 0.05), (0.16, 0.2, 0.04, 0.05)],
        };
        line.align_edges();
        assert_eq!(line.chars[0].0, 0.1);
        assert!((line.chars[1].0 - 0.15).abs() < 1e-6);
        assert!((line.chars[1].0 + line.chars[1].2 - 0.2).abs() < 1e-6);
        line.chars.reverse();
        let original = line.chars.clone();
        line.align_edges();
        assert_eq!(line.chars, original);
    }
}

//! Interface type only. PDFium chooses fonts for the document itself.
use nsh_core::{element::Text, prelude::*};
#[cfg(windows)]
use std::sync::LazyLock;
#[cfg(windows)]
use windows::{
    Win32::UI::WindowsAndMessaging::{
        NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SystemParametersInfoW,
    },
    core::HSTRING,
};

pub const CONTROL: f32 = 12.;
pub const BODY: f32 = 13.;
pub const HEADING: f32 = 14.;

// NSH's system-ui resolves the Windows message font. Use the same source for
// the sidebar drawn directly by DirectWrite, including on non-Chinese PCs.
#[cfg(windows)]
pub static MESSAGE_FONT: LazyLock<HSTRING> = LazyLock::new(|| {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: cbSize matches the live output buffer passed to Windows.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some((&raw mut metrics).cast()),
            Default::default(),
        )
    };
    let face = &metrics.lfMessageFont.lfFaceName;
    let len = face.iter().position(|&c| c == 0).unwrap_or(face.len());
    if ok.is_ok() && len > 0 {
        HSTRING::from_wide(&face[..len])
    } else {
        HSTRING::from("Segoe UI")
    }
});

#[cfg(windows)]
fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

// At 12 physical pixels YaHei UI grid-fits away fine strokes (e.g. 章).
// Increase only Han runs to the next hinting threshold and keep their
// advance at 12 logical pixels. Latin glyphs retain their native spacing.
#[cfg(windows)]
fn correction(scale: f32) -> f32 {
    let physical = CONTROL * scale;
    if physical.round() == 12. {
        (12.5 - physical) / scale
    } else {
        0.
    }
}

#[cfg(target_os = "macos")]
pub fn caption(name: String) -> Text {
    text(name).text_size(px(CONTROL))
}

#[cfg(windows)]
pub fn caption(name: String) -> Text {
    let extra = correction(pixel_ratio());
    if extra == 0. || !name.chars().any(han) {
        return text(name).text_size(px(CONTROL));
    }
    let mut label = text("").text_size(px(CONTROL));
    let mut rest = name.as_str();
    while let Some(first) = rest.chars().next() {
        let is_han = han(first);
        let end = rest.find(|c| han(c) != is_han).unwrap_or(rest.len());
        let span = text(rest[..end].to_owned());
        label = label.child(if is_han {
            span.text_size(px(CONTROL + extra))
                .letter_spacing(px(-extra))
        } else {
            span
        });
        rest = &rest[end..];
    }
    label
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn fine_stroke_compensation_only_applies_at_the_problem_size() {
        assert_eq!(correction(1.), 0.5);
        for scale in [1.25, 1.5, 1.75, 2.] {
            assert_eq!(correction(scale), 0.);
        }
        assert!(han('章') && han('册'));
        assert!(!han('W') && !han('2') && !han('·'));
    }
}

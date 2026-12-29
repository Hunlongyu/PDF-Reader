//! The full-color app mark and monochrome controls. The native canvas resolves
//! the controls' text color at paint time, so themes share the same paths.
use nsh_core::{
    SvgPaint,
    canvas::{LineCap, LineJoin, Path, svg_path},
    element::{Image, ImageSrc},
    prelude::*,
};
use std::sync::LazyLock;

// Decode only when a home tab or the About page first appears. All views
// share a single 64 KiB buffer, including when the tab strip is reordered.
static LOGO: LazyLock<ImageSrc> = LazyLock::new(|| {
    let pixels = image::load_from_memory_with_format(
        include_bytes!("../../assets/pdf-reader-ui.png"),
        image::ImageFormat::Png,
    )
    .expect("embedded PDF Reader logo")
    .into_rgba8();
    ImageSrc::rgba(pixels.width(), pixels.height(), pixels.into_raw())
});

pub(super) fn logo() -> Image {
    image(LOGO.clone())
        .fade_duration(0.)
        .flex_none()
        .pointer_events(PointerEvents::None)
}

const GRID: f32 = 20.;

// Each stroked symbol has one lazily parsed path, shared by tabs, menus and history.
macro_rules! symbols {
    ($($(#[$attr:meta])* $name:ident ($width:literal) => $data:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug)]
        pub(super) enum Icon { Minus, Plus, $($(#[$attr])* $name),+ }

        impl Icon {
            fn stroke(self) -> Option<(&'static Path, f32)> {
                match self {
                    Self::Minus | Self::Plus => None,
                    $($(#[$attr])* Self::$name => {
                        static PATH: LazyLock<Path> = LazyLock::new(|| svg_path($data));
                        Some((&PATH, $width))
                    }),+
                }
            }
        }

        #[cfg(test)]
        const SOURCES: &[(Icon, &str)] = &[$($(#[$attr])* (Icon::$name, $data)),+];
    }
}

symbols! {
    #[cfg(feature = "pro")]
    Stats(1.8) => "M2.5 17.5H17.5 M4.5 14V9.5 M10 14V2.5 M15.5 14V6",
    #[cfg(feature = "pro")]
    Proxy(1.55) => "M8 2H12Q13 2 13 3V6Q13 7 12 7H8Q7 7 7 6V3Q7 2 8 2Z M10 7V10 M4.5 13V10H15.5V13 M2 13H7V18H2Z M13 13H18V18H13Z",
    Back(1.9) => "M17 10H3 M9.3 3.7L3 10L9.3 16.3",
    Forward(1.9) => "M3 10H17 M10.7 3.7L17 10L10.7 16.3",
    Sidebar(1.7) => "M4 3H16Q18 3 18 5V15Q18 17 16 17H4Q2 17 2 15V5Q2 3 4 3Z M7 3V17",
    #[cfg(feature = "pro")]
    Bookmark(1.7) => "M4.5 4.2Q4.5 2.4 6.3 2.4H13.7Q15.5 2.4 15.5 4.2V17.6L10 14L4.5 17.6Z",
    #[cfg(feature = "pro")]
    Edit(1.65) => "M3 13.4L13.7 2.7Q14.8 1.6 15.9 2.7L17.3 4.1Q18.4 5.2 17.3 6.3L6.6 17L2.4 17.6Z M11.9 4.5L15.5 8.1",
    #[cfg(feature = "pro")]
    Trash(1.65) => "M2.8 5H17.2 M7.3 5V3.5Q7.3 2.2 8.6 2.2H11.4Q12.7 2.2 12.7 3.5V5 M4.5 5L5.3 16Q5.4 17.8 7.2 17.8H12.8Q14.6 17.8 14.7 16L15.5 5 M8.2 8.3V14.4 M11.8 8.3V14.4",
    #[cfg(feature = "pro")]
    Prompt(1.65) => "M11.4 1.8L3.5 11H9.5L8.6 18.2L16.5 9H10.5Z",
    #[cfg(feature = "pro")]
    Sparkles(1.55) => "M8.5 3Q9.5 10 15.5 11Q9.5 12 8.5 18Q7.5 12 1.5 11Q7.5 10 8.5 3Z M15.5 1.5V6.5 M13 4H18",
    #[cfg(feature = "pro")]
    Translate(1.55) => "M2 5H12 M7 2V5 M10 5Q9 11 3 14 M4.5 8Q6 11.5 9.5 13 M10.5 18L14.5 8L18.5 18 M12 15H17",
    #[cfg(feature = "pro")]
    Ocr(1.65) => "M2 6V4Q2 2 4 2H6 M14 2H16Q18 2 18 4V6 M18 14V16Q18 18 16 18H14 M6 18H4Q2 18 2 16V14 M6.5 6.5H13.5 M10 6.5V14",
    RightPanel(1.7) => "M4 3H16Q18 3 18 5V15Q18 17 16 17H4Q2 17 2 15V5Q2 3 4 3Z M13 3V17",
    Results(1.8) => "M3 5H4 M8 5H17 M3 10H4 M8 10H17 M3 15H4 M8 15H17",
    Print(1.6) => "M5 6V2H15V6 M5 14H3.5Q2 14 2 12.5V7.5Q2 6 3.5 6H16.5Q18 6 18 7.5V12.5Q18 14 16.5 14H15 M5 11H15V18H5Z M14.5 8.5H15",
    Collapse(1.7) => "M5 3L10 8L15 3 M5 17L10 12L15 17",
    Expand(1.7) => "M5 8L10 3L15 8 M5 12L10 17L15 12",
    Up(2.0) => "M5.5 12.2L10 7.7L14.5 12.2",
    Down(2.0) => "M5.5 7.8L10 12.3L14.5 7.8",
    Close(1.9) => "M4.5 4.5L15.5 15.5 M15.5 4.5L4.5 15.5",
    Check(2.0) => "M3.5 10.5L8 15L16.5 5.5",
    Copy(1.65) => "M6 13H4Q2 13 2 11V4Q2 2 4 2H11Q13 2 13 4V6 M9 6.5H16Q18 6.5 18 8.5V16Q18 18 16 18H9Q7 18 7 16V8.5Q7 6.5 9 6.5Z",
    SmartCopy(1.55) => "M6 13H4Q2 13 2 11V4Q2 2 4 2H11Q13 2 13 4 M9 6.5H16Q18 6.5 18 8.5V16Q18 18 16 18H9Q7 18 7 16V8.5Q7 6.5 9 6.5Z M10 10.5H15 M10 14H13.5",
    External(1.8) => "M5 15L15 5 M6.5 5H15V13.5",
    FitWidth(1.6) => "M2 4V16 M18 4V16 M5 10H15 M8 7L5 10L8 13 M12 7L15 10L12 13",
    FitPage(1.6) => "M4 2H16 M4 18H16 M6 5H14V15H6Z",
    RotateRight(1.75) => "M17.2 3.2V8H12.4 M17 8A7.1 7.1 0 1 0 16.2 14.3",
    RotateLeft(1.75) => "M2.8 3.2V8H7.6 M3 8A7.1 7.1 0 1 1 3.8 14.3",
    Fullscreen(1.9) => "M3 8V3H8 M12 3H17V8 M17 12V17H12 M8 17H3V12",
    ExitFullscreen(1.9) => "M3 8H8V3 M12 3V8H17 M17 12H12V17 M8 17V12H3",
    Search(1.9) => "M14 8.5A5.5 5.5 0 1 1 3 8.5A5.5 5.5 0 1 1 14 8.5Z M12.5 12.5L17.2 17.2",
    Settings(1.65) => "M8.3 2H11.7L12.2 4.1Q13.2 4.5 14 5.2L16.1 4.6L17.8 7.5L16.2 9
        Q16.4 10 16.2 11L17.8 12.5L16.1 15.4L14 14.8Q13.2 15.5 12.2 15.9L11.7 18H8.3
        L7.8 15.9Q6.8 15.5 6 14.8L3.9 15.4L2.2 12.5L3.8 11Q3.6 10 3.8 9L2.2 7.5
        L3.9 4.6L6 5.2Q6.8 4.5 7.8 4.1Z M12.6 10A2.6 2.6 0 1 1 7.4 10A2.6 2.6 0 1 1 12.6 10Z",
    History(1.8) => "M2.2 4.5V8.6H6.3 M2.6 8.6A7.3 7.3 0 1 1 3.6 13.6 M10 6V10L13.2 12",
    Shield(1.65) => "M10 2L17 4.8V9.2C17 13.7 13.5 16.6 10 18C6.5 16.6 3 13.7 3 9.2V4.8Z M7 9.8L9.2 12L13.2 7.9",
    Info(1.7) => "M18 10A8 8 0 1 1 2 10A8 8 0 1 1 18 10Z M10 9.5V14 M10 6.1V6.3",
    Keyboard(1.55) => "M3.5 4.3H16.5Q18.5 4.3 18.5 6.3V13.7Q18.5 15.7 16.5 15.7H3.5Q1.5 15.7 1.5 13.7V6.3Q1.5 4.3 3.5 4.3Z M5 7.6H5.1 M8.3 7.6H8.4 M11.6 7.6H11.7 M14.9 7.6H15 M5 10.2H5.1 M8.3 10.2H8.4 M11.6 10.2H11.7 M14.9 10.2H15 M7.1 12.8H12.9",
    Document(1.7) => "M5.5 2H11L16 7V16.5Q16 18 14.5 18H5.5Q4 18 4 16.5V3.5Q4 2 5.5 2Z
        M11 2V7H16 M7.5 10.5H12.5 M7.5 14H11",
    Open(1.7) => "M2 15V5Q2 3.5 3.5 3.5H7.6L9.8 5.7H15.5Q17 5.7 17 7V9
        M2 15L4.5 9H18.5L16 15.4Q15.6 16.5 14.5 16.5H3.4Q2 16.5 2 15Z",
}

// Round the stem and each arm separately so all four ends land on device
// pixels, including at fractional display scales.
fn sign_bar(side: f32, ratio: f32) -> Bounds<Points> {
    let pixels = side * ratio;
    let thickness = (pixels * 1.9 / GRID).round().max(1.);
    let arm = (pixels * 6. / GRID).round();
    let start = ((pixels - thickness) / 2.).round();
    Bounds::new(
        point(px((start - arm) / ratio), px(start / ratio)),
        size(px((arm * 2. + thickness) / ratio), px(thickness / ratio)),
    )
}

fn sign(glyph: Icon, side: f32) -> Painter {
    // Use a single nonzero fill so the crossing is painted only once.
    let bar = sign_bar(side, pixel_ratio());
    let mut painter = Painter::new()
        .fill_style_from_view(SvgPaint::CurrentColor)
        .rect(bar);
    if matches!(glyph, Icon::Plus) {
        painter = painter.rect(Bounds::new(
            point(bar.origin.y, bar.origin.x),
            size(bar.size.height, bar.size.width),
        ));
    }
    painter.fill()
}

pub(super) fn icon(glyph: Icon, size: f32, color: impl IntoReactive<AdaptiveColor>) -> CanvasView {
    let view = if let Some((path, width)) = glyph.stroke() {
        let scale = size / GRID;
        canvas(
            Painter::new()
                .scale(scale, scale)
                .line_width(width)
                .line_cap(LineCap::Round)
                .line_join(LineJoin::Round)
                .stroke_style_from_view(SvgPaint::CurrentColor)
                .stroke_path(path),
        )
    } else {
        canvas(move || sign(glyph, size))
    };
    view.size(px(size))
        .flex_none()
        .text_color(color)
        .pointer_events(PointerEvents::None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::canvas::{Num, PathOp, parse_svg_path};

    #[test]
    fn sign_bars_have_whole_pixel_edges_and_equal_arms() {
        let tab = sign_bar(18., 1.);
        assert_eq!(
            tab,
            Bounds::new(point(px(3.), px(8.)), size(px(12.), px(2.)))
        );

        for side in [16., 18., 22.] {
            for ratio in [1., 1.25, 1.5, 1.75, 2.] {
                let bar = sign_bar(side, ratio);
                let [x, y, w, h] = [bar.origin.x, bar.origin.y, bar.size.width, bar.size.height]
                    .map(|p| p.0 * ratio);
                for edge in [x, y, x + w, y + h] {
                    assert!((edge - edge.round()).abs() < 0.001);
                }
                assert!((y - x - (x + w - y - h)).abs() < 0.001);
                assert!((x + w / 2. - side * ratio / 2.).abs() <= 0.501);
            }
        }
    }

    #[test]
    fn all_icon_paths_parse_to_the_end() {
        // The NSH path parser keeps a valid prefix on errors. A trailing
        // sentinel detects a missing segment even in compound paths.
        for &(glyph, data) in SOURCES {
            let (path, _) = glyph.stroke().unwrap();
            let mut parsed = parse_svg_path(&format!("{data} M99 99"));
            assert_eq!(
                parsed.pop(),
                Some(PathOp::MoveTo(Num::Const(99.), Num::Const(99.))),
                "{glyph:?}"
            );
            assert!(path.len() >= 2, "{glyph:?}");
            assert_eq!(parsed.as_slice(), path.as_ref(), "{glyph:?}");
        }
    }
}

//! Reading toolbar. Preferences keep a stable order within each region.
//! Only visible controls mount NSH elements. The page field and settings stay reachable.
use super::*;
use serde::Serialize;

const KEY: &str = "reader.toolbar.v1";
const SLASH_WIDTH: f32 = 16.;
const ZOOM_STEP_WIDTH: f32 = 32.;
// Reserve space for 1000% without moving either button while zooming.
const ZOOM_LABEL_WIDTH: f32 = 44.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Zone {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Tool {
    Sidebar,
    History,
    Open,
    Zoom,
    Fit,
    Fullscreen,
    RotateRight,
    RotateLeft,
    Properties,
    Find,
}

impl Tool {
    pub(super) fn zone(self) -> Zone {
        match self {
            Self::Sidebar | Self::History | Self::Open => Zone::Left,
            Self::Zoom | Self::Fit | Self::Fullscreen | Self::RotateRight | Self::RotateLeft => {
                Zone::Center
            }
            Self::Properties | Self::Find => Zone::Right,
        }
    }

    pub(super) fn label(self) -> (Icon, &'static str) {
        match self {
            Self::Sidebar => (Icon::Sidebar, "settings.shortcuts.sidebar"),
            Self::History => (Icon::Back, "settings.toolbar.history"),
            Self::Open => (Icon::Open, "settings.shortcuts.open"),
            Self::Zoom => (Icon::Plus, "settings.toolbar.zoom"),
            Self::Fit => (Icon::FitWidth, "settings.toolbar.fit"),
            Self::Fullscreen => (Icon::Fullscreen, "settings.shortcuts.fullscreen"),
            Self::RotateRight => (Icon::RotateRight, "settings.toolbar.rotate_right"),
            Self::RotateLeft => (Icon::RotateLeft, "settings.toolbar.rotate_left"),
            Self::Properties => (Icon::Info, "properties.title"),
            Self::Find => (Icon::Search, "settings.shortcuts.find"),
        }
    }

    fn width(self) -> f32 {
        match self {
            Self::History => 2. * TOOL_BUTTON,
            Self::Zoom => 2. * ZOOM_STEP_WIDTH + ZOOM_LABEL_WIDTH,
            _ => TOOL_BUTTON,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(super) struct Profile(pub(super) [(Tool, bool); 10]);

impl Default for Profile {
    fn default() -> Self {
        Profile([
            (Tool::Sidebar, true),
            (Tool::History, true),
            (Tool::Open, false),
            (Tool::Zoom, true),
            (Tool::Fit, true),
            (Tool::Fullscreen, true),
            (Tool::RotateRight, true),
            (Tool::RotateLeft, false),
            (Tool::Properties, true),
            (Tool::Find, true),
        ])
    }
}

impl Profile {
    fn parse(json: &str) -> Option<Self> {
        let value: Self = serde_json::from_str(json).ok()?;
        let default = Self::default();
        for (i, (tool, _)) in value.0.iter().enumerate() {
            if tool.zone() != default.0[i].0.zone() || value.0[..i].iter().any(|(t, _)| t == tool) {
                return None;
            }
        }
        Some(value)
    }

    pub(super) fn load() -> Self {
        Storage::get_item(KEY)
            .as_deref()
            .and_then(Self::parse)
            .unwrap_or_default()
    }

    pub(super) fn set(self, target: Signal<Self>) {
        if self == Self::default() {
            Storage::remove_item(KEY);
        } else if let Ok(json) = serde_json::to_string(&self) {
            let _ = Storage::set_item(KEY, json);
        }
        target.set(self);
    }

    pub(super) fn neighbor(self, i: usize, by: isize) -> Option<usize> {
        let next = i.checked_add_signed(by)?;
        (self.0.get(next)?.0.zone() == self.0.get(i)?.0.zone()).then_some(next)
    }

    // A divider belongs to the next visible tool. Share this decision with
    // the width calculation to avoid gaps when buttons are moved or hidden.
    fn items(self, zone: Zone) -> impl Iterator<Item = (Tool, bool)> {
        let mut previous = None;
        self.0
            .into_iter()
            .filter(move |(tool, show)| *show && tool.zone() == zone)
            .map(move |(tool, _)| {
                let divider = match previous {
                    None => zone == Zone::Center,
                    Some(last) => {
                        matches!(tool, Tool::History | Tool::Zoom)
                            || matches!(last, Tool::History | Tool::Zoom)
                    }
                };
                previous = Some(tool);
                (tool, divider)
            })
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    profile: Profile,
    inset: f32,
    page_column: f32,
}

impl Layout {
    fn new(width: f32, count: usize, profile: Profile) -> Self {
        // Size both sides for the longest page in this document. The slash
        // and the zoom controls stay put across page changes and edits.
        let digits = count.max(10).ilog10() + 1;
        let mut layout = Self {
            profile,
            page_column: 6. + 8. * digits as f32,
            inset: 8.,
        };
        // These are temporary layout decisions. No preference is lost on resize.
        if layout.needed() > width {
            layout.inset = 2.;
            for tool in [
                Tool::Open,
                Tool::RotateLeft,
                Tool::RotateRight,
                Tool::Properties,
            ] {
                if layout.needed() <= width {
                    break;
                }
                if let Some((_, show)) = layout.profile.0.iter_mut().find(|(t, _)| *t == tool) {
                    *show = false;
                }
            }
        }
        layout
    }

    fn page_width(self) -> f32 {
        self.page_column * 2. + SLASH_WIDTH
    }

    fn width(self, zone: Zone) -> f32 {
        let divider = 1. + 2. * self.inset;
        let mut width = 0.;
        for (tool, separate) in self.profile.items(zone) {
            width += tool.width() + if separate { divider } else { 0. };
        }
        match zone {
            Zone::Left => width,
            Zone::Center => width + self.page_width(),
            Zone::Right => width + TOOL_BUTTON + if width > 0. { divider } else { 0. },
        }
    }

    fn needed(self) -> f32 {
        2. * TOOL_EDGE + self.width(Zone::Left) + self.width(Zone::Center) + self.width(Zone::Right)
    }

    fn group(self, ui: Ui, zone: Zone) -> View {
        let divider = || tool_rule().mx(px(self.inset));
        let mut group = match zone {
            Zone::Left => row().flex_1().min_w(px(self.width(zone))),
            Zone::Center => row().flex_none(),
            Zone::Right => row().flex_1().min_w(px(self.width(zone))).justify_end(),
        };
        let mut any = false;
        for (tool, separate) in self.profile.items(zone) {
            if separate {
                group = group.child(divider());
            }
            group = group.child(control(ui, tool));
            any = true;
        }
        if zone == Zone::Right {
            if any {
                group = group.child(divider());
            }
            group = group.child(settings_button(ui));
        }
        group
    }
}

fn control(ui: Ui, tool: Tool) -> View {
    let empty = move || ui.state.with(|s| s.count == 0);
    match tool {
        Tool::Open => tool_button(Icon::Open, || t!("common.open_pdf_hint"), move || ui.pick()),
        Tool::Sidebar => toggle(
            Icon::Sidebar,
            || t!("toolbar.sidebar"),
            move || ui.state.with(|s| s.sidebar),
            move || ui.send("sidebar"),
        )
        .disabled(empty),
        Tool::History => row()
            .flex_none()
            .child(
                tool_button(Icon::Back, || t!("toolbar.back"), move || ui.send("back"))
                    .disabled(move || ui.state.with(|s| !s.can_back)),
            )
            .child(
                tool_button(
                    Icon::Forward,
                    || t!("toolbar.forward"),
                    move || ui.send("forward"),
                )
                .disabled(move || ui.state.with(|s| !s.can_forward)),
            ),
        Tool::Fit => {
            let next_fit_page = computed(move || ui.state.with(|s| s.next_fit_page));
            tool_action(
                move || {
                    if next_fit_page.get() {
                        t!("settings.zoom.page")
                    } else {
                        t!("settings.zoom.width")
                    }
                },
                move || ui.send("toggleFit"),
            )
            .disabled(empty)
            .child(
                when(
                    move || next_fit_page.get(),
                    || icon(Icon::FitPage, TOOL_ICON, SUBTLE),
                )
                .otherwise(|| icon(Icon::FitWidth, TOOL_ICON, SUBTLE)),
            )
        }
        Tool::Zoom => row()
            .flex_none()
            .child(zoom_step(ui, Icon::Minus, "toolbar.zoom_out", "zoomOut"))
            .child(
                action(|| t!("toolbar.zoom_reset"), move || ui.send("zoomReset"))
                    .w(px(ZOOM_LABEL_WIDTH))
                    .h(px(FIELD_HEIGHT))
                    .rounded(px(FIELD_RADIUS))
                    .disabled(empty)
                    .child(
                        text(move || {
                            ui.state.with(|s| {
                                if s.count == 0 {
                                    "—".into()
                                } else {
                                    format!("{}%", s.zoom)
                                }
                            })
                        })
                        .text_size(px(CONTROL))
                        .text_color(INK),
                    ),
            )
            .child(zoom_step(ui, Icon::Plus, "toolbar.zoom_in", "zoomIn")),
        Tool::Fullscreen => row().flex_none().child(
            when(ui.fullscreen, move || {
                tool_button(
                    Icon::ExitFullscreen,
                    || t!("toolbar.exit_fullscreen"),
                    move || ui.window.get().set_mode(WindowMode::Normal),
                )
            })
            .otherwise(move || {
                tool_button(
                    Icon::Fullscreen,
                    || t!("toolbar.fullscreen"),
                    move || ui.window.get().set_mode(WindowMode::FullScreen),
                )
            }),
        ),
        Tool::RotateRight => tool_button(
            Icon::RotateRight,
            || t!("toolbar.rotate_right"),
            move || ui.send("rotateRight"),
        )
        .disabled(empty),
        Tool::RotateLeft => tool_button(
            Icon::RotateLeft,
            || t!("toolbar.rotate_left"),
            move || ui.send("rotateLeft"),
        )
        .disabled(empty),
        Tool::Properties => toggle(
            Icon::Info,
            || t!("properties.hint"),
            move || ui.properties_open(),
            move || ui.show_properties(),
        )
        .disabled(empty),
        Tool::Find => toggle(
            Icon::Search,
            || t!("toolbar.find"),
            move || ui.find.get(),
            move || {
                if ui.find.get() {
                    ui.close_find();
                } else {
                    ui.start_find();
                }
            },
        )
        .disabled(empty),
    }
}

fn zoom_step(ui: Ui, glyph: Icon, hint: &'static str, command: &'static str) -> View {
    tool_button(glyph, move || t!(hint), move || ui.send(command))
        .w(px(ZOOM_STEP_WIDTH))
        .h(px(FIELD_HEIGHT))
        .rounded(px(FIELD_RADIUS))
        .disabled(move || ui.state.with(|s| s.count == 0))
}

pub(super) fn bar(ui: Ui) -> View {
    let empty = move || ui.state.with(|s| s.count == 0);
    let layout = computed(move || {
        Layout::new(
            window().width.0,
            ui.state.with(|s| s.count),
            ui.preferences.toolbar.get(),
        )
    });
    let column = move || px(layout.get().page_column);
    let page_width = move || px(layout.get().page_width());
    let total = move || {
        row()
            .flex_none()
            .child(
                text("/")
                    .w(px(SLASH_WIDTH))
                    .text_center()
                    .text_color(SUBTLE)
                    .text_size(px(CONTROL)),
            )
            .child(
                text(move || ui.state.with(|s| s.count.to_string()))
                    .text_color(SUBTLE)
                    .text_size(px(CONTROL))
                    .w(column),
            )
    };
    let pages = row().flex_none().h(px(TOOL_BUTTON)).child(
        when(ui.page_edit, move || {
            // Select after the input's initial value is applied. Keep this
            // callback on the mounted branch and preserve any early typing.
            let initial = ui.page.get_untracked();
            request_animation_frame(move |_| {
                if ui.page_edit.get() && ui.page.with(|s| s == &initial) {
                    ui.select_page_number();
                }
            });
            let number = input()
                .element_ref(&ui.page_ref)
                .auto_focus(true)
                .select_text_on_focus(true)
                .flex_none()
                .w(column)
                .h(px(FIELD_HEIGHT))
                .px(px(0.))
                .text_size(px(CONTROL))
                .text_color(INK)
                .bg(CLEAR)
                .text_right()
                .value(ui.page)
                .label(|| t!("toolbar.page"))
                .tooltip(hint(|| t!("toolbar.go_to")))
                .disabled(empty)
                .on_change(move |s: &str| ui.page.set(s.to_owned()))
                .on_blur(move || {
                    ui.page_edit.set(false);
                    ui.page.set(ui.state.with(page_number));
                })
                .on_submit(move |s: &str| {
                    let count = ui.state.with(|s| s.count);
                    if let Ok(n) = s.trim().parse::<usize>()
                        && (1..=count).contains(&n)
                    {
                        ui.viewport.command("page", json!(n));
                    }
                    ui.page_ref.blur();
                });
            row()
                .flex_none()
                .w(page_width)
                .h(px(FIELD_HEIGHT))
                .rounded(px(FIELD_RADIUS))
                .inset_ring(px(1.))
                .inset_ring_color(ACCENT)
                .child(number)
                .child(total())
        })
        .otherwise(move || {
            action(|| t!("toolbar.go_to"), move || ui.edit_page())
                .flex_row()
                .w(page_width)
                .h(px(FIELD_HEIGHT))
                .rounded(px(FIELD_RADIUS))
                .disabled(empty)
                .child(
                    text(move || ui.page.get())
                        .w(column)
                        .text_right()
                        .text_size(px(CONTROL))
                        .text_color(INK),
                )
                .child(total())
        }),
    );
    toolbar_row()
        .child(dynamic(move || layout.get().group(ui, Zone::Left)))
        .child(pages)
        .child(dynamic(move || layout.get().group(ui, Zone::Center)))
        .child(dynamic(move || layout.get().group(ui, Zone::Right)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_corrupt_profile_is_rejected() {
        let mut profile = Profile::default();
        assert_eq!(profile.neighbor(0, -1), None);
        assert_eq!(profile.neighbor(2, 1), None);
        assert_eq!(profile.neighbor(4, 1), Some(5));
        profile.0.swap(4, 5);
        profile.0[4].1 = false;
        let parse = |value: Profile| Profile::parse(&serde_json::to_string(&value).unwrap());
        assert_eq!(parse(profile), Some(profile));
        profile.0.swap(2, 3);
        assert!(parse(profile).is_none());
        profile.0[2] = profile.0[1];
        assert!(parse(profile).is_none());
        assert!(Profile::parse("[]").is_none());
    }

    #[test]
    fn toolbar_fits_at_minimum_and_breakpoints_without_shrinking_buttons() {
        for width in [578., 580., 619., 620., 639., 640., 665., 666., 760., 1200.] {
            for count in [1, 999, 1000, 9999, 10_000, 200_000] {
                let layout = Layout::new(width, count, Profile::default());
                assert!(
                    layout.needed() <= width,
                    "{} > {width} for {count} pages",
                    layout.needed()
                );
                if width >= 760. {
                    assert_eq!(layout.profile, Profile::default());
                    assert_eq!(layout.width(Zone::Left), layout.width(Zone::Right));
                }
            }
        }
    }

    #[test]
    fn all_visibility_combinations_fit_and_leave_settings_and_page_reachable() {
        let mut profile = Profile::default();
        profile.0.swap(1, 2);
        profile.0.swap(3, 5);
        for mask in 0..(1 << profile.0.len()) {
            for (i, (_, show)) in profile.0.iter_mut().enumerate() {
                *show = (mask >> i) & 1 != 0;
            }
            let layout = Layout::new(578., 200_000, profile);
            assert!(layout.needed() <= 578.);
            assert!(layout.width(Zone::Right) >= TOOL_BUTTON);
            assert!(layout.width(Zone::Center) >= layout.page_width());
            assert_eq!(Layout::new(1200., 200_000, profile).profile, profile);
        }
    }
}

//! Reading toolbar. Preferences keep a stable order within each region.
//! Only visible controls mount NSH elements. The page field and settings stay reachable.
use super::*;
use serde::Serialize;

const KEY: &str = "reader.toolbar.v1";
const ORIGINAL_TOOLS: usize = 10;
const TOOL_COUNT: usize = ORIGINAL_TOOLS + 1 + if cfg!(feature = "pro") { 4 } else { 0 };
const FIXED_RIGHT_BUTTONS: f32 = 2.; // Panel toggle and settings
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
    Print,
    Find,
    #[cfg(feature = "pro")]
    Bookmarks,
    #[cfg(feature = "pro")]
    Chat,
    #[cfg(feature = "pro")]
    Translate,
    #[cfg(feature = "pro")]
    Ocr,
}

impl Tool {
    pub(super) fn always_visible(self) -> bool {
        self == Self::Sidebar
    }

    pub(super) fn zone(self) -> Zone {
        match self {
            Self::Sidebar | Self::History | Self::Open => Zone::Left,
            Self::Zoom | Self::Fit | Self::Fullscreen | Self::RotateRight | Self::RotateLeft => {
                Zone::Center
            }
            Self::Properties | Self::Find | Self::Print => Zone::Right,
            #[cfg(feature = "pro")]
            Self::Bookmarks | Self::Chat | Self::Translate | Self::Ocr => Zone::Right,
        }
    }

    pub(super) fn label(self) -> (Icon, &'static str) {
        match self {
            Self::Sidebar => (Icon::Sidebar, "settings.toolbar.sidebar"),
            Self::History => (Icon::Back, "settings.toolbar.history"),
            Self::Open => (Icon::Open, "settings.shortcuts.open"),
            Self::Zoom => (Icon::Plus, "settings.toolbar.zoom"),
            Self::Fit => (Icon::FitWidth, "settings.toolbar.fit"),
            Self::Fullscreen => (Icon::Fullscreen, "settings.shortcuts.fullscreen"),
            Self::RotateRight => (Icon::RotateRight, "settings.toolbar.rotate_right"),
            Self::RotateLeft => (Icon::RotateLeft, "settings.toolbar.rotate_left"),
            Self::Properties => (Icon::Info, "properties.title"),
            Self::Print => (Icon::Print, "print.title"),
            Self::Find => (Icon::Search, "settings.shortcuts.find"),
            #[cfg(feature = "pro")]
            Self::Bookmarks => (Icon::Bookmark, "pro.bookmarks.title"),
            #[cfg(feature = "pro")]
            Self::Chat => (Icon::Sparkles, "pro.chat"),
            #[cfg(feature = "pro")]
            Self::Translate => (Icon::Translate, "pro.translate"),
            #[cfg(feature = "pro")]
            Self::Ocr => (Icon::Ocr, "pro.ocr.title"),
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
pub(super) struct Profile(pub(super) [(Tool, bool); TOOL_COUNT]);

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
            #[cfg(feature = "pro")]
            (Tool::Bookmarks, true),
            #[cfg(feature = "pro")]
            (Tool::Chat, true),
            #[cfg(feature = "pro")]
            (Tool::Translate, true),
            #[cfg(feature = "pro")]
            (Tool::Ocr, true),
            (Tool::Print, true),
        ])
    }
}

impl Profile {
    fn parse(json: &str) -> Option<Self> {
        let default = Self::default();
        // Upgrade earlier layouts in order without disturbing custom slots.
        let mut old: Vec<(Tool, bool)> = serde_json::from_str(json).ok()?;
        #[cfg(feature = "pro")]
        {
            if old.len() == ORIGINAL_TOOLS {
                old.extend([(Tool::Chat, true), (Tool::Translate, true)]);
            }
            if old.len() == ORIGINAL_TOOLS + 2 {
                let find = old.iter().position(|(t, _)| *t == Tool::Find)?;
                old.insert(find + 1, (Tool::Bookmarks, true));
            }
            if old.len() == ORIGINAL_TOOLS + 3 {
                old.push((Tool::Ocr, true));
            }
        }
        if old.len() == TOOL_COUNT - 1 {
            old.push((Tool::Print, true));
        }
        let mut value = Self(old.try_into().ok()?);
        for (i, (tool, _)) in value.0.into_iter().enumerate() {
            if tool.zone() != default.0[i].0.zone() || value.0[..i].iter().any(|(t, _)| *t == tool)
            {
                return None;
            }
            // Older profiles could hide the sidebar button in any left-hand slot.
            if tool.always_visible() {
                value.0[i].1 = true;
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
            .filter(move |(tool, show)| tool.zone() == zone && (*show || tool.always_visible()))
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
            layout.inset = if cfg!(feature = "pro") { 1. } else { 2. };
            for tool in [
                Tool::Open,
                Tool::RotateLeft,
                Tool::RotateRight,
                Tool::Properties,
                Tool::Fullscreen,
                Tool::Fit,
                #[cfg(feature = "pro")]
                Tool::History,
                Tool::Print,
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
            Zone::Right => width + FIXED_RIGHT_BUTTONS * TOOL_BUTTON + divider,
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
        for (tool, separate) in self.profile.items(zone) {
            if separate {
                group = group.child(divider());
            }
            group = group.child(control(ui, tool));
        }
        if zone == Zone::Right {
            group = group.child(
                toggle(
                    Icon::RightPanel,
                    || t!("panel.toggle"),
                    move || ui.state.with(|s| s.panel_width > 0),
                    move || ui.toggle_tools(),
                )
                .disabled(move || ui.state.with(|s| s.count == 0)),
            );
            // Keep the divider even when all configurable tools are hidden.
            group = group.child(divider()).child(settings_button(ui));
        }
        group
    }
}

fn control(ui: Ui, tool: Tool) -> View {
    let empty = move || ui.state.with(|s| s.count == 0);
    match tool {
        Tool::Open => tool_button(
            Icon::Open,
            move || ui.key_hint("mod+o", t!("common.open_pdf_hint")),
            move || ui.pick(),
        ),
        Tool::Sidebar => toggle(
            Icon::Sidebar,
            move || ui.key_hint("mod+b", t!("toolbar.sidebar")),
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
                action(
                    move || ui.key_hint("mod+0", t!("toolbar.zoom_reset")),
                    move || ui.send("zoomReset"),
                )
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
                    move || ui.exit_fullscreen(),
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
            move || ui.key_hint("mod+r", t!("toolbar.rotate_right")),
            move || ui.send("rotateRight"),
        )
        .disabled(empty),
        Tool::RotateLeft => tool_button(
            Icon::RotateLeft,
            move || ui.key_hint("mod+shift+r", t!("toolbar.rotate_left")),
            move || ui.send("rotateLeft"),
        )
        .disabled(empty),
        Tool::Properties => panel::tool(ui, panel::Tab::Properties),
        Tool::Print => panel::tool(ui, panel::Tab::Print),
        #[cfg(feature = "pro")]
        Tool::Bookmarks => panel::tool(ui, panel::Tab::Bookmarks),
        #[cfg(feature = "pro")]
        Tool::Chat => panel::tool(ui, panel::Tab::Chat),
        #[cfg(feature = "pro")]
        Tool::Translate => panel::tool(ui, panel::Tab::Translate),
        #[cfg(feature = "pro")]
        Tool::Ocr => panel::tool(ui, panel::Tab::Ocr),
        Tool::Find => toggle(
            Icon::Search,
            move || ui.key_hint("mod+f", t!("toolbar.find")),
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
                .tooltip(hint(move || ui.key_hint("mod+l", t!("toolbar.go_to"))))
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
            action(
                move || ui.key_hint("mod+l", t!("toolbar.go_to")),
                move || ui.edit_page(),
            )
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
    fn print_is_added_once_without_moving_or_unhiding_other_tools() {
        let mut old = Profile::default().0[..TOOL_COUNT - 1].to_vec();
        old.swap(8, 9);
        old[9].1 = false;
        let mut loaded = Profile::parse(&serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(loaded.0[..old.len()], old[..]);
        assert_eq!(loaded.0[old.len()], (Tool::Print, true));
        loaded.0[old.len()].1 = false;
        loaded.0.swap(8, old.len());
        assert_eq!(
            Profile::parse(&serde_json::to_string(&loaded).unwrap()),
            Some(loaded)
        );
        assert!(
            !loaded
                .items(Zone::Right)
                .any(|(tool, _)| tool == Tool::Print)
        );
    }

    #[test]
    fn hidden_sidebar_is_restored_in_its_saved_position() {
        let mut profile = Profile::default();
        profile.0.swap(0, 2);
        profile.0[1].1 = false;
        profile.0[2].1 = false;
        for len in [ORIGINAL_TOOLS, TOOL_COUNT] {
            let json = serde_json::to_string(&profile.0[..len]).unwrap();
            let loaded = Profile::parse(&json).unwrap();
            let mut expected = profile;
            expected.0[2].1 = true;
            assert_eq!(loaded, expected);
            assert_eq!(loaded.neighbor(2, -1), Some(1));
            assert_eq!(
                loaded.items(Zone::Left).collect::<Vec<_>>(),
                [(Tool::Sidebar, false)]
            );
        }
    }

    #[test]
    #[cfg(feature = "pro")]
    fn previous_pro_profile_keeps_order_and_visibility() {
        let mut shared = Profile::default().0[..ORIGINAL_TOOLS].to_vec();
        shared.swap(0, 2);
        shared.swap(8, 9);
        shared[8].1 = false;
        let old = serde_json::to_string(&shared).unwrap();
        let loaded = Profile::parse(&old).unwrap();
        assert_eq!(loaded.0[..9], shared[..9]);
        assert_eq!(
            &loaded.0[9..],
            &[
                (Tool::Bookmarks, true),
                (Tool::Properties, true),
                (Tool::Chat, true),
                (Tool::Translate, true),
                (Tool::Ocr, true),
                (Tool::Print, true),
            ]
        );
        shared[9] = shared[8];
        let invalid = serde_json::to_string(&shared).unwrap();
        assert!(Profile::parse(&invalid).is_none());
    }

    #[test]
    #[cfg(feature = "pro")]
    fn bookmarks_follow_find_in_an_existing_custom_pro_toolbar() {
        let mut old = Profile::default().0[..ORIGINAL_TOOLS].to_vec();
        old.extend([(Tool::Translate, false), (Tool::Chat, true)]);
        old.swap(8, 10);
        old.swap(9, 11);
        let loaded = Profile::parse(&serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(loaded.0[..old.len()], old[..]);
        assert_eq!(loaded.0[old.len()], (Tool::Bookmarks, true));
        assert_eq!(loaded.0[old.len() + 1], (Tool::Ocr, true));
        old.pop();
        assert!(Profile::parse(&serde_json::to_string(&old).unwrap()).is_none());
    }

    #[test]
    #[cfg(feature = "pro")]
    fn ocr_is_appended_once_without_resetting_custom_bookmarks() {
        let mut old = Profile::default().0[..TOOL_COUNT - 2].to_vec();
        old[10].1 = false;
        old.swap(8, 10);
        let mut loaded = Profile::parse(&serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(loaded.0[..old.len()], old[..]);
        assert_eq!(loaded.0[old.len()], (Tool::Ocr, true));
        loaded.0[old.len()].1 = false;
        loaded.0.swap(9, old.len());
        assert_eq!(
            Profile::parse(&serde_json::to_string(&loaded).unwrap()),
            Some(loaded)
        );
        assert!(!loaded.items(Zone::Right).any(|(tool, _)| tool == Tool::Ocr));
    }

    #[test]
    #[cfg(feature = "pro")]
    fn pro_buttons_reorder_and_hide_independently() {
        let mut profile = Profile::default();
        let right = |p: Profile| {
            p.items(Zone::Right)
                .map(|(tool, _)| tool)
                .collect::<Vec<_>>()
        };
        let width = |p| Layout::new(1200., 1, p).width(Zone::Right);
        let full = width(profile);
        assert_eq!(
            right(profile),
            [
                Tool::Properties,
                Tool::Find,
                Tool::Bookmarks,
                Tool::Chat,
                Tool::Translate,
                Tool::Ocr,
                Tool::Print,
            ]
        );
        assert_eq!(profile.neighbor(10, -1), Some(9));
        assert_eq!(profile.neighbor(12, 1), Some(13));
        assert_eq!(profile.neighbor(13, 1), Some(14));
        assert_eq!(profile.neighbor(14, 1), None);
        profile.0.swap(9, 10);
        profile.0[12].1 = false;
        assert_eq!(
            right(profile),
            [
                Tool::Properties,
                Tool::Bookmarks,
                Tool::Find,
                Tool::Chat,
                Tool::Ocr,
                Tool::Print,
            ]
        );
        assert_eq!(width(profile), full - TOOL_BUTTON);
        profile.0[12].1 = true;
        profile.0[9].1 = false;
        assert_eq!(
            right(profile),
            [
                Tool::Properties,
                Tool::Find,
                Tool::Chat,
                Tool::Translate,
                Tool::Ocr,
                Tool::Print,
            ]
        );
        assert_eq!(
            Profile::parse(&serde_json::to_string(&profile).unwrap()),
            Some(profile)
        );
        profile.0[11].1 = false;
        assert_eq!(width(profile), full - 2. * TOOL_BUTTON);
    }

    #[test]
    fn toolbar_fits_at_minimum_and_breakpoints_without_shrinking_buttons() {
        let right_tools = Profile::default().items(Zone::Right).count() as f32;
        for width in [
            578., 580., 612., 613., 619., 620., 639., 640., 665., 666., 760., 840., 880., 1200.,
        ] {
            for count in [1, 999, 1000, 9999, 10_000, 200_000] {
                let layout = Layout::new(width, count, Profile::default());
                assert!(
                    layout.needed() <= width,
                    "{} > {width} for {count} pages",
                    layout.needed()
                );
                #[cfg(feature = "pro")]
                for expected in [Tool::Bookmarks, Tool::Ocr] {
                    assert!(
                        layout
                            .profile
                            .items(Zone::Right)
                            .any(|(tool, _)| tool == expected)
                    );
                }
                if width >= 760. + (right_tools - 2.) * TOOL_BUTTON {
                    assert_eq!(layout.profile, Profile::default());
                    assert_eq!(
                        layout.width(Zone::Left) + (right_tools - 1.) * TOOL_BUTTON,
                        layout.width(Zone::Right)
                    );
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
            assert!(
                layout
                    .profile
                    .items(Zone::Left)
                    .any(|(tool, _)| tool == Tool::Sidebar)
            );
            let settings_divider = 1. + 2. * layout.inset;
            assert!(
                layout.width(Zone::Right) >= FIXED_RIGHT_BUTTONS * TOOL_BUTTON + settings_divider
            );
            assert!(layout.width(Zone::Center) >= layout.page_width());
            assert_eq!(Layout::new(1200., 200_000, profile).profile, profile);
        }
    }
}

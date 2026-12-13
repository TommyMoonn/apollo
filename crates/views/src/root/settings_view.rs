//! Settings presentation, controls, page lifecycle and preference persistence coordination.
use gpui::{
    App, BoxShadow, Context, Div, FocusHandle, Stateful, Subscription, Task, Window, div,
    linear_color_stop, linear_gradient, prelude::*, relative, rgba, svg,
};

use crate::{
    field_specs::{
        CONTRAST_SPEC, CORNER_RADIUS_SPEC, FONT_SIZE_SPEC, UI_ZOOM_SPEC, WINDOW_HEIGHT_SPEC,
        WINDOW_OPACITY_SPEC, WINDOW_WIDTH_SPEC,
    },
    platform::native::{self, WindowOwner},
    shell, title_bar,
};
use ::ui::{
    components::{self, ActionState, Button, IconRole, Tone},
    design::{
        DensityMetrics, METRICS as M, Palette, TextRole, inset_radius_px,
        material_preview_colors as scene_colors, preview_radius_px, radius_px, ui_px,
    },
    icons,
    motion::SmoothScroll,
    number::NumberSpec,
    typeface_picker::{FamilySelected, TypefacePicker},
};
use app_core::settings::{
    self, AppSettings, DefaultOperation, HelpTooltips, InterfaceDensity, InterfaceSettings,
    RadiusChoice, ReduceMotion, StartupView, WindowBackdrop, window::WindowSizePreset,
};
use std::{cell::Cell, collections::HashMap, path::PathBuf, rc::Rc, time::Duration};

use super::{ApolloRoot, lifecycle::ExitState, operation_defaults, shortcut_editor::ShortcutEdit};
use app_core::{
    app::NavigationState,
    settings::{shortcuts::Command, window::RememberedWindow},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsPage {
    Appearance,
    Interface,
    Shortcuts,
    Operations,
}

impl SettingsPage {
    const ALL: [Self; 4] = [
        Self::Appearance,
        Self::Interface,
        Self::Shortcuts,
        Self::Operations,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Interface => "Interface",
            Self::Shortcuts => "Shortcuts",
            Self::Operations => "Operations",
        }
    }

    fn icon(self) -> IconRole {
        match self {
            Self::Appearance => IconRole::Appearance,
            Self::Interface => IconRole::Interface,
            Self::Shortcuts => IconRole::Shortcuts,
            Self::Operations => IconRole::AudioMix,
        }
    }
}

/// A description belongs to its label, with less spacing than between rows.
fn preference_label(label: impl IntoElement, description: Option<&str>, palette: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(ui_px(M.rule))
        .child(TextRole::Body.apply(div()).child(label))
        .children(description.map(|text| {
            TextRole::Secondary
                .apply(div())
                .text_color(rgba(palette.secondary()))
                .whitespace_normal()
                .child(text.to_owned())
        }))
}

/// Keep bounds adjacent to the primary label, with the same supporting text
/// role used for other settings hints. Wrap as a unit at narrow widths.
pub(super) fn preference_hint_label(label: &'static str, hint: String, palette: Palette) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(ui_px(M.tight))
        .child(label)
        .child(
            TextRole::Secondary
                .apply(div())
                .text_color(rgba(palette.secondary()))
                .child(hint),
        )
}

pub(super) fn preference_range_label(
    label: &'static str,
    spec: NumberSpec,
    palette: Palette,
) -> Div {
    preference_hint_label(label, spec.range_hint(), palette)
}

pub(super) fn preference_row(
    label: impl IntoElement,
    description: Option<&str>,
    control: impl IntoElement,
    palette: Palette,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(ui_px(M.related))
        .min_h(ui_px(M.row_height))
        .child(
            preference_label(label, description, palette)
                .flex_1()
                .min_w(ui_px(M.header_identity_min_width))
                .max_w_full(),
        )
        .child(div().flex_shrink_0().max_w_full().ml_auto().child(control))
}

fn preference_group(
    label: impl IntoElement,
    description: Option<&str>,
    content: impl IntoElement,
    palette: Palette,
) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .w_full()
        .gap(ui_px(M.compact))
        .child(preference_label(label, description, palette))
        .child(content)
}

// One ordered mapping for the dropdown labels, selected index and events.
const DEFAULT_OPERATIONS: [DefaultOperation; 6] = [
    DefaultOperation::AudioMix,
    DefaultOperation::VideoUpscale,
    DefaultOperation::Remux,
    DefaultOperation::AudioExtract,
    DefaultOperation::FrameCapture,
    DefaultOperation::LastUsed,
];
const DEFAULT_OPERATION_LABELS: [&str; 6] = [
    "Audio Mix",
    "Upscale",
    "Remux",
    "Audio Extract",
    "Frame Capture",
    "Last used",
];

fn default_operation_index(operation: DefaultOperation) -> usize {
    DEFAULT_OPERATIONS
        .iter()
        .position(|value| *value == operation)
        .expect("all default operations have a dropdown option")
}

const WINDOW_SIZES: [WindowSizePreset; 4] = [
    WindowSizePreset::Compact,
    WindowSizePreset::Standard,
    WindowSizePreset::Large,
    WindowSizePreset::Custom,
];
const WINDOW_SIZE_LABELS: [&str; 4] = [
    "Compact (800 × 540)",
    "Standard (1024 × 640)",
    "Large (1280 × 800)",
    "Custom",
];
fn window_size_index(value: WindowSizePreset) -> usize {
    WINDOW_SIZES
        .iter()
        .position(|preset| *preset == value)
        .expect("all window size presets have an option")
}

pub(super) fn section(label: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(ui_px(M.related))
        .child(components::heading(label))
}

const GEOMETRY_CARD_MIN_WIDTH: f32 = 148.;
const GEOMETRY_SAMPLE_HEIGHT: f32 = 108.;

fn preview_canvas(palette: Palette) -> Div {
    div()
        .relative()
        .overflow_hidden()
        .rounded(radius_px())
        .bg(rgba(palette.preview_sample_fill()))
}

fn preview_stage(palette: Palette) -> Div {
    preview_canvas(palette)
        .w_full()
        .h(ui_px(GEOMETRY_SAMPLE_HEIGHT))
}

fn corner_sample(radius: u8, palette: Palette) -> Div {
    // Magnify one corner instead of drawing a tiny form. The label still
    // reports the actual radius, not the magnification of the illustration.
    preview_stage(palette).child(
        div()
            .absolute()
            .top(relative(0.28))
            .left(relative(0.24))
            .w_full()
            .h_full()
            .rounded(preview_radius_px(radius) * 2.)
            .border(ui_px(2.))
            .border_color(rgba(palette.secondary()))
            .bg(rgba(palette.selection)),
    )
}

fn density_sample(density: InterfaceDensity, palette: Palette) -> Div {
    let metrics = DensityMetrics::for_density(density);
    preview_stage(palette)
        .flex()
        .flex_col()
        .justify_center()
        .gap(ui_px(metrics.row_gap))
        .px(ui_px(M.related))
        .children([0.58, 0.42, 0.50].map(|length| {
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap(ui_px(M.compact))
                .px(ui_px(M.compact))
                .h(ui_px(12. + metrics.track_padding))
                .rounded(radius_px())
                .bg(rgba(palette.selection))
                .child(
                    div()
                        .w(relative(length))
                        .h(ui_px(4.))
                        .rounded(radius_px())
                        .bg(rgba(palette.secondary())),
                )
                .child(
                    div()
                        .w(ui_px(18.))
                        .h(ui_px(7.))
                        .flex_shrink_0()
                        .rounded(radius_px())
                        .bg(rgba(palette.primary)),
                )
        }))
}

// One abstract desktop scene. The wallpaper is shared by both materials;
// only Acrylic includes the soft foreground content. No literal rear window
// or hard-edged geometry is needed to communicate that distinction.
fn preview_scene(include_content: bool, softened: bool) -> Div {
    div()
        .relative()
        .w_full()
        .h_full()
        .bg(linear_gradient(
            135.,
            linear_color_stop(rgba(scene_colors::WALLPAPER_START), 0.),
            linear_color_stop(rgba(scene_colors::WALLPAPER_END), 1.),
        ))
        .when(include_content, |scene| {
            let blur = ui_px(if softened { 38. } else { 22. });
            // Shadow-only circular accents feather into the wallpaper without
            // any filled shape, sharp edge or bright exposed rectangle.
            scene
                .child(
                    div()
                        .absolute()
                        .left(relative(0.16))
                        .top(relative(0.18))
                        .size(ui_px(100.))
                        .rounded_full()
                        .shadow(vec![
                            BoxShadow::new(
                                gpui::px(0.),
                                gpui::px(0.),
                                rgba(scene_colors::CONTENT_LIGHT).into(),
                            )
                            .blur_radius(blur),
                        ]),
                )
                .child(
                    div()
                        .absolute()
                        .right(relative(0.12))
                        .bottom(relative(0.12))
                        .size(ui_px(88.))
                        .rounded_full()
                        .shadow(vec![
                            BoxShadow::new(
                                gpui::px(0.),
                                gpui::px(0.),
                                rgba(scene_colors::CONTENT_DARK).into(),
                            )
                            .blur_radius(blur),
                        ]),
                )
        })
}

fn window_preview(
    palette: Palette,
    background: settings::WindowBackground,
    contrast: u8,
    height: gpui::Pixels,
) -> Stateful<Div> {
    use settings::BackgroundMode;

    let material = match background.mode {
        BackgroundMode::Opaque => "Opaque",
        BackgroundMode::Blurred => "Blur",
        BackgroundMode::Mica => "Mica",
    };
    let label = if background.mode == BackgroundMode::Opaque {
        material.to_owned()
    } else {
        format!("{material} · {}%", background.opacity)
    };
    let description =
        format!("Illustrative material preview: {label}, contrast increased {contrast}%");
    let inset = ui_px(M.focal);
    let control_height = ui_px(M.compact_height)
        .max(gpui::px(TextRole::Control.resolve().line_height) + ui_px(2. * M.tight));
    // Match the abstract line-and-control vocabulary of the density and
    // geometry previews instead of showing a miniature form with real text.
    let sample_control = |dropdown: bool| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(ui_px(M.compact))
            .w(relative(0.82))
            .min_h(control_height)
            .px(ui_px(M.compact))
            .rounded(radius_px())
            .border(ui_px(M.rule))
            .border_color(rgba(palette.border()))
            .bg(rgba(palette.control))
            .child(
                div()
                    .w(relative(if dropdown { 0.36 } else { 0.58 }))
                    .h(ui_px(4.))
                    .rounded(radius_px())
                    .bg(rgba(if dropdown {
                        palette.foreground
                    } else {
                        palette.secondary()
                    })),
            )
            .when(dropdown, |row| {
                row.child(
                    svg()
                        .path(IconRole::Expand.path())
                        .size(ui_px(M.icon_size))
                        .flex_shrink_0()
                        .text_color(rgba(palette.foreground)),
                )
            })
    };
    let sample = div()
        .flex()
        .flex_col()
        .flex_auto()
        .min_w_0()
        .justify_center()
        .items_center()
        .gap(ui_px(M.compact))
        .p(ui_px(M.related))
        .overflow_hidden()
        .rounded(radius_px())
        .border(ui_px(M.rule))
        .border_color(rgba(palette.border()))
        .bg(rgba(palette.workspace_background(background.opacity)))
        .child(sample_control(false))
        .child(sample_control(true));
    preview_canvas(palette)
        .id("window-preview")
        .role(gpui::Role::Image)
        .aria_label(description)
        .min_w_0()
        .h(height)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .p(inset)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h_full()
                .child(preview_scene(true, false)),
        )
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_auto()
                .min_w_0()
                .overflow_hidden()
                .rounded(radius_px())
                .bg(rgba(palette.background))
                .when(background.mode != BackgroundMode::Opaque, |surface| {
                    surface.child(
                        // Extend back to the desktop bounds before clipping to
                        // the sample window, so the tonal accents stay aligned.
                        // Mica uses only wallpaper; the sample backing supplies
                        // its theme tint once, rather than tinting it twice.
                        div()
                            .absolute()
                            .top(-inset)
                            .bottom(-inset)
                            .left(-inset)
                            .right(-inset)
                            .child(preview_scene(
                                background.mode == BackgroundMode::Blurred,
                                true,
                            )),
                    )
                })
                .child(sample),
        )
}

fn choice_group(label: &'static str, count: u16, window: &Window) -> Stateful<Div> {
    // Match the shared page inset; switch to equal-width tracks rather than
    // leaving unused space beside fixed-width cards at larger window sizes.
    let available = shell::content_width(window);
    let fits = |columns: u16| {
        ui_px(f32::from(columns) * GEOMETRY_CARD_MIN_WIDTH + f32::from(columns - 1) * M.compact)
            <= available
    };
    let columns = if fits(count) {
        count
    } else if count >= 5 && fits(3) {
        3
    } else if count >= 4 && fits(2) {
        2
    } else {
        1
    };

    div()
        .id(label)
        .role(gpui::Role::RadioGroup)
        .aria_label(label)
        .grid()
        .grid_cols(columns)
        .w_full()
        .min_w_0()
        .gap(ui_px(M.compact))
}

impl ApolloRoot {
    fn icon_pack_choices(&self, palette: Palette, window: &Window, cx: &mut Context<Self>) -> Div {
        let requested = self.core.settings().icon_pack();
        let selected = icons::effective_preference(requested);
        let packs = icons::available_packs();
        let cards = choice_group("Icon pack", packs.len() as u16, window).children(
            packs.iter().map(|pack| {
                let preference = pack.id;
                let sample = preview_stage(palette)
                    .h(ui_px(64.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(ui_px(M.tight))
                    .children(
                        [
                            IconRole::OpenFolder,
                            IconRole::Edit,
                            IconRole::Settings,
                            IconRole::Queue,
                            IconRole::Delete,
                        ]
                        .map(|role| {
                            svg()
                                .path(pack.preview_path(role))
                                .size(ui_px(18.))
                                .flex_shrink_0()
                                .text_color(rgba(palette.foreground))
                        }),
                    );
                components::preview_choice(
                    format!("icon-pack-{:?}", preference),
                    pack.label,
                    sample,
                    selected == preference,
                    Some(Box::new(cx.listener(move |root, _, window, cx| {
                        root.set_icon_pack_preference(preference, window, cx);
                    }))),
                    palette,
                )
                .w_full()
            }),
        );
        preference_group(
            components::heading("Icons"),
            (requested != selected).then_some("Saved icon pack unavailable. Using Lucide."),
            cards,
            palette,
        )
    }

    fn window_appearance_section(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let background = self.window_background();
        let contrast = self.effective_contrast().value();
        let caps = self.appearance.capabilities();
        let translucent = background.mode != settings::BackgroundMode::Opaque;
        let enabled = self.can_navigate() && caps.composition && !caps.high_contrast;
        let description = if !caps.composition {
            Some("Window composition is unavailable.")
        } else if caps.high_contrast {
            Some("Off while Windows High Contrast is on.")
        } else {
            None
        };
        let switch = components::toggle_switch(
            "window-translucent",
            "Translucent window",
            translucent,
            if enabled {
                Some(Box::new(cx.listener(move |root, _, window, cx| {
                    root.set_window_translucent_preference(!translucent, window, cx);
                })))
            } else {
                None
            },
            palette,
        )
        .track_focus(&self.settings_ui.translucency_focus)
        .tab_index(0)
        .tab_stop(enabled);
        let mut controls = div()
            .flex()
            .flex_col()
            .justify_start()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(preference_row(
                "Translucent window",
                description,
                switch,
                palette,
            ));
        if translucent {
            let opacity = self.core.settings().window_opacity();
            self.settings_ui
                .window_opacity_slider
                .update(cx, |slider, _| slider.sync(opacity, enabled, palette));
            let choices = [
                (WindowBackdrop::Blur, "Blur"),
                (WindowBackdrop::Mica, "Mica"),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (value, label))| {
                let available = value != WindowBackdrop::Mica || caps.mica;
                let selected = match value {
                    WindowBackdrop::Blur => background.mode == settings::BackgroundMode::Blurred,
                    WindowBackdrop::Mica => background.mode == settings::BackgroundMode::Mica,
                };
                let mut button = Button::new(("window-backdrop", index), label, Tone::Quiet);
                if enabled && available {
                    let click = Box::new(cx.listener(move |root, _, window, cx| {
                        root.set_window_backdrop_preference(value, window, cx)
                    }));
                    button.state = if selected {
                        ActionState::Selected(click)
                    } else {
                        ActionState::Enabled(click)
                    };
                }
                let segment = button
                    .render(palette, window)
                    .role(gpui::Role::RadioButton)
                    .aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    });
                if available {
                    segment
                } else {
                    components::with_tooltip(
                        segment,
                        "Requires Windows 11 version 22H2 or later.",
                        palette,
                    )
                }
            });
            controls = controls.child(
                div()
                    .id("translucency-dependent-rows")
                    .track_focus(&self.settings_ui.translucency_dependents_focus)
                    .tab_index(0)
                    .tab_stop(false)
                    .flex()
                    .flex_col()
                    .gap(ui_px(M.related))
                    .w_full()
                    .min_w_0()
                    .child(preference_row(
                        preference_range_label("Opacity", WINDOW_OPACITY_SPEC, palette),
                        None,
                        self.settings_ui.window_opacity_slider.clone(),
                        palette,
                    ))
                    .child(preference_row(
                        "Backdrop",
                        None,
                        components::segmented_selector(choices, palette),
                        palette,
                    )),
            );
        }
        self.settings_ui.contrast_slider.update(cx, |slider, _| {
            slider.sync(
                contrast,
                self.can_navigate() && !caps.high_contrast,
                palette,
            )
        });
        controls = controls.child(preference_row(
            preference_range_label("Increase contrast", CONTRAST_SPEC, palette),
            caps.high_contrast
                .then_some("Maximum while Windows High Contrast is on."),
            self.settings_ui.contrast_slider.clone(),
            palette,
        ));

        // Reserve room for the miniature and a complete preference row. Measure
        // the complete shared slider at the active font size, rather than
        // switching to a single column at an arbitrary viewport width.
        let available = shell::content_width(window);
        let preview_width = available * 0.4;
        let text = window.text_system();
        let label_width = [
            ("Translucent window", None),
            ("Opacity", Some(WINDOW_OPACITY_SPEC)),
            ("Backdrop", None),
            ("Increase contrast", Some(CONTRAST_SPEC)),
        ]
        .into_iter()
        .map(|(label, spec)| {
            let width = components::text_width(text, TextRole::Body, label);
            width
                + spec.map_or(gpui::px(0.), |spec| {
                    ui_px(M.tight)
                        + components::text_width(text, TextRole::Secondary, &spec.range_hint())
                })
        })
        .fold(ui_px(M.header_identity_min_width), |width, label| {
            width.max(label)
        });
        let slider_width = ::ui::slider::control_width(window);
        let backdrop_width = Button::new("measure-blur", "Blur", Tone::Quiet)
            .measured_width(window)
            + Button::new("measure-mica", "Mica", Tone::Quiet).measured_width(window)
            + ui_px(2. * (components::SEGMENTED_PADDING + M.rule) + 1.);
        let controls_width = label_width + ui_px(M.related) + slider_width.max(backdrop_width);
        let wide = preview_width >= ui_px(260.)
            && available - preview_width - ui_px(M.focal) >= controls_width;

        // Size for all four unwrapped rows even when the dependent rows are
        // hidden. Only font size and zoom may change this reserved height.
        let row_height = ui_px(M.row_height)
            .max(gpui::px(TextRole::Body.resolve().line_height))
            .max(components::control_height());
        let backdrop_height = row_height.max(
            components::control_height() + ui_px(2. * (components::SEGMENTED_PADDING + M.rule)),
        );
        let preview_height = row_height * 3. + backdrop_height + ui_px(3. * M.related);
        let preview = window_preview(palette, background, contrast, preview_height);
        let layout = div().flex().w_full().min_w_0().gap(ui_px(M.focal));
        section("Window").child(if wide {
            layout
                .flex_row()
                .items_start()
                .child(preview.w(preview_width).flex_shrink_0())
                .child(controls.flex_1())
        } else {
            layout
                .flex_col()
                .child(preview.w_full())
                .child(controls.w_full())
        })
    }

    fn radius_choices(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let radius = self.core.settings().corner_radius();
        let selected = self.core.settings().corner_radius_choice();
        choice_group("Corner radius", 4, window).children(
            [
                (RadiusChoice::Square, "Square"),
                (RadiusChoice::Soft, "Soft"),
                (RadiusChoice::Rounded, "Rounded"),
                (RadiusChoice::Custom, "Custom"),
            ]
            .map(|(choice, label)| {
                let sample = choice.preset().unwrap_or(radius);
                components::preview_choice(
                    format!("corner-choice-{label}"),
                    label,
                    corner_sample(sample, palette),
                    selected == choice,
                    Some(Box::new(cx.listener(move |root, _, window, cx| {
                        root.change_corner_radius(
                            |settings| settings.select_corner_radius(choice),
                            true,
                            window,
                            cx,
                        );
                        if choice == RadiusChoice::Custom {
                            let focus = root
                                .settings_ui
                                .corner_radius_slider
                                .read(cx)
                                .editor_focus(cx);
                            window.focus(&focus, cx);
                        }
                    }))),
                    palette,
                )
                .w_full()
            }),
        )
    }

    fn density_choices(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        choice_group("Interface density", 3, window).children(
            [
                (InterfaceDensity::Compact, "Compact"),
                (InterfaceDensity::Standard, "Standard"),
                (InterfaceDensity::Comfortable, "Comfortable"),
            ]
            .map(|(density, label)| {
                components::preview_choice(
                    format!("density-choice-{label}"),
                    label,
                    density_sample(density, palette),
                    self.core.settings().interface_density() == density,
                    Some(Box::new(cx.listener(move |root, _, window, cx| {
                        root.set_density_preference(density, window, cx);
                    }))),
                    palette,
                )
                .w_full()
            }),
        )
    }

    pub(super) fn settings_header(&self, back: Stateful<Div>, palette: Palette) -> Div {
        shell::header(
            shell::header_row(
                Some(back),
                "Settings",
                TextRole::PageTitle,
                None,
                None,
                div(),
                palette,
            ),
            None,
            palette,
        )
    }

    /// The strip is a sibling of the scroll viewport, not part of the header or
    /// the scroll content. Return its leading clearance so the first row
    /// starts below the floating control and can scroll underneath it.
    pub(super) fn settings_tabs(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, gpui::Pixels) {
        let padding = ui_px(components::SEGMENTED_PADDING);
        let border = ui_px(M.rule);
        let available = shell::content_width(window);
        let named_width = SettingsPage::ALL
            .iter()
            .map(|page| {
                Button::new(page.label(), page.label(), Tone::Quiet)
                    .measured_width_with(window.text_system(), Some(page.icon()))
            })
            .fold(gpui::px(0.), |sum, width| sum + width);
        let clearance = Button::new("settings-tab", "Appearance", Tone::Quiet).minimum_height()
            + 2. * (padding + border)
            + ui_px(M.related);
        let gaps = ui_px(M.tight * (SettingsPage::ALL.len() - 1) as f32);
        let show_names = named_width + gaps + 2. * (padding + border) <= available;
        let tabs = SettingsPage::ALL.map(|page| {
            let selected = self.settings_ui.settings_page == page;
            let mut button = Button::new(page.label(), page.label(), Tone::Quiet);
            if self.can_navigate() {
                let click = Box::new(cx.listener(move |root, _, window, cx| {
                    if root.can_navigate() {
                        root.settings_ui.close_pickers(cx);
                        if root.settings_ui.settings_page == SettingsPage::Appearance
                            && page != root.settings_ui.settings_page
                        {
                            root.cancel_appearance_drags(cx);
                            root.persist_settings();
                            for scroll in &root.settings_ui.theme_scroll {
                                scroll.stop();
                            }
                        }
                        root.settings_ui.settings_page = page;
                        if page == SettingsPage::Operations {
                            root.settings_ui.resolved_output_folder =
                                root.core.settings().output_seed();
                            root.settings_ui.output_folder_error = None;
                        }
                        root.settings_ui.settings_scroll.jump(0.);
                        window.refresh();
                        cx.notify();
                    }
                }));
                button.state = if selected {
                    ActionState::Selected(click)
                } else {
                    ActionState::Enabled(click)
                };
            }
            let tab = if show_names {
                button.render_leading_icon(page.icon(), palette, window)
            } else {
                button.render_icon(page.icon(), palette, window)
            };
            tab.rounded(inset_radius_px(components::SEGMENTED_PADDING + M.rule))
                .role(gpui::Role::Tab)
                .aria_selected(selected)
        });
        let strip = div()
            .id("settings-tabs")
            .role(gpui::Role::TabList)
            .aria_label("Settings categories")
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(ui_px(M.tight))
            .p(padding)
            .rounded(radius_px())
            .border(border)
            .border_color(rgba(palette.border()))
            .bg(rgba(palette.popover))
            .shadow_md()
            .occlude()
            .children(tabs);
        (
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .flex()
                .justify_center()
                .child(strip),
            clearance,
        )
    }

    fn interface_choices<T: Copy + PartialEq + 'static, const N: usize>(
        &self,
        id: &'static str,
        options: [(T, &'static str); N],
        current: T,
        change: fn(&mut InterfaceSettings, T),
        (palette, window): (Palette, &Window),
        cx: &mut Context<Self>,
    ) -> Div {
        components::segmented_selector(
            options
                .into_iter()
                .enumerate()
                .map(|(index, (value, label))| {
                    let selected = value == current;
                    let mut button = Button::new((id, index as u64), label, Tone::Quiet);
                    if self.can_navigate() {
                        let click = Box::new(cx.listener(move |root, _, window, cx| {
                            root.change_interface(
                                |preferences| change(preferences, value),
                                window,
                                cx,
                            );
                        }));
                        button.state = if selected {
                            ActionState::Selected(click)
                        } else {
                            ActionState::Enabled(click)
                        };
                    }
                    button
                        .render(palette, window)
                        .role(gpui::Role::RadioButton)
                        .aria_toggled(if selected {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                }),
            palette,
        )
    }

    fn window_preferences_section(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.core.settings().interface.window;
        let enabled = self.can_navigate();
        let remember = components::toggle_switch(
            "remember-window",
            "Remember window size and position",
            prefs.remember_geometry,
            enabled.then(|| {
                Box::new(cx.listener(|root, _, window, cx| {
                    root.change_interface(
                        |p| p.window.remember_geometry = !p.window.remember_geometry,
                        window,
                        cx,
                    );
                })) as _
            }),
            palette,
        );
        let topmost = components::toggle_switch(
            "always-on-top",
            "Always on top",
            prefs.always_on_top,
            enabled.then(|| {
                Box::new(cx.listener(|root, _, window, cx| {
                    root.change_interface(
                        |p| p.window.always_on_top = !p.window.always_on_top,
                        window,
                        cx,
                    );
                })) as _
            }),
            palette,
        );
        self.settings_ui
            .window_size_dropdown
            .update(cx, |dropdown, cx| {
                dropdown.sync(window_size_index(prefs.size), enabled, palette, cx)
            });
        let custom = prefs.size == WindowSizePreset::Custom;
        self.settings_ui.window_width_input.update(cx, |input, _| {
            input.sync_number(
                prefs.custom_width as i16,
                enabled && custom,
                palette,
                window,
            )
        });
        self.settings_ui.window_height_input.update(cx, |input, _| {
            input.sync_number(
                prefs.custom_height as i16,
                enabled && custom,
                palette,
                window,
            )
        });
        section("Window")
            .child(preference_row(
                "Remember window size and position",
                Some("Restore the last normal window on launch."),
                remember,
                palette,
            ))
            .child(preference_row(
                "Default window size",
                Some("Used on launch without saved bounds. Excludes the title bar."),
                self.settings_ui.window_size_dropdown.clone(),
                palette,
            ))
            .children(custom.then(|| {
                preference_row(
                    preference_range_label("Custom width", WINDOW_WIDTH_SPEC, palette),
                    None,
                    self.settings_ui.window_width_input.clone(),
                    palette,
                )
            }))
            .children(custom.then(|| {
                preference_row(
                    preference_range_label("Custom height", WINDOW_HEIGHT_SPEC, palette),
                    None,
                    self.settings_ui.window_height_input.clone(),
                    palette,
                )
            }))
            .child(preference_row("Always on top", None, topmost, palette))
            .children(
                self.settings_ui
                    .window_preference_error
                    .as_ref()
                    .map(|error| components::inline_message(error.clone(), palette)),
            )
    }

    fn interface_surface(&self, palette: Palette, window: &Window, cx: &mut Context<Self>) -> Div {
        let preferences = self.core.settings().interface;
        let startup = self.interface_choices(
            "startup-view",
            [(StartupView::Home, "Home"), (StartupView::Queue, "Queue")],
            preferences.startup_view,
            |p, value| p.startup_view = value,
            (palette, window),
            cx,
        );
        self.settings_ui
            .default_operation_dropdown
            .update(cx, |dropdown, cx| {
                dropdown.sync(
                    default_operation_index(preferences.default_operation),
                    self.can_navigate(),
                    palette,
                    cx,
                );
            });
        let tooltips = self.interface_choices(
            "help-tooltips",
            [
                (HelpTooltips::Default, "Default"),
                (HelpTooltips::Reduced, "Reduced"),
                (HelpTooltips::Off, "Off"),
            ],
            preferences.help_tooltips,
            |p, value| p.help_tooltips = value,
            (palette, window),
            cx,
        );
        let icons = components::toggle_switch(
            "operation-icons",
            "Show operation icons",
            preferences.show_operation_icons,
            if self.can_navigate() {
                Some(Box::new(cx.listener(|root, _, window, cx| {
                    root.change_interface(
                        |p| p.show_operation_icons = !p.show_operation_icons,
                        window,
                        cx,
                    );
                })))
            } else {
                None
            },
            palette,
        );
        let metadata = components::toggle_switch(
            "source-metadata",
            "Show source metadata",
            preferences.show_source_metadata,
            if self.can_navigate() {
                Some(Box::new(cx.listener(|root, _, window, cx| {
                    root.change_interface(
                        |p| p.show_source_metadata = !p.show_source_metadata,
                        window,
                        cx,
                    );
                })))
            } else {
                None
            },
            palette,
        );
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.section / 2.))
            .child(
                section("Navigation")
                    .child(preference_row(
                        "Startup view",
                        Some("Next launch only; no files or jobs are restored."),
                        startup,
                        palette,
                    ))
                    .child(preference_row(
                        "Default operation",
                        Some("For new workspaces and batches."),
                        self.settings_ui.default_operation_dropdown.clone(),
                        palette,
                    )),
            )
            .child(components::section_separator(palette))
            .child(
                section("Presentation")
                    .child(preference_row("Show operation icons", None, icons, palette))
                    .child(preference_row(
                        "Help tooltips",
                        Some("Reduced hides redundant hints. Off hides optional help."),
                        tooltips,
                        palette,
                    ))
                    .child(preference_row(
                        "Show source metadata",
                        None,
                        metadata,
                        palette,
                    )),
            )
            .child(components::section_separator(palette))
            .child(self.window_preferences_section(palette, window, cx))
    }

    fn settings_surface(&self, palette: Palette, window: &Window, cx: &mut Context<Self>) -> Div {
        let slider_row = |label: &'static str,
                          spec: NumberSpec,
                          value: u8,
                          slider: &gpui::Entity<::ui::slider::Slider>,
                          cx: &mut Context<Self>| {
            slider.update(cx, |slider, _| {
                slider.sync(value, self.can_navigate(), palette)
            });
            preference_row(
                preference_range_label(label, spec, palette),
                None,
                slider.clone(),
                palette,
            )
        };
        let stepper_row = |label: &'static str,
                           spec: NumberSpec,
                           value: u8,
                           input: &gpui::Entity<::ui::text_input::TextInput>,
                           cx: &mut Context<Self>| {
            input.update(cx, |input, _| {
                input.sync_number(i16::from(value), self.can_navigate(), palette, window);
            });
            preference_row(
                preference_range_label(label, spec, palette),
                None,
                components::number_with_unit(input.clone(), spec.unit, palette, window),
                palette,
            )
        };
        let font_size_row = stepper_row(
            "Font size",
            FONT_SIZE_SPEC,
            self.core.settings().font_size(),
            &self.settings_ui.font_size_input,
            cx,
        );
        let ui_zoom_row = stepper_row(
            "UI zoom",
            UI_ZOOM_SPEC,
            self.core.settings().ui_zoom(),
            &self.settings_ui.ui_zoom_input,
            cx,
        );
        let constrained = self.core.settings().constrain_content_width();
        let content_width_switch = components::toggle_switch(
            "constrain-content-width",
            "Constrain content width",
            constrained,
            self.can_navigate().then(|| {
                Box::new(cx.listener(move |root, _, window, cx| {
                    root.set_content_width_preference(!constrained, window, cx);
                })) as _
            }),
            palette,
        );
        let corner_radius_row = slider_row(
            "Corner radius",
            CORNER_RADIUS_SPEC,
            self.core.settings().corner_radius(),
            &self.settings_ui.corner_radius_slider,
            cx,
        );
        let motion_choices = [
            (ReduceMotion::System, "motion-system", "System"),
            (ReduceMotion::Always, "motion-always", "Always"),
            (ReduceMotion::Never, "motion-never", "Never"),
        ]
        .map(|(preference, id, label)| {
            let mut button = Button::new(id, label, Tone::Quiet);
            let callback = cx.listener(move |root, _, window, cx| {
                root.set_reduce_motion_preference(preference, window, cx);
            });
            let selected = self.core.settings().reduce_motion() == preference;
            button.state = if selected {
                ActionState::Selected(Box::new(callback))
            } else {
                ActionState::Enabled(Box::new(callback))
            };
            button
                .render(palette, window)
                .role(gpui::Role::RadioButton)
                .aria_toggled(if selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
        });
        let speed_choices = settings::ANIMATION_SPEEDS.map(|speed| {
            let label = format!("{speed}%");
            let mut button = Button::new(("motion-speed", u64::from(speed)), &label, Tone::Quiet);
            let callback = cx.listener(move |root, _, window, cx| {
                root.set_animation_speed_preference(speed, window, cx);
            });
            let selected = self.core.settings().animation_speed() == speed;
            button.state = if selected {
                ActionState::Selected(Box::new(callback))
            } else {
                ActionState::Enabled(Box::new(callback))
            };
            button
                .render(palette, window)
                .role(gpui::Role::RadioButton)
                .aria_toggled(if selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
        });
        let requested = self.core.settings().typeface();
        let effective = ::ui::design::effective_typeface();
        let warning_slot_size = components::warning_slot_size(window);
        let fallback_warning = (requested != effective.as_ref()).then(|| {
            let reason = format!(
                "Using {effective} because {requested} or one of its required weights is unavailable."
            );
            components::with_tooltip(
                components::warning_indicator(TextRole::Body, palette, window)
                    .id("typeface-fallback-warning")
                    .role(gpui::Role::Image)
                    .aria_label(reason.clone()),
                reason,
                palette,
            )
        });
        self.settings_ui
            .typeface_picker
            .update(cx, |picker, cx| picker.sync(requested, palette, cx));
        let typeface_row = div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(ui_px(M.related))
            .flex_wrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(ui_px(M.tight))
                    .child(TextRole::Body.apply(div()).child("Typeface"))
                    .child(
                        div()
                            .size(warning_slot_size)
                            .flex_shrink_0()
                            .children(fallback_warning),
                    ),
            )
            .child(self.settings_ui.typeface_picker.clone());
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.section / 2.))
            .child(self.theme_gallery(palette, window, cx))
            .child(components::section_separator(palette))
            .child(self.icon_pack_choices(palette, window, cx))
            .child(components::section_separator(palette))
            .child(
                section("Typography")
                    .child(typeface_row)
                    .child(font_size_row),
            )
            .child(components::section_separator(palette))
            .child(
                section("Geometry")
                    .child(ui_zoom_row)
                    .child(preference_row(
                        "Constrain content width",
                        Some("Center content within 960 px at 100% zoom."),
                        content_width_switch,
                        palette,
                    ))
                    .child(preference_group(
                        "Corners",
                        None,
                        self.radius_choices(palette, window, cx),
                        palette,
                    ))
                    .child(corner_radius_row)
                    .child(preference_group(
                        "Interface density",
                        None,
                        self.density_choices(palette, window, cx),
                        palette,
                    )),
            )
            .child(components::section_separator(palette))
            .child(
                section("Motion")
                    .child(preference_row(
                        "Reduce motion",
                        Some("System follows the operating system preference."),
                        components::segmented_selector(motion_choices, palette),
                        palette,
                    ))
                    .child(preference_row(
                        "Animation speed",
                        None,
                        components::segmented_selector(speed_choices, palette),
                        palette,
                    )),
            )
            .child(components::section_separator(palette))
            .child(self.window_appearance_section(palette, window, cx))
    }
}

/// Presentation-only controls retain their subscriptions for the window's lifetime.
pub(super) struct SettingsPresentation {
    pub(super) shortcut_edit: Option<ShortcutEdit>,
    pub(super) shortcut_focus: HashMap<Command, FocusHandle>,
    pub(super) settings_scroll: SmoothScroll,
    pub(super) settings_page: SettingsPage,
    pub(super) theme_scroll: [SmoothScroll; 2],
    pub(super) settings_whole_page_scroll: Rc<Cell<bool>>,
    pub(super) operation_defaults_controls: Option<operation_defaults::OperationDefaultsControls>,
    pub(super) theme_message: Option<String>,
    pub(super) theme_export_id: Option<String>,
    pub(super) theme_remove_id: Option<String>,
    pub(super) output_folder_error: Option<String>,
    pub(super) resolved_output_folder: Option<PathBuf>,
    typeface_picker: gpui::Entity<TypefacePicker>,
    _typeface_subscription: Subscription,
    default_operation_dropdown: gpui::Entity<::ui::dropdown::Dropdown>,
    _default_operation_subscription: Subscription,
    window_size_dropdown: gpui::Entity<::ui::dropdown::Dropdown>,
    window_width_input: gpui::Entity<::ui::text_input::TextInput>,
    window_height_input: gpui::Entity<::ui::text_input::TextInput>,
    _window_preference_subscriptions: [Subscription; 3],
    _window_bounds_subscription: Option<Subscription>,
    window_geometry_save: Option<Task<()>>,
    window_preference_error: Option<String>,
    font_size_input: gpui::Entity<::ui::text_input::TextInput>,
    _font_size_subscription: Subscription,
    ui_zoom_input: gpui::Entity<::ui::text_input::TextInput>,
    _ui_zoom_subscription: Subscription,
    pub(super) corner_radius_slider: gpui::Entity<::ui::slider::Slider>,
    _corner_radius_subscription: Subscription,
    pub(super) window_opacity_slider: gpui::Entity<::ui::slider::Slider>,
    _window_opacity_subscription: Subscription,
    pub(super) contrast_slider: gpui::Entity<::ui::slider::Slider>,
    _contrast_subscription: Subscription,
    pub(super) translucency_focus: FocusHandle,
    pub(super) translucency_dependents_focus: FocusHandle,
}

impl SettingsPresentation {
    pub(super) fn new(
        preferences: &AppSettings,
        window_capabilities: settings::WindowCapabilities,
        window: &mut Window,
        cx: &mut Context<ApolloRoot>,
    ) -> Self {
        let font_size_input = cx.new(|cx| {
            ::ui::text_input::TextInput::new_stepper(
                i16::from(preferences.font_size()),
                "Font size".into(),
                FONT_SIZE_SPEC,
                window,
                cx,
            )
        });
        let font_size_subscription = cx.subscribe_in(
            &font_size_input,
            window,
            |root, _, changed: &::ui::text_input::Changed, window, cx| {
                if let Ok(value) = changed.0.parse::<u8>() {
                    root.set_font_size_preference(value, window, cx);
                }
            },
        );
        let ui_zoom_input = cx.new(|cx| {
            ::ui::text_input::TextInput::new_stepper(
                i16::from(preferences.ui_zoom()),
                "UI zoom".into(),
                UI_ZOOM_SPEC,
                window,
                cx,
            )
        });
        let ui_zoom_subscription = cx.subscribe_in(
            &ui_zoom_input,
            window,
            |root, _, changed: &::ui::text_input::Changed, window, cx| {
                if let Ok(value) = changed.0.parse::<u8>() {
                    root.set_ui_zoom_preference(value, window, cx);
                }
            },
        );
        let corner_radius_slider = cx.new(|cx| {
            ::ui::slider::Slider::new(
                "corner-radius-slider",
                "Corner radius",
                CORNER_RADIUS_SPEC,
                preferences.corner_radius(),
                window,
                cx,
            )
        });
        let corner_radius_subscription = cx.subscribe_in(
            &corner_radius_slider,
            window,
            |root, _, changed: &::ui::slider::SliderChanged, window, cx| {
                root.change_corner_radius(
                    |settings| settings.set_corner_radius(changed.value),
                    changed.settled,
                    window,
                    cx,
                );
            },
        );
        let window_opacity_slider = cx.new(|cx| {
            ::ui::slider::Slider::new(
                "window-opacity-slider",
                "Opacity",
                WINDOW_OPACITY_SPEC,
                preferences.window_opacity(),
                window,
                cx,
            )
        });
        let window_opacity_subscription = cx.subscribe_in(
            &window_opacity_slider,
            window,
            |root, _, changed: &::ui::slider::SliderChanged, window, cx| {
                root.set_window_opacity_preference(changed.value, changed.settled, window, cx);
            },
        );
        let contrast_slider = cx.new(|cx| {
            ::ui::slider::Slider::new(
                "contrast-slider",
                "Increase contrast",
                CONTRAST_SPEC,
                preferences.effective_contrast(window_capabilities).value(),
                window,
                cx,
            )
        });
        let contrast_subscription = cx.subscribe_in(
            &contrast_slider,
            window,
            |root, _, changed: &::ui::slider::SliderChanged, window, cx| {
                root.set_contrast_preference(changed.value, changed.settled, window, cx);
            },
        );
        let typeface_picker = cx.new(TypefacePicker::new);
        let typeface_subscription = cx.subscribe_in(
            &typeface_picker,
            window,
            |root, _, selected: &FamilySelected, window, cx| {
                root.set_typeface_preference(&selected.0, window, cx);
            },
        );
        let default_operation_dropdown = cx.new(|cx| {
            ::ui::dropdown::Dropdown::new(
                "Default operation",
                &DEFAULT_OPERATION_LABELS,
                default_operation_index(preferences.interface.default_operation),
                cx,
            )
        });
        let default_operation_subscription = cx.subscribe_in(
            &default_operation_dropdown,
            window,
            |root, _, selected: &::ui::dropdown::Selected, window, cx| {
                if let Some(&value) = DEFAULT_OPERATIONS.get(selected.0) {
                    root.change_interface(
                        |preferences| preferences.default_operation = value,
                        window,
                        cx,
                    );
                }
            },
        );
        let window_preferences = preferences.interface.window;
        let window_size_dropdown = cx.new(|cx| {
            ::ui::dropdown::Dropdown::new(
                "Default window size",
                &WINDOW_SIZE_LABELS,
                window_size_index(window_preferences.size),
                cx,
            )
        });
        let window_size_subscription = cx.subscribe_in(
            &window_size_dropdown,
            window,
            |root, _, selected: &::ui::dropdown::Selected, window, cx| {
                if let Some(&value) = WINDOW_SIZES.get(selected.0) {
                    root.change_interface(|p| p.window.size = value, window, cx);
                }
            },
        );
        let window_width_input = cx.new(|cx| {
            ::ui::text_input::TextInput::new_stepper(
                window_preferences.custom_width as i16,
                "Window width".into(),
                WINDOW_WIDTH_SPEC,
                window,
                cx,
            )
        });
        let window_height_input = cx.new(|cx| {
            ::ui::text_input::TextInput::new_stepper(
                window_preferences.custom_height as i16,
                "Window height".into(),
                WINDOW_HEIGHT_SPEC,
                window,
                cx,
            )
        });
        let width_subscription = cx.subscribe_in(
            &window_width_input,
            window,
            |root, _, changed: &::ui::text_input::Changed, window, cx| {
                if let Ok(value) = changed.0.parse::<u16>() {
                    root.change_interface(|p| p.window.custom_width = value, window, cx);
                }
            },
        );
        let height_subscription = cx.subscribe_in(
            &window_height_input,
            window,
            |root, _, changed: &::ui::text_input::Changed, window, cx| {
                if let Ok(value) = changed.0.parse::<u16>() {
                    root.change_interface(|p| p.window.custom_height = value, window, cx);
                }
            },
        );
        Self {
            shortcut_edit: None,
            shortcut_focus: Command::ALL
                .into_iter()
                .map(|command| (command, cx.focus_handle().tab_stop(true).tab_index(0)))
                .collect(),
            settings_scroll: SmoothScroll::vertical(cx.entity_id()),
            settings_page: SettingsPage::Appearance,
            theme_scroll: std::array::from_fn(|_| SmoothScroll::horizontal(cx.entity_id())),
            settings_whole_page_scroll: Rc::new(Cell::new(false)),
            operation_defaults_controls: None,
            theme_message: None,
            theme_export_id: None,
            theme_remove_id: None,
            output_folder_error: None,
            resolved_output_folder: None,
            typeface_picker,
            _typeface_subscription: typeface_subscription,
            default_operation_dropdown,
            _default_operation_subscription: default_operation_subscription,
            window_size_dropdown,
            window_width_input,
            window_height_input,
            _window_preference_subscriptions: [
                window_size_subscription,
                width_subscription,
                height_subscription,
            ],
            _window_bounds_subscription: None,
            window_geometry_save: None,
            window_preference_error: None,
            font_size_input,
            _font_size_subscription: font_size_subscription,
            ui_zoom_input,
            _ui_zoom_subscription: ui_zoom_subscription,
            corner_radius_slider,
            _corner_radius_subscription: corner_radius_subscription,
            window_opacity_slider,
            _window_opacity_subscription: window_opacity_subscription,
            contrast_slider,
            _contrast_subscription: contrast_subscription,
            translucency_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            translucency_dependents_focus: cx.focus_handle().tab_stop(false),
        }
    }

    fn close_pickers(&self, cx: &mut Context<ApolloRoot>) {
        self.typeface_picker
            .update(cx, |picker, cx| picker.close(cx));
        self.default_operation_dropdown
            .update(cx, |dropdown, cx| dropdown.close(cx));
        self.window_size_dropdown
            .update(cx, |dropdown, cx| dropdown.close(cx));
    }

    pub(super) fn stop_scroll(&self) {
        self.settings_scroll.stop();
        for scroll in &self.theme_scroll {
            scroll.stop();
        }
    }
}

impl ApolloRoot {
    pub(super) fn enter_settings_presentation(&mut self, cx: &mut Context<Self>) {
        self.reload_themes();
        self.settings_ui.settings_page = SettingsPage::Appearance;
        self.settings_ui.theme_message = None;
        self.settings_ui.settings_scroll = SmoothScroll::vertical(cx.entity_id());
        self.settings_ui.theme_scroll =
            std::array::from_fn(|_| SmoothScroll::horizontal(cx.entity_id()));
        self.settings_ui.settings_whole_page_scroll.set(false);
    }

    pub(super) fn close_inactive_settings_controls(
        &self,
        route: NavigationState,
        cx: &mut Context<Self>,
    ) {
        if !matches!(route, NavigationState::Settings { .. })
            || self.lifecycle.exit != ExitState::Open
        {
            self.settings_ui.close_pickers(cx);
        }
    }

    pub(super) fn render_settings_page(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        match self.settings_ui.settings_page {
            SettingsPage::Appearance => self.settings_surface(palette, window, cx),
            SettingsPage::Interface => self.interface_surface(palette, window, cx),
            SettingsPage::Shortcuts => self.shortcuts_surface(palette, window, cx),
            SettingsPage::Operations => self.operation_defaults_surface(palette, window, cx),
        }
    }

    pub(super) fn install_window_geometry_observer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_ui._window_bounds_subscription =
            Some(cx.observe_window_bounds(window, |root, window, cx| {
                root.schedule_window_geometry_save(window, cx);
            }));
    }

    pub(super) fn settle_startup_window_preferences(
        &mut self,
        placement_error: Option<String>,
        topmost_error: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if topmost_error.is_some() {
            self.core.settings_mut().interface.window.always_on_top = false;
        }
        self.settings_ui.window_preference_error = topmost_error.or(placement_error);
        self.schedule_window_geometry_save(window, cx);
        cx.notify();
    }

    pub(super) fn flush_settings_on_close(&mut self, window: &Window, cx: &App) {
        self.settings_ui.window_geometry_save = None;
        let before = self.core.settings().clone();
        self.capture_window_geometry(window, cx);
        if self.core.settings() != &before {
            self.settings_file.mark_dirty();
        }
        self.persist_settings();
    }

    fn change_interface(
        &mut self,
        change: impl FnOnce(&mut settings::InterfaceSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || !matches!(self.core.navigation(), NavigationState::Settings { .. })
            || self.settings_ui.settings_page != SettingsPage::Interface
        {
            return;
        }
        let before = self.core.settings().clone();
        self.core.settings_mut().update_interface(change);
        let old = before.interface.window;
        let new = self.core.settings().interface.window;
        if old.always_on_top != new.always_on_top {
            match WindowOwner::from_window(window)
                .and_then(|owner| native::set_always_on_top(owner, new.always_on_top))
            {
                Ok(()) => self.settings_ui.window_preference_error = None,
                Err(error) => {
                    self.core.settings_mut().interface.window.always_on_top = old.always_on_top;
                    self.settings_ui.window_preference_error = Some(error);
                }
            }
        }
        if old.remember_geometry != new.remember_geometry {
            self.settings_ui.window_geometry_save = None;
            if new.remember_geometry {
                self.capture_window_geometry(window, cx);
            }
        }
        if self.core.settings() != &before {
            components::apply_help_tooltips(self.core.settings().interface.help_tooltips);
            self.persist_changed_settings(&before);
        }
        cx.notify();
    }

    fn capture_window_geometry(&mut self, window: &Window, cx: &App) {
        if !self.core.settings().interface.window.remember_geometry || window.is_fullscreen() {
            return;
        }
        let Some((monitor, x, y, width, height)) = native::normal_window_bounds(window) else {
            return;
        };
        let Some(display) = cx.find_display(gpui::DisplayId::new(monitor)) else {
            return;
        };
        let Ok(id) = display.uuid() else {
            return;
        };
        let scale = window.scale_factor();
        let work = display.visible_bounds();
        self.core.settings_mut().remember_window(RememberedWindow {
            display: id.to_string(),
            x: (x as f32 / scale - work.origin.x.as_f32()).round() as i32,
            y: (y as f32 / scale - work.origin.y.as_f32()).round() as i32,
            width: (width as f32 / scale).round() as u16,
            height: (height as f32 / scale - title_bar::HEIGHT).round() as u16,
        });
    }

    fn schedule_window_geometry_save(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.core.settings().interface.window.remember_geometry
            || self.lifecycle.exit != ExitState::Open
        {
            return;
        }
        // Replace the pending task on each bounds event; no polling or writes during a drag.
        let timer = cx.background_executor().timer(Duration::from_millis(350));
        self.settings_ui.window_geometry_save = Some(cx.spawn_in(window, async move |root, cx| {
            timer.await;
            let _ = root.update_in(cx, |root, window, cx| {
                let before = root.core.settings().clone();
                root.capture_window_geometry(window, cx);
                let had_error = root.settings_file.error().is_some();
                root.persist_changed_settings(&before);
                if had_error || root.settings_file.error().is_some() {
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn persist_changed_settings(&mut self, before: &AppSettings) {
        if self.core.settings() != before {
            self.settings_file.mark_dirty();
            self.persist_settings();
        }
    }

    pub(super) fn persist_settings(&mut self) {
        let wake = self.lifecycle.wake.clone();
        self.settings_file
            .save(self.core.settings(), settings::settings_path, move || {
                app_core::app::background::notify(&wake);
            });
    }

    pub(super) fn settings_feedback(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        self.settings_file.error().map(|error| {
            let mut feedback = div()
                .flex()
                .flex_col()
                .gap(ui_px(M.related))
                .child(components::inline_message(error.to_owned(), palette));
            if self.settings_file.is_dirty()
                && !self.settings_file.is_pending()
                && !self.intake.is_pending()
            {
                let mut retry =
                    Button::new("retry-settings", "Retry saving preferences", Tone::Standard);
                retry.state = ActionState::Enabled(Box::new(cx.listener(|root, _, _, cx| {
                    root.persist_settings();
                    cx.notify();
                })));
                feedback = feedback.child(retry.render(palette, window));
            }
            feedback
        })
    }
}

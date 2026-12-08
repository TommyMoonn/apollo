//! Settings presentation. Application preferences and native effects remain owned by the root.
use gpui::{
    BoxShadow, Context, Div, Stateful, Window, div, linear_color_stop, linear_gradient, prelude::*,
    relative, rgba, svg,
};

use crate::settings::{
    self, DefaultOperation, HelpTooltips, InterfaceDensity, InterfaceSettings, ReduceMotion,
    StartupView, WindowBackdrop, window::WindowSizePreset,
};
use crate::ui::{
    self,
    components::{self, ActionState, Button, IconRole, Tone},
    design::{
        DensityMetrics, METRICS as M, Palette, RadiusChoice, TextRole, preview_radius_px,
        radius_px, ui_px,
    },
    icons, shell,
};

use super::ApolloRoot;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsPage {
    Appearance,
    Interface,
}

impl SettingsPage {
    const ALL: [Self; 2] = [Self::Appearance, Self::Interface];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Interface => "Interface",
        }
    }

    fn icon(self) -> IconRole {
        match self {
            Self::Appearance => IconRole::Appearance,
            Self::Interface => IconRole::Interface,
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

fn preference_row(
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
pub(super) const DEFAULT_OPERATIONS: [DefaultOperation; 6] = [
    DefaultOperation::AudioMix,
    DefaultOperation::VideoUpscale,
    DefaultOperation::Remux,
    DefaultOperation::AudioExtract,
    DefaultOperation::FrameCapture,
    DefaultOperation::LastUsed,
];
pub(super) const DEFAULT_OPERATION_LABELS: [&str; 6] = [
    "Audio Mix",
    "Upscale",
    "Remux",
    "Audio Extract",
    "Frame Capture",
    "Last used",
];

pub(super) fn default_operation_index(operation: DefaultOperation) -> usize {
    DEFAULT_OPERATIONS
        .iter()
        .position(|value| *value == operation)
        .expect("all default operations have a dropdown option")
}

pub(super) const WINDOW_SIZES: [WindowSizePreset; 4] = [
    WindowSizePreset::Compact,
    WindowSizePreset::Standard,
    WindowSizePreset::Large,
    WindowSizePreset::Custom,
];
pub(super) const WINDOW_SIZE_LABELS: [&str; 4] = [
    "Compact (800 × 540)",
    "Standard (1024 × 640)",
    "Large (1280 × 800)",
    "Custom",
];
pub(super) fn window_size_index(value: WindowSizePreset) -> usize {
    WINDOW_SIZES
        .iter()
        .position(|preset| *preset == value)
        .expect("all window size presets have an option")
}

fn section(label: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(ui_px(M.related))
        .child(components::heading(label))
}

fn percentage_slider(
    slider: &gpui::Entity<ui::slider::Slider>,
    value: u8,
    max_readout: &str,
    window: &Window,
) -> Div {
    let width = components::text_width(window.text_system(), TextRole::Control, max_readout);
    div()
        .flex()
        .items_center()
        .gap(ui_px(M.related))
        .min_w_0()
        .w(ui_px(148. + M.related) + width)
        .max_w_full()
        .child(div().flex_1().min_w_0().child(slider.clone()))
        .child(
            TextRole::Control
                .apply(div())
                .w(width)
                .flex_shrink_0()
                .text_right()
                .relative()
                .top(components::control_text_offset(window))
                .child(format!("{value}%")),
        )
}

const GEOMETRY_CARD_MIN_WIDTH: f32 = 148.;
const GEOMETRY_SAMPLE_HEIGHT: f32 = 108.;

fn preview_stage(palette: Palette) -> Div {
    div()
        .w_full()
        .h(ui_px(GEOMETRY_SAMPLE_HEIGHT))
        .relative()
        .overflow_hidden()
        .rounded(radius_px())
        .bg(rgba(palette.control_hover()))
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

// The desktop and both material samples use the same coordinate space. Only
// Acrylic includes the rear window; Mica samples the wallpaper on its own.
fn preview_wallpaper() -> Div {
    // Two broad, intersecting gradients give the desktop a soft tonal sweep
    // without hard edges or a different scene for each material.
    div()
        .relative()
        .w_full()
        .h_full()
        .bg(linear_gradient(
            135.,
            linear_color_stop(rgba(0x242424ff), 0.),
            linear_color_stop(rgba(0x888888ff), 1.),
        ))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h_full()
                .bg(linear_gradient(
                    35.,
                    linear_color_stop(rgba(0xc8c8c800), 0.),
                    linear_color_stop(rgba(0xc8c8c880), 1.),
                )),
        )
}

fn preview_rear_window(softened: bool) -> Div {
    let window = div()
        .absolute()
        .left(relative(0.025))
        .top(relative(0.035))
        .w(relative(0.52))
        .h(relative(0.66))
        .rounded(ui_px(10.));
    if softened {
        // Match the rear window's geometry and approximate its average tone,
        // using the shadow shader for a diffuse silhouette rather than a live blur pass.
        window.shadow(vec![
            BoxShadow::new(gpui::px(0.), gpui::px(0.), rgba(0xb0b0b0ff).into())
                .blur_radius(ui_px(18.)),
        ])
    } else {
        window
            .shadow(vec![
                BoxShadow::new(gpui::px(0.), ui_px(3.), rgba(0x00000060).into())
                    .blur_radius(ui_px(12.)),
            ])
            .overflow_hidden()
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0xb8b8b8ff), 0.),
                linear_color_stop(rgba(0xa0a0a0ff), 1.),
            ))
            .border(ui_px(M.rule))
            .border_color(rgba(0xffffff30))
            .child(div().h(ui_px(13.)).bg(rgba(0xffffff16)))
    }
}

fn window_preview(
    palette: Palette,
    background: settings::WindowBackground,
    contrast: u8,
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
    let sample_control = |value: &'static str, dropdown: bool| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(ui_px(M.compact))
            .min_h(control_height)
            .px(ui_px(M.compact))
            .rounded(radius_px())
            .border(ui_px(M.rule))
            .border_color(rgba(palette.border()))
            .bg(rgba(palette.control))
            .child(if dropdown {
                TextRole::Control.apply(div()).truncate().child(value)
            } else {
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .truncate()
                    .child(value)
            })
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
        .overflow_hidden()
        .rounded(radius_px())
        .border(ui_px(M.rule))
        .border_color(rgba(palette.border()))
        .bg(rgba(palette.workspace_background(background.opacity)))
        .text_color(rgba(palette.foreground))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(ui_px(M.compact))
                .px(ui_px(M.related))
                .py(ui_px(M.compact))
                .border_b(ui_px(M.rule))
                .border_color(rgba(palette.separator()))
                .child(TextRole::Control.apply(div()).child("Apollo"))
                .child(
                    TextRole::Secondary
                        .apply(div())
                        .text_color(rgba(palette.secondary()))
                        .truncate()
                        .child(label),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .justify_center()
                .gap(ui_px(M.compact))
                .p(ui_px(M.related))
                .child(sample_control("clip.mkv", false))
                .child(sample_control("MP4", true))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(ui_px(M.compact))
                        .child(
                            div()
                                .w(relative(0.34))
                                .h(ui_px(4.))
                                .rounded(radius_px())
                                .bg(rgba(palette.track())),
                        )
                        .child(
                            TextRole::Control
                                .apply(div())
                                .px(ui_px(M.compact))
                                .py(ui_px(M.tight))
                                .rounded(radius_px())
                                .bg(rgba(palette.primary))
                                .text_color(rgba(palette.primary_foreground))
                                .child("Queue"),
                        ),
                ),
        );
    div()
        .id("window-preview")
        .role(gpui::Role::Image)
        .aria_label(description)
        .relative()
        .min_w_0()
        .min_h(ui_px(220.))
        .flex()
        .flex_col()
        .overflow_hidden()
        // The desktop canvas is illustration chrome, not the app window.
        // Keep its corners soft even when the selected app radius is square.
        .rounded(radius_px().max(ui_px(8.)))
        .p(inset)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h_full()
                .child(preview_wallpaper().child(preview_rear_window(false))),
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
                        // the sample window, so the rear silhouette stays aligned.
                        div()
                            .absolute()
                            .top(-inset)
                            .bottom(-inset)
                            .left(-inset)
                            .right(-inset)
                            .child(
                                preview_wallpaper().when(
                                    background.mode == BackgroundMode::Blurred,
                                    |wallpaper| wallpaper.child(preview_rear_window(true)),
                                ),
                            ),
                    )
                })
                .when(background.mode == BackgroundMode::Mica, |surface| {
                    // Mica is a subdued wallpaper-derived material, not a
                    // more heavily blurred image of other windows.
                    surface.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w_full()
                            .h_full()
                            .bg(rgba((palette.background & 0xffffff00) | 0xb8)),
                    )
                })
                .child(sample),
        )
}

fn choice_group(label: &'static str, count: u16, window: &Window) -> Stateful<Div> {
    // Match the shared page inset; switch to equal-width tracks rather than
    // leaving unused space beside fixed-width cards at larger window sizes.
    let available = window.viewport_size().width - ui_px(2. * (M.inset + M.rule));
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
        let requested = self.core.settings.icon_pack();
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
                    pack.variant,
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
        let caps = self.window_capabilities;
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
        .track_focus(&self.translucency_focus)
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
            let opacity = self.core.settings.window_opacity();
            self.window_opacity_slider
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
                    .track_focus(&self.translucency_dependents_focus)
                    .tab_index(0)
                    .tab_stop(false)
                    .flex()
                    .flex_col()
                    .gap(ui_px(M.related))
                    .w_full()
                    .min_w_0()
                    .child(preference_row(
                        "Opacity",
                        None,
                        percentage_slider(&self.window_opacity_slider, opacity, "95%", window),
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
        self.contrast_slider.update(cx, |slider, _| {
            slider.sync(
                contrast,
                self.can_navigate() && !caps.high_contrast,
                palette,
            )
        });
        controls = controls.child(preference_row(
            "Increase contrast",
            caps.high_contrast
                .then_some("Maximum while Windows High Contrast is on."),
            percentage_slider(&self.contrast_slider, contrast, "100%", window),
            palette,
        ));

        // Reserve room for the miniature and a complete preference row. Measure
        // the widest percentage readout at the active font size, rather than
        // switching to a single column at an arbitrary viewport width.
        let available = window.viewport_size().width - ui_px(2. * (M.inset + M.rule));
        let preview_width = available * 0.4;
        let readout_width = components::text_width(window.text_system(), TextRole::Control, "100%");
        let controls_width =
            ui_px(M.header_identity_min_width + 148. + 2. * M.related) + readout_width;
        let wide = preview_width >= ui_px(260.)
            && available - preview_width - ui_px(M.focal) >= controls_width;
        let preview = window_preview(palette, background, contrast);
        // Neither column requests the entire row width in the side-by-side
        // layout. Both stretch to the taller content, without a fixed height.
        let layout = div().flex().w_full().min_w_0().gap(ui_px(M.focal));
        section("Window").child(if wide {
            layout
                .flex_row()
                .items_stretch()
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
        let committed = self.core.settings.corner_radius();
        let draft = self
            .corner_radius_input
            .read(cx)
            .draft_number()
            .and_then(|value| u8::try_from(value).ok())
            .unwrap_or(committed);
        let selected = RadiusChoice::for_radius(committed);
        choice_group("Corner radius", 4, window).children(
            [
                (RadiusChoice::Square, "Square"),
                (RadiusChoice::Soft, "Soft"),
                (RadiusChoice::Rounded, "Rounded"),
                (RadiusChoice::Custom, "Custom"),
            ]
            .map(|(choice, label)| {
                let radius = choice.sample(draft);
                components::preview_choice(
                    format!("corner-choice-{label}"),
                    label,
                    &format!("{radius} px"),
                    corner_sample(radius, palette),
                    selected == choice,
                    Some(Box::new(cx.listener(move |root, _, window, cx| {
                        if let Some(radius) = choice.preset() {
                            root.set_corner_radius_preference(radius, window, cx);
                        } else {
                            let focus = root.corner_radius_input.read(cx).focus_handle();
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
                (InterfaceDensity::Compact, "Compact", "Less space"),
                (InterfaceDensity::Standard, "Standard", "Default spacing"),
                (InterfaceDensity::Comfortable, "Comfortable", "More space"),
            ]
            .map(|(density, label, description)| {
                components::preview_choice(
                    format!("density-choice-{label}"),
                    label,
                    description,
                    density_sample(density, palette),
                    self.core.settings.interface_density() == density,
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
        let padding = ui_px(2. * M.rule);
        let border = ui_px(M.rule);
        let available = window.viewport_size().width - ui_px(2. * (M.inset + M.rule));
        let named_width = SettingsPage::ALL
            .iter()
            .map(|page| {
                Button::new(page.label(), page.label(), Tone::Quiet)
                    .measured_width_with(window.text_system(), Some(page.icon()))
            })
            .fold(gpui::px(0.), |sum, width| sum + width);
        let clearance = Button::new("settings-tab", "Appearance", Tone::Quiet).minimum_height()
            + 2. * (padding + border)
            + ui_px(M.tight);
        let show_names = named_width + ui_px(M.tight) + 2. * (padding + border) <= available;
        let tabs = SettingsPage::ALL.map(|page| {
            let selected = self.settings_page == page;
            let mut button = Button::new(page.label(), page.label(), Tone::Quiet);
            if self.can_navigate() {
                let click = Box::new(cx.listener(move |root, _, window, cx| {
                    if root.can_navigate() {
                        root.typeface_picker
                            .update(cx, |picker, cx| picker.close(cx));
                        root.default_operation_dropdown
                            .update(cx, |dropdown, cx| dropdown.close(cx));
                        root.window_size_dropdown
                            .update(cx, |dropdown, cx| dropdown.close(cx));
                        if root.settings_page == SettingsPage::Appearance
                            && page != root.settings_page
                        {
                            root.cancel_appearance_drags(cx);
                            root.persist_settings();
                            for scroll in &root.theme_scroll {
                                scroll.stop();
                            }
                        }
                        root.settings_page = page;
                        root.settings_scroll.jump(0.);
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
            tab.role(gpui::Role::Tab).aria_selected(selected)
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
        let prefs = self.core.settings.interface.window;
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
        self.window_size_dropdown.update(cx, |dropdown, cx| {
            dropdown.sync(window_size_index(prefs.size), enabled, palette, cx)
        });
        let custom = prefs.size == WindowSizePreset::Custom;
        self.window_width_input.update(cx, |input, _| {
            input.sync_number(
                prefs.custom_width as i16,
                enabled && custom,
                palette,
                window,
            )
        });
        self.window_height_input.update(cx, |input, _| {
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
                self.window_size_dropdown.clone(),
                palette,
            ))
            .children(custom.then(|| {
                preference_row(
                    "Custom width (px)",
                    None,
                    self.window_width_input.clone(),
                    palette,
                )
            }))
            .children(custom.then(|| {
                preference_row(
                    "Custom height (px)",
                    None,
                    self.window_height_input.clone(),
                    palette,
                )
            }))
            .child(preference_row("Always on top", None, topmost, palette))
            .children(
                self.window_preference_error
                    .as_ref()
                    .map(|error| components::inline_message(error.clone(), palette)),
            )
    }

    pub(super) fn interface_surface(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let preferences = self.core.settings.interface;
        let mut reset = Button::new("reset-interface", "Reset interface", Tone::Standard);
        if self.can_navigate() && preferences != InterfaceSettings::default() {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.change_interface(
                    |preferences| *preferences = InterfaceSettings::default(),
                    window,
                    cx,
                );
            })));
        }
        let startup = self.interface_choices(
            "startup-view",
            [(StartupView::Home, "Home"), (StartupView::Queue, "Queue")],
            preferences.startup_view,
            |p, value| p.startup_view = value,
            (palette, window),
            cx,
        );
        self.default_operation_dropdown.update(cx, |dropdown, cx| {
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
            .gap(ui_px(M.section))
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
                        self.default_operation_dropdown.clone(),
                        palette,
                    )),
            )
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
            .child(self.window_preferences_section(palette, window, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(reset.render(palette, window)),
            )
    }

    pub(super) fn settings_surface(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut reset = Button::new("reset-appearance", "Reset appearance", Tone::Standard);
        if !self.core.settings.appearance_is_default() {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.reset_appearance(window, cx);
            })));
        }

        let unit_width = components::text_width(window.text_system(), TextRole::Control, "px").max(
            components::text_width(window.text_system(), TextRole::Control, "%"),
        );
        let numeric_row = |label: &'static str,
                           value: u8,
                           spec: ui::number::NumberSpec,
                           enabled: bool,
                           input: &gpui::Entity<ui::text_input::TextInput>,
                           cx: &mut Context<Self>| {
            input.update(cx, |input, _| {
                input.sync_number(i16::from(value), enabled, palette, window);
            });
            let unit_separator = if spec.unit == "%" { "" } else { " " };
            div()
                .flex()
                .flex_wrap()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(ui_px(M.related))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(ui_px(M.compact))
                        .child(TextRole::Body.apply(div()).child(label))
                        .child(
                            TextRole::Body
                                .apply(div())
                                .text_color(rgba(palette.secondary()))
                                .child(format!(
                                    "({}–{}{unit_separator}{})",
                                    spec.minimum, spec.maximum, spec.unit
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(ui_px(M.tight))
                        .child(input.clone())
                        .child(
                            TextRole::Control
                                .apply(div())
                                .w(unit_width)
                                .flex_shrink_0()
                                .relative()
                                .top(components::control_text_offset(window))
                                .text_color(rgba(palette.secondary()))
                                .child(spec.unit),
                        ),
                )
        };
        let font_size_row = numeric_row(
            "Font size",
            self.core.settings.font_size(),
            ui::number::FONT_SIZE_SPEC,
            true,
            &self.font_size_input,
            cx,
        );
        let ui_zoom_row = numeric_row(
            "UI zoom",
            self.core.settings.ui_zoom(),
            ui::number::UI_ZOOM_SPEC,
            true,
            &self.ui_zoom_input,
            cx,
        );
        let corner_radius_row = numeric_row(
            "Corner radius",
            self.core.settings.corner_radius(),
            ui::number::CORNER_RADIUS_SPEC,
            true,
            &self.corner_radius_input,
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
            let selected = self.core.settings.reduce_motion() == preference;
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
            let selected = self.core.settings.animation_speed() == speed;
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
        let motion_row = |label: &'static str, choices: gpui::Div| {
            div()
                .flex()
                .flex_wrap()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(ui_px(M.related))
                .child(TextRole::Body.apply(div()).child(label))
                .child(choices)
        };
        let requested = self.core.settings.typeface();
        let effective = ui::design::effective_typeface();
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
        self.typeface_picker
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
            .child(self.typeface_picker.clone());
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.section))
            .child(components::section_header(
                "Appearance",
                [reset.render(palette, window)],
            ))
            .child(self.theme_gallery(palette, window, cx))
            .child(self.icon_pack_choices(palette, window, cx))
            .child(
                section("Typography")
                    .child(typeface_row)
                    .child(font_size_row),
            )
            .child(
                section("Geometry")
                    .child(ui_zoom_row)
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
            .child(
                section("Motion")
                    .child(motion_row(
                        "Reduce motion",
                        components::segmented_selector(motion_choices, palette),
                    ))
                    .child(motion_row(
                        "Animation speed",
                        components::segmented_selector(speed_choices, palette),
                    )),
            )
            .child(self.window_appearance_section(palette, window, cx))
    }
}

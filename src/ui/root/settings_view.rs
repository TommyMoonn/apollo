//! Settings presentation. Application preferences and native effects remain owned by the root.
use gpui::{Context, Div, Stateful, Window, div, prelude::*, relative, rgba, svg};

use crate::settings::{self, InterfaceDensity, ReduceMotion, SurfaceTreatment};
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

fn section(label: &'static str) -> Div {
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

const SURFACE_PREVIEW_OPACITY: u8 = 80;

fn surface_sample(base: Palette, treatment: SurfaceTreatment) -> Div {
    let palette = base.for_surface_treatment(treatment, SURFACE_PREVIEW_OPACITY);
    // An illustrative split backdrop stays identical across all three cards.
    // Paint the real workspace backing over it, then the resolved controls.
    div()
        .w_full()
        .h(ui_px(GEOMETRY_SAMPLE_HEIGHT))
        .relative()
        .overflow_hidden()
        .rounded(radius_px())
        .bg(rgba(base.background))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(relative(0.5))
                .bg(rgba(base.foreground)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(rgba(palette.workspace_background(SURFACE_PREVIEW_OPACITY)))
                .flex()
                .flex_col()
                .justify_center()
                .gap(ui_px(M.tight))
                .px(ui_px(M.related))
                .children(
                    [(palette.control, false), (palette.control_hover(), true)].map(
                        |(fill, dropdown)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(ui_px(24.))
                                .px(ui_px(M.tight))
                                .rounded(radius_px())
                                .border(ui_px(M.rule))
                                .border_color(rgba(palette.border()))
                                .bg(rgba(fill))
                                .child(
                                    div()
                                        .w(relative(0.46))
                                        .h(ui_px(4.))
                                        .rounded(radius_px())
                                        .bg(rgba(palette.foreground)),
                                )
                                .when(dropdown, |control| {
                                    control.child(
                                        svg()
                                            .path(IconRole::Expand.path())
                                            .size(ui_px(12.))
                                            .flex_shrink_0()
                                            .text_color(rgba(palette.foreground)),
                                    )
                                })
                        },
                    ),
                ),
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
        section("Icons")
            .child(cards)
            .children((requested != selected).then(|| {
                components::inline_message(
                    "The saved icon pack is unavailable. Using Lucide.",
                    palette,
                )
            }))
    }

    fn surface_treatment_choices(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let base = self
            .themes
            .effective(
                self.core.settings.theme(),
                window.appearance() == gpui::WindowAppearance::Light,
            )
            .palette;
        choice_group("Surface treatment", 3, window).children(
            [
                (SurfaceTreatment::Solid, "Solid", "Opaque controls"),
                (SurfaceTreatment::Tinted, "Tinted", "Default treatment"),
                (SurfaceTreatment::Glass, "Glass", "More translucent"),
            ]
            .map(|(treatment, label, description)| {
                components::preview_choice(
                    format!("surface-treatment-{label}"),
                    label,
                    description,
                    surface_sample(base, treatment),
                    self.core.settings.surface_treatment() == treatment,
                    Some(Box::new(cx.listener(move |root, _, window, cx| {
                        root.set_surface_treatment_preference(treatment, window, cx);
                    }))),
                    palette,
                )
                .w_full()
            }),
        )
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
        let mut appearance = Button::new("settings-tab-appearance", "Appearance", Tone::Quiet);
        appearance.state = ActionState::Selected(Box::new(cx.listener(|root, _, window, cx| {
            if root.can_navigate() {
                root.typeface_picker
                    .update(cx, |picker, cx| picker.close(cx));
                root.settings_scroll.jump(0.);
                window.refresh();
                cx.notify();
            }
        })));
        let padding = ui_px(2. * M.rule);
        let border = ui_px(M.rule);
        let available = window.viewport_size().width - ui_px(2. * (M.inset + M.rule));
        let named_width =
            appearance.measured_width_with(window.text_system(), Some(IconRole::Appearance));
        let clearance = appearance.minimum_height() + 2. * (padding + border) + ui_px(M.tight);
        let tab = if named_width + 2. * (padding + border) <= available {
            appearance.render_leading_icon(IconRole::Appearance, palette, window)
        } else {
            appearance.render_icon(IconRole::Appearance, palette, window)
        }
        .role(gpui::Role::Tab)
        .aria_selected(true);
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
            .child(tab);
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
        let opacity = self.window_background().opacity;
        self.window_opacity_slider.update(cx, |slider, _| {
            slider.sync(opacity, self.background_effects_available, palette);
        });
        let opacity_width = components::text_width(window.text_system(), TextRole::Control, "100%");
        let window_opacity_row = div()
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
                    .child(TextRole::Body.apply(div()).child("Window opacity"))
                    .child(
                        TextRole::Body
                            .apply(div())
                            .text_color(rgba(palette.secondary()))
                            .child(format!(
                                "({}–{}%)",
                                settings::MIN_WINDOW_OPACITY,
                                settings::MAX_WINDOW_OPACITY
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(ui_px(M.related))
                    .min_w_0()
                    .w(ui_px(148. + M.related) + opacity_width)
                    .max_w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.window_opacity_slider.clone()),
                    )
                    .child(
                        TextRole::Control
                            .apply(div())
                            .w(opacity_width)
                            .flex_shrink_0()
                            .text_right()
                            .relative()
                            .top(components::control_text_offset(window))
                            .child(format!("{opacity}%")),
                    ),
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
            .child(section("Typography").child(typeface_row).child(font_size_row))
            .child(section("Geometry")
                .child(ui_zoom_row)
                .child(TextRole::Body.apply(div()).child("Corners"))
                .child(self.radius_choices(palette, window, cx))
                .child(corner_radius_row)
                .child(TextRole::Body.apply(div()).child("Interface density"))
                .child(self.density_choices(palette, window, cx)))
            .child(section("Motion")
                .child(motion_row("Reduce motion", components::segmented_selector(motion_choices, palette)))
                .child(motion_row("Animation speed", components::segmented_selector(speed_choices, palette))))
            .child(section("Window")
                .child(TextRole::Body.apply(div()).child("Surface treatment"))
                .child(self.surface_treatment_choices(palette, window, cx))
                .child(components::inline_message(format!("Previews at {SURFACE_PREVIEW_OPACITY}% window opacity."), palette))
                .child(window_opacity_row)
                .children((self.background_effects_available && opacity == settings::MAX_WINDOW_OPACITY).then(|| components::inline_message(
                    "Translucent surfaces are inactive at 100% window opacity.", palette)))
                .children((!self.background_effects_available).then(|| components::inline_message(
                    "Window opacity is unavailable with DirectComposition disabled. The window remains opaque.", palette))))
    }
}

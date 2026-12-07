//! Settings presentation. Application preferences and native effects remain owned by the root.
use gpui::{Context, Div, Stateful, Window, div, prelude::*, px, rgba};

use crate::settings::{self, InterfaceDensity, ReduceMotion};
use crate::ui::{
    self,
    components::{self, ActionIcon, ActionState, Button, Tone},
    design::{
        DensityMetrics, METRICS as M, Palette, RadiusChoice, TextRole, preview_radius_px,
        radius_px, ui_px,
    },
    shell,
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

const GEOMETRY_CARD_WIDTH: f32 = 150.;
const GEOMETRY_SAMPLE_HEIGHT: f32 = 108.;

fn corner_sample(radius: u8, palette: Palette) -> Div {
    let radius = preview_radius_px(radius);
    div()
        .h(ui_px(GEOMETRY_SAMPLE_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .mx(ui_px(M.tight))
                .p(ui_px(M.related))
                .flex()
                .flex_col()
                .gap(ui_px(M.compact))
                .rounded(radius)
                .border(ui_px(M.rule))
                .border_color(rgba(palette.border()))
                .bg(rgba(palette.background))
                .child(
                    div()
                        .h(ui_px(24.))
                        .w_full()
                        .rounded(radius)
                        .border(ui_px(M.rule))
                        .border_color(rgba(palette.border()))
                        .bg(rgba(palette.control)),
                )
                .child(
                    div()
                        .h(ui_px(24.))
                        .w(ui_px(60.))
                        .rounded(radius)
                        .bg(rgba(palette.primary)),
                ),
        )
}

fn density_sample(density: InterfaceDensity, palette: Palette) -> Div {
    let metrics = DensityMetrics::for_density(density);
    div()
        .h(ui_px(GEOMETRY_SAMPLE_HEIGHT))
        .w_full()
        .flex()
        .flex_col()
        .justify_center()
        .gap(ui_px(metrics.row_gap))
        .children((0..3).map(|_| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(ui_px(M.compact))
                .px(ui_px(M.compact))
                .py(ui_px(metrics.track_padding / 2.))
                .rounded(radius_px())
                .bg(rgba(palette.background))
                .child(
                    div()
                        .w(ui_px(48.))
                        .h(ui_px(3.))
                        .bg(rgba(palette.secondary())),
                )
                .child(
                    div()
                        .w(ui_px(20.))
                        .h(ui_px(10.))
                        .rounded(radius_px())
                        .bg(rgba(palette.control_hover())),
                )
        }))
}

fn choice_group(label: &'static str) -> Stateful<Div> {
    div()
        .id(label)
        .role(gpui::Role::RadioGroup)
        .aria_label(label)
        .flex()
        .flex_wrap()
        .w_full()
        .min_w_0()
        .gap(ui_px(M.compact))
}

impl ApolloRoot {
    fn radius_choices(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let committed = self.core.settings.corner_radius();
        let draft = self
            .corner_radius_input
            .read(cx)
            .draft_number()
            .and_then(|value| u8::try_from(value).ok())
            .unwrap_or(committed);
        let selected = RadiusChoice::for_radius(committed);
        choice_group("Corner radius").children(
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
                .w(ui_px(GEOMETRY_CARD_WIDTH))
            }),
        )
    }

    fn density_choices(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        choice_group("Interface density").children(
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
                .w(ui_px(GEOMETRY_CARD_WIDTH))
            }),
        )
    }

    pub(super) fn settings_header(
        &self,
        back: Stateful<Div>,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut appearance = Button::new("settings-tab-appearance", "Appearance", Tone::Quiet);
        // Only implemented categories appear here. Activating the current tab
        // explicitly returns to its top; background rerenders retain the offset.
        appearance.state = ActionState::Selected(Box::new(cx.listener(|root, _, window, cx| {
            if root.can_navigate() {
                root.typeface_picker
                    .update(cx, |picker, cx| picker.close(cx));
                root.settings_scroll.set_offset(gpui::point(px(0.), px(0.)));
                window.refresh();
                cx.notify();
            }
        })));
        let available = window.viewport_size().width - ui_px(2. * (M.inset + M.rule + 3.));
        let named = appearance.measured_width_with(window.text_system(), Some(ActionIcon::Palette))
            <= available;
        let tab = if named {
            appearance.render_leading_icon(ActionIcon::Palette, palette, window)
        } else {
            appearance.render_icon(ActionIcon::Palette, palette, window)
        }
        .role(gpui::Role::Tab)
        .aria_selected(true);
        let tabs = div()
            .id("settings-tabs")
            .role(gpui::Role::TabList)
            .aria_label("Settings categories")
            .child(components::segmented_selector([tab], palette));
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
            Some(div().flex().w_full().min_w_0().justify_center().child(tabs)),
            palette,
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
            .child(section("Typography").child(typeface_row).child(font_size_row))
            .child(section("Geometry")
                .child(ui_zoom_row)
                .child(TextRole::Body.apply(div()).child("Corners"))
                .child(self.radius_choices(palette, cx))
                .child(corner_radius_row)
                .child(TextRole::Body.apply(div()).child("Interface density"))
                .child(self.density_choices(palette, cx)))
            .child(section("Motion")
                .child(motion_row("Reduce motion", components::segmented_selector(motion_choices, palette)))
                .child(motion_row("Animation speed", components::segmented_selector(speed_choices, palette))))
            .child(section("Window")
                .child(window_opacity_row)
                .children((!self.background_effects_available).then(|| components::inline_message(
                    "Window opacity is unavailable with DirectComposition disabled. The window remains opaque.", palette))))
    }
}

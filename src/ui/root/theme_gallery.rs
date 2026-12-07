//! Local theme actions and palette-driven miniature previews.
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Context, Div, Pixels, ScrollHandle, SharedString, Window, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, rgba,
};

use crate::{
    app::{
        NavigationState,
        dialogs::{
            DialogOutcome, DialogTarget, FileDialogCompletion, FileDialogRequest, OutputFormat,
            SaveDialogOptions,
        },
    },
    native,
    settings::{self, ThemePolarity, ThemePreference},
    ui::{
        components::{self, ActionIcon, ActionState, Button, Tone},
        design::{
            METRICS as M, Palette, TextRole, effective_motion, radius_px, themes::ResolvedThemes,
            ui_px,
        },
    },
};

use super::{ApolloRoot, native_window_appearance};

#[derive(Default)]
pub(super) struct ThemeCarousel {
    handle: ScrollHandle,
    animation: Option<Rc<ScrollMotion>>,
}

struct ScrollMotion {
    from: Pixels,
    target: Pixels,
    started: Instant,
    duration: Duration,
}

impl ThemeCarousel {
    fn edges(handle: &ScrollHandle) -> (bool, bool) {
        let offset = handle.offset().x;
        let maximum = handle.max_offset().x;
        (offset < -px(0.5), -offset < maximum - px(0.5))
    }

    fn destination(&self) -> Pixels {
        self.animation
            .as_ref()
            .map_or_else(|| self.handle.offset().x, |motion| motion.target)
    }
}

// Paint-only hint: do not occlude mouse or scroll events on the cards beneath it.
fn edge_fade(left: bool, palette: Palette) -> Div {
    let color = rgba(palette.background);
    let fade = linear_gradient(
        if left { 90. } else { 270. },
        linear_color_stop(color, 0.),
        linear_color_stop(color.alpha(0.), 1.),
    );
    let edge = div().absolute().top_0().bottom_0().w(ui_px(32.)).bg(fade);
    if left { edge.left_0() } else { edge.right_0() }
}

fn polarity_label(polarity: ThemePolarity) -> &'static str {
    match polarity {
        ThemePolarity::Dark => "Dark",
        ThemePolarity::Light => "Light",
    }
}

/// A compact Apollo workspace, drawn from the candidate's actual opaque palette.
/// No nested live controls, screenshots, or independent color constants.
fn miniature(palette: Palette) -> Div {
    let line = |width: f32, color| {
        div()
            .w(ui_px(width))
            .max_w_full()
            .h(ui_px(4.))
            .rounded(radius_px())
            .bg(rgba(color))
    };
    let tab = |selected| {
        div()
            .flex_1()
            .min_w_0()
            .h(ui_px(11.))
            .rounded(radius_px())
            .border(ui_px(M.rule))
            .border_color(rgba(if selected {
                palette.foreground
            } else {
                palette.border()
            }))
            .bg(rgba(if selected {
                palette.control_pressed()
            } else {
                palette.control
            }))
    };
    div()
        .w_full()
        .min_w_0()
        .h(ui_px(132.))
        .overflow_hidden()
        .rounded(radius_px())
        .border(ui_px(M.rule))
        .border_color(rgba(palette.border()))
        .bg(rgba(palette.background))
        .flex()
        .flex_col()
        .gap(ui_px(5.))
        .p(ui_px(7.))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(ui_px(4.))
                .children((0..4).map(|_| line(6., palette.secondary()))),
        )
        .child(components::separator(palette))
        .child(line(66., palette.foreground))
        .child(
            div()
                .flex()
                .gap(ui_px(3.))
                .children((0..5).map(|i| tab(i == 0))),
        )
        .children((0..3).map(|_| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(ui_px(3.))
                .h(ui_px(12.))
                .rounded(radius_px())
                .bg(rgba(palette.control))
                .px(ui_px(3.))
                .child(line(32., palette.secondary()))
                .child(line(14., palette.foreground))
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(ui_px(5.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(ui_px(4.))
                        .bg(rgba(palette.track()))
                        .child(
                            div()
                                .w(gpui::relative(0.6))
                                .h_full()
                                .bg(rgba(palette.progress)),
                        ),
                )
                .child(
                    div()
                        .w(ui_px(37.))
                        .h(ui_px(10.))
                        .rounded(radius_px())
                        .bg(rgba(palette.primary))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(line(18., palette.primary_foreground)),
                ),
        )
}

impl ApolloRoot {
    fn scroll_theme_gallery(
        &mut self,
        index: usize,
        direction: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_manage_themes() {
            return;
        }
        let carousel = &mut self.theme_scroll[index];
        let from = carousel.handle.offset().x;
        let step = carousel.handle.bounds().size.width * 0.75;
        let target = (carousel.destination() - step * direction)
            .clamp(-carousel.handle.max_offset().x, px(0.));
        if carousel.animation.is_some() && target == carousel.destination() {
            return;
        }
        let duration = Duration::from_millis(effective_motion().detail_ms);
        if duration.is_zero() || from == target {
            carousel.animation = None;
            carousel.handle.set_offset(point(target, px(0.)));
            window.refresh();
            cx.notify();
            return;
        }
        let motion = Rc::new(ScrollMotion {
            from,
            target,
            started: Instant::now(),
            duration,
        });
        carousel.animation = Some(motion.clone());
        cx.on_next_frame(window, move |root, window, cx| {
            root.advance_theme_scroll(index, motion, window, cx)
        });
    }

    fn advance_theme_scroll(
        &mut self,
        index: usize,
        motion: Rc<ScrollMotion>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let enabled = self.can_manage_themes();
        let carousel = &mut self.theme_scroll[index];
        // A new arrow press, a native scroll, or leaving Settings supersedes the old motion.
        if !carousel
            .animation
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, &motion))
        {
            return;
        }
        if !enabled {
            carousel.animation = None;
            return;
        }
        let progress = if effective_motion().detail_ms == 0 {
            1.
        } else {
            (motion.started.elapsed().as_secs_f32() / motion.duration.as_secs_f32()).min(1.)
        };
        let eased = 1. - (1. - progress).powi(3);
        let target = motion.target.clamp(-carousel.handle.max_offset().x, px(0.));
        let offset = (motion.from + (target - motion.from) * eased)
            .clamp(-carousel.handle.max_offset().x, px(0.));
        carousel.handle.set_offset(point(offset, px(0.)));
        if progress >= 1. {
            carousel.animation = None;
        } else {
            cx.on_next_frame(window, move |root, window, cx| {
                root.advance_theme_scroll(index, motion, window, cx)
            });
        }
        cx.notify();
    }

    pub(super) fn reload_themes(&mut self) {
        if self.settings_path.is_none() {
            self.settings_path = settings::settings_path().ok();
        }
        self.themes = ResolvedThemes::load(&self.core.settings, self.settings_path.as_deref());
    }

    fn can_manage_themes(&self) -> bool {
        self.can_navigate() && matches!(self.core.navigation(), NavigationState::Settings { .. })
    }

    fn choose_theme(&mut self, id: &str, polarity: ThemePolarity, cx: &mut Context<Self>) {
        if !self.can_manage_themes() {
            return;
        }
        let before = self.core.settings.clone();
        if !self.themes.select(&mut self.core.settings, id, polarity) {
            return;
        }
        cx.set_window_appearance(native_window_appearance(self.core.settings.theme()));
        self.persist_changed_settings(&before);
        self.theme_message = None;
        cx.notify();
    }

    fn import_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_manage_themes() {
            return;
        }
        self.start_file_dialog(FileDialogRequest::OpenTheme, window, cx);
    }

    fn export_theme(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_manage_themes() {
            return;
        }
        let file_name = format!("{id}.json").into();
        self.theme_export_id = Some(id);
        self.start_file_dialog(
            FileDialogRequest::SaveOutput {
                target: DialogTarget::ThemeExport,
                options: SaveDialogOptions {
                    initial_directory: None,
                    file_name,
                    format: OutputFormat::Json,
                },
            },
            window,
            cx,
        );
    }

    pub(super) fn settle_theme_dialog(&mut self, completion: FileDialogCompletion) {
        let export = self.theme_export_id.take();
        // The shared dialog owner blocks navigation until settlement. Source
        // inspection may still update Settings' retained return origin; that
        // must not invalidate an unrelated theme selection.
        if !matches!(self.core.navigation(), NavigationState::Settings { .. }) {
            return;
        }
        let result = match (completion.target, completion.outcome) {
            (_, DialogOutcome::Cancelled) => return,
            (_, DialogOutcome::Failed(error)) => Err(error),
            (DialogTarget::ThemeImport, DialogOutcome::Selected(path)) => {
                self.themes.import(&path).map(|id| {
                    self.reload_themes();
                    format!("Imported '{id}'. Choose its variant below.")
                })
            }
            (DialogTarget::ThemeExport, DialogOutcome::Selected(path)) => export
                .ok_or_else(|| "No theme was selected for export.".to_owned())
                .and_then(|id| {
                    self.themes
                        .export(&id, &path)
                        .map(|()| format!("Exported '{id}'."))
                }),
            _ => Err("Unexpected theme file selection.".into()),
        };
        self.theme_message =
            Some(result.unwrap_or_else(|error| format!("Theme action failed: {error}")));
    }

    fn reveal_themes(&mut self, cx: &mut Context<Self>) {
        if !self.can_manage_themes() {
            return;
        }
        let result = self
            .themes
            .ensure_directory()
            .and_then(|path| native::open_directory(path).map_err(|e| e.to_string()));
        self.theme_message = result
            .err()
            .map(|error| format!("Could not open themes folder: {error}"));
        cx.notify();
    }

    fn confirm_theme_removal(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_manage_themes()
            || !self
                .themes
                .entries()
                .iter()
                .any(|entry| entry.id == id && !entry.is_bundled())
        {
            return;
        }
        self.previous_focus = window.focused(cx);
        self.theme_remove_id = Some(id);
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    pub(super) fn resolve_theme_removal(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.theme_remove_id.take() else {
            return;
        };
        if confirmed {
            let result = self.themes.remove(&id);
            self.reload_themes();
            self.theme_message = Some(match result {
                Ok(()) => format!(
                    "Removed '{id}'. Any assigned slot uses its built-in fallback until reassigned."
                ),
                Err(error) => format!("Could not remove theme: {error}"),
            });
        }
        let previous = self.previous_focus.take();
        window.focus(
            &if confirmed {
                self.focus.clone()
            } else {
                previous.unwrap_or_else(|| self.focus.clone())
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn theme_removal_view(
        &self,
        id: &str,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let mut cancel = Button::new("theme-remove-cancel", "Cancel", Tone::Standard);
        cancel.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_theme_removal(false, window, cx)
            })));
        let mut remove = Button::new("theme-remove-confirm", "Remove theme", Tone::Primary);
        remove.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_theme_removal(true, window, cx)
            })));
        self.confirmation_modal.render("Remove theme?", &format!("Remove the installed theme '{id}'? Assigned variants fall back to Apollo. Original imported files are not removed."), cancel, remove, palette, window)
    }

    pub(super) fn theme_gallery(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let enabled = self.can_manage_themes();
        let mut gallery = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related));
        let mut import = Button::new("import-theme", "Import theme", Tone::Standard);
        let mut reveal = Button::new("open-themes-folder", "Open themes folder", Tone::Standard);
        let mut reload = Button::new("reload-themes", "Reload", Tone::Standard);
        if enabled {
            import.state = ActionState::Enabled(Box::new(
                cx.listener(|root, _, window, cx| root.import_theme(window, cx)),
            ));
            reveal.state = ActionState::Enabled(Box::new(
                cx.listener(|root, _, _, cx| root.reveal_themes(cx)),
            ));
            reload.state = ActionState::Enabled(Box::new(cx.listener(|root, _, _, cx| {
                root.reload_themes();
                root.theme_message = None;
                cx.notify();
            })));
        }
        gallery = gallery
            .child(components::section_header(
                "Theme",
                [
                    import.render(palette, window),
                    reveal.render(palette, window),
                    reload.render(palette, window),
                ],
            ))
            .children(
                self.theme_message
                    .as_ref()
                    .map(|message| components::inline_message(message.clone(), palette)),
            )
            .children(
                self.themes
                    .warnings
                    .iter()
                    .map(|warning| components::inline_message(warning.clone(), palette)),
            );
        let active_mode = self.core.settings.theme();
        let follows_system = active_mode == ThemePreference::System;
        let system_switch = components::toggle_switch(
            "theme-system",
            "Follow system appearance",
            follows_system,
            if enabled {
                Some(Box::new(cx.listener(|root, _, window, cx| {
                    if root.can_manage_themes() {
                        let mode = if root.core.settings.theme() == ThemePreference::System {
                            match ThemePreference::System
                                .polarity(window.appearance() == gpui::WindowAppearance::Light)
                            {
                                ThemePolarity::Dark => ThemePreference::Dark,
                                ThemePolarity::Light => ThemePreference::Light,
                            }
                        } else {
                            ThemePreference::System
                        };
                        root.set_theme_preference(mode, cx);
                    }
                })))
            } else {
                None
            },
            palette,
        );
        gallery = gallery.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(ui_px(M.compact))
                .child(
                    TextRole::Body
                        .apply(div())
                        .child("Follow system appearance"),
                )
                .child(system_switch),
        );
        let mut choices = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related));
        for (index, polarity) in [ThemePolarity::Dark, ThemePolarity::Light]
            .into_iter()
            .enumerate()
        {
            let label = polarity_label(polarity);
            let selected_id = self.core.settings.theme_id(polarity);
            let mode = match polarity {
                ThemePolarity::Dark => ThemePreference::Dark,
                ThemePolarity::Light => ThemePreference::Light,
            };
            let resolved = self.themes.effective(mode, false);
            let cards: Vec<_> = self
                .themes
                .entries()
                .iter()
                .filter_map(|entry| {
                    let candidate = entry.palette(polarity)?;
                    let id = entry.id.clone();
                    let title = if id == settings::BUILTIN_THEME_ID {
                        format!("Apollo {label}")
                    } else {
                        entry.name.clone()
                    };
                    let key = SharedString::from(format!("theme-{label}-{id}"));
                    let description = if entry.is_bundled() {
                        "Built-in"
                    } else {
                        id.as_str()
                    };
                    let preferred = selected_id == id;
                    let selected = preferred && (follows_system || active_mode == mode);
                    let description = if selected {
                        format!("{description} · Selected")
                    } else if preferred {
                        format!("{description} · System preference")
                    } else {
                        description.to_owned()
                    };
                    let click_id = id.clone();
                    Some(components::preview_choice(
                        key,
                        &title,
                        &description,
                        miniature(candidate),
                        selected,
                        enabled.then(|| {
                            Box::new(cx.listener(move |root, _, _, cx| {
                                root.choose_theme(&click_id, polarity, cx)
                            })) as _
                        }),
                        palette,
                    ))
                })
                .collect();
            let carousel = &self.theme_scroll[index];
            let handle = &carousel.handle;
            let (can_previous, can_next) = ThemeCarousel::edges(handle);
            let overflow = handle.max_offset().x > px(0.5);
            let destination = carousel.destination();
            let mut row = div().relative().w_full().min_w_0().child(
                div()
                    .on_children_prepainted({
                        let handle = handle.clone();
                        move |_, window, cx| {
                            // Refresh edge hints when the actual viewport changes.
                            if ThemeCarousel::edges(&handle) != (can_previous, can_next)
                                || (handle.max_offset().x > px(0.5)) != overflow
                            {
                                window.defer(cx, |window, _| window.refresh());
                            }
                        }
                    })
                    .id(SharedString::from(format!("theme-group-{label}")))
                    .role(gpui::Role::RadioGroup)
                    .aria_label(format!("{label} themes"))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .gap(ui_px(M.compact))
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(handle)
                    .on_scroll(cx.listener(move |root, event: &gpui::ScrollEvent, _, _| {
                        if event.delta.pixel_delta(px(1.)).x != px(0.) {
                            root.theme_scroll[index].animation = None;
                        }
                    }))
                    .children(cards),
            );
            if overflow {
                // Overlay rather than reserve layout space: the first card stays aligned
                // with the heading, and arrow visibility never changes the scroll extent.
                for (left, action, icon, visible, actionable) in [
                    (
                        true,
                        "previous",
                        ActionIcon::ChevronLeft,
                        can_previous,
                        destination < -px(0.5),
                    ),
                    (
                        false,
                        "next",
                        ActionIcon::ChevronRight,
                        can_next,
                        -destination < handle.max_offset().x - px(0.5),
                    ),
                ] {
                    if !visible {
                        continue;
                    }
                    row = row.child(edge_fade(left, palette));
                    let description = format!("Show {action} {label} themes");
                    let mut button = Button::new(
                        SharedString::from(format!("themes-{label}-{action}")),
                        &description,
                        Tone::Standard,
                    );
                    if enabled && actionable {
                        button.state = ActionState::Enabled(Box::new(cx.listener(
                            move |root, _, window, cx| {
                                root.scroll_theme_gallery(
                                    index,
                                    if left { -1. } else { 1. },
                                    window,
                                    cx,
                                )
                            },
                        )));
                    }
                    // Centre the arrow over the miniature, not the title and metadata.
                    // At either end, omit its arrow so it never obscures a complete card.
                    let control = div()
                        .absolute()
                        .top_0()
                        .h(ui_px(132. + 2. * (M.compact + M.rule)))
                        .flex()
                        .items_center()
                        .child(button.render_icon(icon, palette, window).occlude());
                    row = row.child(if left {
                        control.left_0()
                    } else {
                        control.right_0()
                    });
                }
            }
            choices = choices
                .child(
                    TextRole::Control
                        .apply(div())
                        .child(format!("{label} themes")),
                )
                .child(row)
                .children(
                    resolved
                        .warning
                        .as_ref()
                        .map(|warning| components::inline_message(warning.clone(), palette)),
                );
        }
        gallery = gallery.child(choices);
        let custom = self
            .themes
            .entries()
            .iter()
            .filter(|entry| !entry.is_bundled());
        if custom.clone().next().is_some() {
            gallery = gallery.child(components::heading("Manage custom themes"));
            for entry in custom {
                let id = entry.id.clone();
                let mut export = Button::new(
                    SharedString::from(format!("export-{id}")),
                    "Export",
                    Tone::Standard,
                );
                let mut remove = Button::new(
                    SharedString::from(format!("remove-{id}")),
                    "Remove",
                    Tone::Destructive,
                );
                if enabled {
                    let export_id = id.clone();
                    export.state =
                        ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                            root.export_theme(export_id.clone(), window, cx)
                        })));
                    let remove_id = id.clone();
                    remove.state =
                        ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                            root.confirm_theme_removal(remove_id.clone(), window, cx)
                        })));
                }
                gallery = gallery.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(ui_px(M.compact))
                        .child(
                            TextRole::Body
                                .apply(div())
                                .min_w_0()
                                .child(format!("{} ({id})", entry.name)),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(ui_px(M.compact))
                                .child(export.render(palette, window))
                                .child(remove.render(palette, window)),
                        ),
                );
            }
        }
        gallery
    }
}

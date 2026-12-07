//! Local theme actions and palette-driven miniature previews.
use gpui::{Context, Div, SharedString, Window, div, point, prelude::*, px, rgba};

use crate::{
    app::{
        NavigationState,
        dialogs::{
            DialogOutcome, DialogTarget, FileDialogCompletion, FileDialogRequest, OutputFormat,
            SaveDialogOptions,
        },
    },
    native,
    settings::{self, BUILTIN_THEME_ID, ThemePolarity, ThemePreference},
    ui::{
        components::{self, ActionIcon, ActionState, Button, Tone},
        design::{METRICS as M, Palette, TextRole, radius_px, themes::ResolvedThemes, ui_px},
    },
};

use super::{ApolloRoot, native_window_appearance};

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
        if !self.can_manage_themes() || id == BUILTIN_THEME_ID {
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
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(ui_px(M.compact))
                    .child(import.render(palette, window))
                    .child(reveal.render(palette, window))
                    .child(reload.render(palette, window)),
            )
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
        let system_preview = div()
            .flex()
            .w_full()
            .gap(ui_px(M.tight))
            .children([false, true].map(|light| {
                div().flex_1().min_w_0().child(miniature(
                    self.themes
                        .effective(ThemePreference::System, light)
                        .palette,
                ))
            }));
        let mut choices = div()
            .id("theme-choices")
            .role(gpui::Role::RadioGroup)
            .aria_label("Theme")
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(components::preview_choice(
                "theme-system",
                "System",
                "Follow Windows appearance",
                system_preview,
                active_mode == ThemePreference::System,
                enabled.then(|| {
                    Box::new(cx.listener(|root, _, _, cx| {
                        if root.can_manage_themes() {
                            root.set_theme_preference(ThemePreference::System, cx);
                        }
                    })) as _
                }),
                palette,
            ));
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
                    let title = if id == BUILTIN_THEME_ID {
                        format!("Apollo {label}")
                    } else {
                        entry.name.clone()
                    };
                    let key = SharedString::from(format!("theme-{label}-{id}"));
                    let description = if id == BUILTIN_THEME_ID {
                        "Built-in"
                    } else {
                        id.as_str()
                    };
                    let preferred = selected_id == id;
                    let selected = preferred && active_mode == mode;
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
            let handle = &self.theme_scroll[index];
            let step = ui_px(components::THEME_PREVIEW_WIDTH + M.compact);
            let scroll_state = |handle: &gpui::ScrollHandle| {
                let offset = handle.offset().x;
                let maximum = handle.max_offset().x;
                (maximum > px(0.), offset < px(0.), -offset < maximum)
            };
            let (overflow, can_previous, can_next) = scroll_state(handle);
            let mut heading = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(ui_px(M.compact))
                .child(
                    TextRole::Control
                        .apply(div())
                        .child(format!("{label} themes")),
                );
            if overflow {
                let buttons = [
                    (-1., "previous", ActionIcon::ChevronLeft),
                    (1., "next", ActionIcon::ChevronRight),
                ]
                .map(|(direction, action, icon)| {
                    let description = format!("Show {action} {label} themes");
                    let mut button = Button::new(
                        SharedString::from(format!("themes-{label}-{action}")),
                        &description,
                        Tone::Standard,
                    );
                    let can_scroll = if direction < 0. {
                        can_previous
                    } else {
                        can_next
                    };
                    if enabled && can_scroll {
                        let handle = handle.clone();
                        button.state = ActionState::Enabled(Box::new(cx.listener(
                            move |root, _, window, cx| {
                                if root.can_manage_themes() {
                                    let x = (handle.offset().x - step * direction)
                                        .clamp(-handle.max_offset().x, px(0.));
                                    handle.set_offset(point(x, px(0.)));
                                    window.refresh();
                                    cx.notify();
                                }
                            },
                        )));
                    }
                    button.render_icon(icon, palette, window)
                });
                heading = heading.child(div().flex().gap(ui_px(M.tight)).children(buttons));
            }
            choices = choices
                .child(heading)
                .child(
                    div()
                        .on_children_prepainted({
                            let handle = handle.clone();
                            move |_, window, cx| {
                                // The measured extent can change on resize, zoom, or reload.
                                if scroll_state(&handle) != (overflow, can_previous, can_next) {
                                    window.defer(cx, |window, _| window.refresh());
                                }
                            }
                        })
                        .id(SharedString::from(format!("theme-group-{label}")))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .gap(ui_px(M.compact))
                        .overflow_x_scroll()
                        .restrict_scroll_to_axis()
                        .track_scroll(handle)
                        .children(cards),
                )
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
            .filter(|entry| entry.id != BUILTIN_THEME_ID);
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

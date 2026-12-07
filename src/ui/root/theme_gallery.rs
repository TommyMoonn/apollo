//! Local theme actions and palette-driven miniature previews.
use gpui::{Context, Div, SharedString, Window, div, prelude::*, rgba};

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
        components::{self, ActionState, Button, Tone},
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
        // System mode keeps following the OS; either slot can be assigned independently.
        if self.core.settings.theme() != ThemePreference::System {
            let mode = match polarity {
                ThemePolarity::Dark => ThemePreference::Dark,
                ThemePolarity::Light => ThemePreference::Light,
            };
            self.core.settings.set_theme(mode);
            cx.set_window_appearance(native_window_appearance(mode));
        }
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
        for polarity in [ThemePolarity::Dark, ThemePolarity::Light] {
            let label = polarity_label(polarity);
            let selected_id = self.core.settings.theme_id(polarity);
            let mode = match polarity {
                ThemePolarity::Dark => ThemePreference::Dark,
                ThemePolarity::Light => ThemePreference::Light,
            };
            let resolved = self.themes.effective(mode, false);
            let cards = self.themes.entries().iter().filter_map(|entry| {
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
                let description = if selected_id == id {
                    format!("{description} · Selected")
                } else {
                    description.to_owned()
                };
                let click_id = id.clone();
                Some(components::preview_choice(
                    key,
                    &title,
                    &description,
                    miniature(candidate),
                    selected_id == id,
                    enabled.then(|| {
                        Box::new(cx.listener(move |root, _, _, cx| {
                            root.choose_theme(&click_id, polarity, cx)
                        })) as _
                    }),
                    palette,
                ))
            });
            gallery = gallery
                .child(
                    TextRole::Control
                        .apply(div())
                        .child(format!("{label} theme")),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("theme-group-{label}")))
                        .role(gpui::Role::RadioGroup)
                        .aria_label(format!("{label} theme"))
                        .flex()
                        .flex_wrap()
                        .gap(ui_px(M.compact))
                        .children(cards),
                )
                .children(
                    resolved
                        .warning
                        .as_ref()
                        .map(|warning| components::inline_message(warning.clone(), palette)),
                );
        }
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

//! Local theme actions and palette-driven miniature previews.
use gpui::{
    Context, Div, ScrollHandle, SharedString, Window, div, linear_color_stop, linear_gradient,
    prelude::*, px, rgba,
};

use crate::platform::native;
use ::ui::design::themes::work::ThemeAction;
use ::ui::{
    components::{self, ActionState, Button, IconRole, Tone},
    design::{METRICS as M, Palette, TextRole, radius_px, ui_px},
};
use app_core::{
    app::{
        NavigationState,
        dialogs::{
            DialogOutcome, DialogTarget, FileDialogCompletion, FileDialogRequest, OutputFormat,
            SaveDialogOptions,
        },
    },
    settings::{self, ThemePolarity, ThemePreference},
};
use std::sync::Arc;

use super::ApolloRoot;

fn edges(handle: &ScrollHandle) -> (bool, bool) {
    let offset = handle.offset().x;
    let maximum = handle.max_offset().x;
    (offset < -px(0.5), -offset < maximum - px(0.5))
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
    let radius = radius_px();
    let rule = ui_px(M.rule);
    div()
        .w_full()
        .min_w_0()
        .h(ui_px(132.))
        .overflow_hidden()
        .rounded(radius)
        .border(rule)
        .border_color(rgba(palette.border()))
        .bg(rgba(palette.background))
        .p(ui_px(7.))
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    // These are illustrations, not interactive controls. Paint the fixed
                    // geometry directly instead of laying out each of its tiny nodes on
                    // every scroll or window-opacity frame.
                    // GPUI lays out the rail to maintain its scroll extent, but
                    // fully clipped thumbnails do not need any paint commands.
                    if !bounds.intersects(&window.content_mask().bounds) {
                        return;
                    }
                    let width = bounds.size.width;
                    let gap = ui_px(3.);
                    let zero = px(0.);
                    let rect = |window: &mut Window,
                                x,
                                y,
                                w: gpui::Pixels,
                                h: gpui::Pixels,
                                color,
                                r: gpui::Pixels| {
                        let w = w.min(width - x).max(zero);
                        if w > zero && h > zero {
                            let bounds = gpui::Bounds::new(
                                bounds.origin + gpui::point(x, y),
                                gpui::size(w, h),
                            );
                            window.paint_quad(
                                gpui::fill(bounds, rgba(color))
                                    .corner_radii(gpui::Corners::all(r.min(w / 2.).min(h / 2.))),
                            );
                        }
                    };
                    let at = ui_px;
                    for i in 0..4 {
                        let x = (width - at(6.) - at(10.) * i as f32).max(zero);
                        rect(window, x, zero, at(6.), at(4.), palette.secondary(), radius);
                    }
                    rect(window, zero, at(9.), width, rule, palette.separator(), zero);
                    let heading_y = at(14.) + rule;
                    rect(
                        window,
                        zero,
                        heading_y,
                        at(66.),
                        at(4.),
                        palette.foreground,
                        radius,
                    );
                    let tab_y = heading_y + at(9.);
                    let tab_width = ((width - gap * 4.) / 5.).max(zero);
                    for i in 0..5 {
                        if tab_width <= zero {
                            break;
                        }
                        let x = (tab_width + gap) * i as f32;
                        let tab = gpui::Bounds::new(
                            bounds.origin + gpui::point(x, tab_y),
                            gpui::size(tab_width, at(11.)),
                        );
                        let selected = i == 0;
                        window.paint_quad(
                            gpui::fill(
                                tab,
                                rgba(if selected {
                                    palette.choice_fill(false)
                                } else {
                                    palette.control
                                }),
                            )
                            .corner_radii(gpui::Corners::all(
                                radius.min(tab_width / 2.).min(at(5.5)),
                            ))
                            .border_widths(gpui::Edges::all(rule))
                            .border_color(rgba(if selected {
                                palette.foreground
                            } else {
                                palette.border()
                            })),
                        );
                    }
                    let rows_y = tab_y + at(16.);
                    for i in 0..3 {
                        let y = rows_y + at(17.) * i as f32;
                        rect(window, zero, y, width, at(12.), palette.control, radius);
                        rect(
                            window,
                            gap,
                            y + at(4.),
                            at(32.),
                            at(4.),
                            palette.secondary(),
                            radius,
                        );
                        rect(
                            window,
                            (width - at(17.)).max(zero),
                            y + at(4.),
                            at(14.),
                            at(4.),
                            palette.foreground,
                            radius,
                        );
                    }
                    let footer_y = rows_y + at(51.);
                    let button_x = (width - at(37.)).max(zero);
                    let progress_width = (button_x - at(5.)).max(zero);
                    rect(
                        window,
                        zero,
                        footer_y + at(3.),
                        progress_width,
                        at(4.),
                        palette.track(),
                        zero,
                    );
                    rect(
                        window,
                        zero,
                        footer_y + at(3.),
                        progress_width * 0.6,
                        at(4.),
                        palette.progress,
                        zero,
                    );
                    rect(
                        window,
                        button_x,
                        footer_y,
                        at(37.),
                        at(10.),
                        palette.primary,
                        radius,
                    );
                    rect(
                        window,
                        button_x + at(9.5),
                        footer_y + at(3.),
                        at(18.),
                        at(4.),
                        palette.primary_foreground,
                        radius,
                    );
                },
            )
            .size_full(),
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
        let carousel = &self.settings_ui.theme_scroll[index];
        let step = carousel.handle().bounds().size.width * 0.75;
        carousel.slide(-step * direction, window, cx);
    }

    pub(super) fn reload_themes(&mut self) {
        self.start_theme_action(ThemeAction::Reload);
    }

    fn can_manage_themes(&self) -> bool {
        self.can_navigate()
            && !self.appearance.theme_work.is_pending()
            && matches!(self.core.navigation(), NavigationState::Settings { .. })
    }

    fn choose_theme(&mut self, id: &str, polarity: ThemePolarity, cx: &mut Context<Self>) {
        if !self.can_manage_themes() {
            return;
        }
        let before = self.core.settings().clone();
        if !Arc::make_mut(&mut self.appearance.themes).select(
            self.core.settings_mut(),
            id,
            polarity,
        ) {
            return;
        }
        self.sync_window_appearance(cx);
        self.persist_changed_settings(&before);
        self.settings_ui.theme_message = None;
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
        self.settings_ui.theme_export_id = Some(id);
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
        let export = self.settings_ui.theme_export_id.take();
        // The shared dialog owner blocks navigation until settlement. Source
        // inspection may still update Settings' retained return origin; that
        // must not invalidate an unrelated theme selection.
        if !matches!(self.core.navigation(), NavigationState::Settings { .. }) {
            return;
        }
        match (completion.target, completion.outcome) {
            (_, DialogOutcome::Cancelled) => {}
            (_, DialogOutcome::Failed(error)) => {
                self.settings_ui.theme_message = Some(format!("Theme action failed: {error}"));
            }
            (DialogTarget::ThemeImport, DialogOutcome::Selected(path)) => {
                self.start_theme_action(ThemeAction::Import(path));
            }
            (DialogTarget::ThemeExport, DialogOutcome::Selected(destination)) => {
                if let Some(id) = export {
                    self.start_theme_action(ThemeAction::Export { id, destination });
                } else {
                    self.settings_ui.theme_message =
                        Some("No theme was selected for export.".into());
                }
            }
            _ => self.settings_ui.theme_message = Some("Unexpected theme file selection.".into()),
        }
    }

    fn start_theme_action(&mut self, action: ThemeAction) {
        if self.appearance.theme_work.is_pending() || self.core.is_closing() {
            return;
        }
        let _ = self.settings_file.ensure_path(settings::settings_path);
        let wake = self.lifecycle.wake.clone();
        let pending_message = match &action {
            ThemeAction::Reload => None,
            ThemeAction::Import(_) => Some("Importing theme…"),
            ThemeAction::Export { .. } => Some("Exporting theme…"),
            ThemeAction::Reveal => Some("Opening themes folder…"),
            ThemeAction::Remove(_) => Some("Removing theme…"),
        };
        let result = self.appearance.theme_work.start(
            action,
            Arc::clone(&self.appearance.themes),
            self.core.settings().clone(),
            self.settings_file.path().map(std::path::Path::to_owned),
            move || app_core::app::background::notify(&wake),
        );
        self.settings_ui.theme_message = match result {
            Ok(()) => pending_message.map(String::from),
            Err(error) => Some(format!("Theme action failed: {error}")),
        };
    }

    pub(super) fn settle_theme_work(&mut self) -> bool {
        let Some(result) = self.appearance.theme_work.poll() else {
            return false;
        };
        // Close owns the terminal wait, but an already-accepted action must
        // not change the closing window or launch the shell after retirement.
        if self.core.is_closing() {
            return true;
        }
        match result {
            Ok(completion) => {
                if let Some(catalog) = completion.catalog {
                    self.appearance.themes = Arc::new(catalog);
                }
                self.settings_ui.theme_message = completion.message;
                if let Some(path) = completion.reveal
                    && self.lifecycle.exit == super::lifecycle::ExitState::Open
                {
                    self.settings_ui.theme_message = native::open_directory(&path)
                        .err()
                        .map(|error| format!("Could not open themes folder: {error}"));
                }
            }
            Err(error) => {
                self.settings_ui.theme_message = Some(format!("Theme action failed: {error}"))
            }
        }
        true
    }

    fn reveal_themes(&mut self, cx: &mut Context<Self>) {
        if !self.can_manage_themes() {
            return;
        }
        self.start_theme_action(ThemeAction::Reveal);
        cx.notify();
    }

    fn confirm_theme_removal(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_manage_themes()
            || !self
                .appearance
                .themes
                .entries()
                .iter()
                .any(|entry| entry.id == id && !entry.is_bundled())
        {
            return;
        }
        self.previous_focus = window.focused(cx);
        self.settings_ui.theme_remove_id = Some(id);
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    pub(super) fn resolve_theme_removal(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.settings_ui.theme_remove_id.take() else {
            return;
        };
        if confirmed {
            self.start_theme_action(ThemeAction::Remove(id));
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
                cx.notify();
            })));
        } else if self.appearance.theme_work.is_pending()
            && self.settings_ui.theme_message.is_none()
        {
            reload.state = ActionState::Busy;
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
                self.settings_ui
                    .theme_message
                    .as_ref()
                    .map(|message| components::inline_message(message.clone(), palette)),
            )
            .children(
                self.appearance
                    .themes
                    .warnings
                    .iter()
                    .map(|warning| components::inline_message(warning.clone(), palette)),
            );
        let active_mode = self.core.settings().theme();
        let follows_system = active_mode == ThemePreference::System;
        let system_switch = components::toggle_switch(
            "theme-system",
            "Follow system appearance",
            follows_system,
            // Both polarity slots are already resolved; switching mode does
            // not conflict with a catalog action or change its selected IDs.
            if self.can_navigate() {
                Some(Box::new(cx.listener(|root, _, window, cx| {
                    if root.can_navigate()
                        && matches!(root.core.navigation(), NavigationState::Settings { .. })
                    {
                        let mode = if root.core.settings().theme() == ThemePreference::System {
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
            let selected_id = self.core.settings().theme_id(polarity);
            let mode = match polarity {
                ThemePolarity::Dark => ThemePreference::Dark,
                ThemePolarity::Light => ThemePreference::Light,
            };
            let resolved = self.appearance.themes.effective(mode, false);
            let cards: Vec<_> = self
                .appearance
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
                    let selected = selected_id == id && (follows_system || active_mode == mode);
                    let click_id = id.clone();
                    Some(components::preview_choice(
                        key,
                        &title,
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
            let carousel = &self.settings_ui.theme_scroll[index];
            let handle = carousel.handle();
            let (can_previous, can_next) = edges(handle);
            let overflow = handle.max_offset().x > px(0.5);
            let destination = carousel.destination();
            let surface = div()
                .on_children_prepainted({
                    let scroll = carousel.clone();
                    let handle = handle.clone();
                    let owner = cx.entity_id();
                    move |_, window, cx| {
                        scroll.sync();
                        // Refresh edge hints when the actual viewport changes.
                        if edges(&handle) != (can_previous, can_next)
                            || (handle.max_offset().x > px(0.5)) != overflow
                        {
                            window.defer(cx, move |_, cx| cx.notify(owner));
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
                .children(cards);
            let mut row = div()
                .relative()
                .w_full()
                .min_w_0()
                .child(carousel.track(surface));
            if overflow {
                // Overlay rather than reserve layout space: the first card stays aligned
                // with the heading, and arrow visibility never changes the scroll extent.
                for (left, action, icon, visible, actionable) in [
                    (
                        true,
                        "previous",
                        IconRole::Previous,
                        can_previous,
                        destination < -px(0.5),
                    ),
                    (
                        false,
                        "next",
                        IconRole::Next,
                        can_next,
                        -destination < handle.max_offset().x - px(0.5),
                    ),
                ] {
                    if !visible {
                        continue;
                    }
                    // Use the moving scroll position as the fade clock, so edge
                    // hints and arrows settle with the rail without another animation.
                    let hidden = if left {
                        -handle.offset().x
                    } else {
                        handle.max_offset().x + handle.offset().x
                    };
                    let fade = (hidden / ui_px(32.)).clamp(0., 1.);
                    row = row.child(edge_fade(left, palette).opacity(fade));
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
                    // Centre the arrow over the miniature, not the title.
                    // At either end, omit its arrow so it never obscures a complete card.
                    let control = div()
                        .absolute()
                        .top_0()
                        .h(ui_px(132. + 2. * (M.compact + M.rule)))
                        .flex()
                        .items_center()
                        .child(button.render_icon(icon, palette, window).occlude())
                        .opacity(fade);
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
            .appearance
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

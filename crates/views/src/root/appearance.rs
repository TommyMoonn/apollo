//! Effective appearance coordination and native window material lifecycle.
use super::{ApolloRoot, lifecycle::ExitState};
use crate::platform::native;
use ::ui::design::themes::work::ThemeWork;
use ::ui::{
    components,
    design::{Palette, themes::ResolvedThemes},
};
use app_core::settings::{self, AppSettings, ReduceMotion, ThemePreference};
use gpui::{Context, Subscription, Window, WindowAppearance};
use std::sync::Arc;

pub(super) struct AppearanceState {
    pub(super) themes: Arc<ResolvedThemes>,
    pub(super) theme_work: ThemeWork,
    window_capabilities: settings::WindowCapabilities,
    backdrop_lifecycle: native::BackdropLifecycle,
    _appearance_subscription: Option<Subscription>,
    _motion_subscription: Option<Subscription>,
}

impl AppearanceState {
    pub(super) fn new(
        preferences: &AppSettings,
        themes: ResolvedThemes,
        cx: &mut Context<ApolloRoot>,
    ) -> Self {
        ::ui::design::apply_typeface(preferences.typeface(), cx.text_system());
        ::ui::design::apply_font_size(preferences.font_size());
        ::ui::design::apply_ui_zoom(preferences.ui_zoom());
        ::ui::design::apply_content_width_constraint(preferences.constrain_content_width());
        ::ui::design::apply_corner_radius(preferences.corner_radius());
        ::ui::design::apply_density(preferences.interface_density());
        ::ui::icons::apply_pack(preferences.icon_pack());
        components::apply_help_tooltips(preferences.interface.help_tooltips);
        let reduced = preferences.reduce_motion().resolve(native::reduce_motion());
        cx.set_reduce_motion(reduced);
        ::ui::design::apply_motion(preferences.animation_speed(), reduced);
        let window_capabilities = settings::WindowCapabilities {
            composition: !std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION")
                .is_ok_and(|value| value == "true" || value == "1"),
            mica: native::mica_available(),
            high_contrast: native::high_contrast_enabled(),
        };
        Self {
            themes: Arc::new(themes),
            theme_work: ThemeWork::default(),
            window_capabilities,
            backdrop_lifecycle: native::BackdropLifecycle::default(),
            _appearance_subscription: None,
            _motion_subscription: None,
        }
    }
    pub(super) fn capabilities(&self) -> settings::WindowCapabilities {
        self.window_capabilities
    }
}

impl ApolloRoot {
    pub(super) fn install_appearance_observers(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_window_appearance(cx);
        if !self.apply_window_background(window) {
            // Keep the saved preference, but render an opaque fallback if
            // the native material cannot be established at startup.
            self.appearance.window_capabilities.composition = false;
        }
        self.appearance._appearance_subscription =
            Some(cx.observe_window_appearance(window, |root, window, cx| {
                root.refresh_os_motion(window, cx);
                root.refresh_high_contrast(window, cx);
                if root.core.settings().theme() == ThemePreference::System {
                    cx.notify();
                }
            }));
        // Pinned GPUI does not expose SPI_SETCLIENTAREAANIMATION notifications.
        // Recheck on activation instead of polling or subclassing the native window.
        self.appearance._motion_subscription =
            Some(cx.observe_window_activation(window, |root, window, cx| {
                if window.is_window_active() {
                    root.refresh_os_motion(window, cx);
                    root.refresh_high_contrast(window, cx);
                }
            }));
    }

    pub(super) fn sync_window_appearance(&self, cx: &mut Context<Self>) {
        cx.set_window_appearance(native_window_appearance(self.core.settings().theme()));
    }

    pub(super) fn resolved_appearance(&self, window: &Window) -> (Palette, u8) {
        let background = self.window_background();
        let palette = self
            .appearance
            .themes
            .effective(
                self.core.settings().theme(),
                window.appearance() == WindowAppearance::Light,
            )
            .palette
            .for_window(background, self.effective_contrast());
        (palette, background.opacity)
    }

    pub(super) fn set_theme_preference(&mut self, theme: ThemePreference, cx: &mut Context<Self>) {
        if self.core.settings().theme() == theme {
            return;
        }
        let before = self.core.settings().clone();
        self.core.settings_mut().set_theme(theme);
        self.sync_window_appearance(cx);
        self.persist_changed_settings(&before);
        cx.notify();
    }

    pub(super) fn set_typeface_preference(
        &mut self,
        family: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings().clone();
        self.core.settings_mut().set_typeface(family);
        ::ui::design::apply_typeface(self.core.settings().typeface(), cx.text_system());
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn set_font_size_preference(
        &mut self,
        size: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings().clone();
        self.core.settings_mut().set_font_size(size);
        if self.core.settings() == &before {
            return;
        }
        ::ui::design::apply_font_size(self.core.settings().font_size());
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn set_ui_zoom_preference(
        &mut self,
        zoom: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings().clone();
        self.core.settings_mut().set_ui_zoom(zoom);
        if self.core.settings() == &before {
            return;
        }
        ::ui::design::apply_ui_zoom(self.core.settings().ui_zoom());
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn set_content_width_preference(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.settings().constrain_content_width() == enabled {
            return;
        }
        let before = self.core.settings().clone();
        self.core
            .settings_mut()
            .set_constrain_content_width(enabled);
        ::ui::design::apply_content_width_constraint(enabled);
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn change_corner_radius(
        &mut self,
        change: impl FnOnce(&mut AppSettings),
        settled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() {
            return;
        }
        let before = (
            self.core.settings().corner_radius(),
            self.core.settings().corner_radius_choice(),
        );
        change(self.core.settings_mut());
        let radius = self.core.settings().corner_radius();
        let changed = before != (radius, self.core.settings().corner_radius_choice());
        if changed {
            self.settings_file.mark_dirty();
        }
        if settled {
            self.persist_settings();
        }
        if changed {
            ::ui::design::apply_corner_radius(radius);
            window.refresh();
            cx.notify();
        }
    }

    pub(super) fn set_density_preference(
        &mut self,
        density: settings::InterfaceDensity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings().clone();
        self.core.settings_mut().set_interface_density(density);
        if self.core.settings() == &before {
            return;
        }
        ::ui::design::apply_density(self.core.settings().interface_density());
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn set_icon_pack_preference(
        &mut self,
        preference: settings::IconPackPreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings().clone();
        self.core.settings_mut().set_icon_pack(preference);
        if self.core.settings() == &before {
            return;
        }
        ::ui::icons::apply_pack(preference);
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn cancel_appearance_drags(&self, cx: &mut Context<Self>) {
        for slider in [
            &self.settings_ui.corner_radius_slider,
            &self.settings_ui.window_opacity_slider,
            &self.settings_ui.contrast_slider,
        ] {
            slider.update(cx, |slider, _| slider.cancel_drag());
        }
    }

    pub(super) fn window_background(&self) -> settings::WindowBackground {
        self.core
            .settings()
            .window_background(self.appearance.window_capabilities)
    }

    pub(super) fn effective_contrast(&self) -> settings::ContrastLevel {
        self.core
            .settings()
            .effective_contrast(self.appearance.window_capabilities)
    }

    fn apply_window_background(&mut self, window: &Window) -> bool {
        let mode = self.window_background().mode;
        let system_backdrops = self.appearance.window_capabilities.mica;
        if let Err(error) = self
            .appearance
            .backdrop_lifecycle
            .reconcile(mode, |previous, next| {
                native::apply_window_background(window, previous, next, system_backdrops)
            })
        {
            eprintln!("Could not change window backdrop: {error}");
            return false;
        }
        true
    }

    pub(super) fn release_window_backdrop_after_frame(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.window_background().mode != settings::BackgroundMode::Opaque
            || !self
                .appearance
                .backdrop_lifecycle
                .schedule_release_after_opaque_frame()
        {
            return;
        }
        // Schedule from render, after selecting an opaque workspace backing,
        // not from the switch event. Pinned GPUI presents that frame before
        // invoking the next-frame callback. The native adapter synchronizes
        // its submission before retiring the old material.
        cx.on_next_frame(window, |root, window, _| {
            let desired = root.window_background().mode;
            let system_backdrops = root.appearance.window_capabilities.mica;
            if let Err(error) =
                root.appearance
                    .backdrop_lifecycle
                    .release_after_frame(desired, |previous, next| {
                        native::apply_window_background(window, previous, next, system_backdrops)
                    })
            {
                eprintln!("Could not release window backdrop: {error}");
            }
        });
    }

    fn restore_translucency_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .settings_ui
            .translucency_dependents_focus
            .contains_focused(window, cx)
        {
            self.settings_ui.translucency_focus.focus(window, cx);
        }
    }

    pub(super) fn set_window_translucent_preference(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || !self.appearance.window_capabilities.composition
            || self.appearance.window_capabilities.high_contrast
        {
            return;
        }
        let before = self.core.settings().clone();
        if !enabled {
            self.settings_ui
                .window_opacity_slider
                .update(cx, |slider, _| slider.cancel_drag());
            self.restore_translucency_focus(window, cx);
        }
        self.core.settings_mut().set_window_translucent(enabled);
        if !self.apply_window_background(window) {
            *self.core.settings_mut() = before;
            cx.notify();
            return;
        }
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn set_window_backdrop_preference(
        &mut self,
        backdrop: settings::WindowBackdrop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || self.window_background().mode == settings::BackgroundMode::Opaque
            || (backdrop == settings::WindowBackdrop::Mica
                && !self.appearance.window_capabilities.mica)
        {
            return;
        }
        let before = self.core.settings().clone();
        self.core.settings_mut().set_window_backdrop(backdrop);
        if !self.apply_window_background(window) {
            *self.core.settings_mut() = before;
            cx.notify();
            return;
        }
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn set_window_opacity_preference(
        &mut self,
        opacity: u8,
        settled: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.window_background().mode == settings::BackgroundMode::Opaque
            || self.lifecycle.exit != ExitState::Open
        {
            return;
        }
        let before = self.core.settings().window_opacity();
        self.core.settings_mut().set_window_opacity(opacity);
        let changed = before != self.core.settings().window_opacity();
        if changed {
            self.settings_file.mark_dirty();
        }
        if settled {
            self.persist_settings();
        }
        if changed || settled {
            cx.notify();
        }
    }

    pub(super) fn set_contrast_preference(
        &mut self,
        value: u8,
        settled: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.appearance.window_capabilities.high_contrast
            || self.lifecycle.exit != ExitState::Open
        {
            return;
        }
        let before = self.effective_contrast();
        self.core.settings_mut().set_contrast(value);
        let changed = before != self.effective_contrast();
        if changed {
            self.settings_file.mark_dirty();
        }
        if settled {
            self.persist_settings();
        }
        if changed || settled {
            cx.notify();
        }
    }

    fn refresh_high_contrast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let high_contrast = native::high_contrast_enabled();
        if self.appearance.window_capabilities.high_contrast == high_contrast {
            return;
        }
        self.appearance.window_capabilities.high_contrast = high_contrast;
        if high_contrast {
            self.cancel_appearance_drags(cx);
            self.restore_translucency_focus(window, cx);
            self.persist_settings();
        }
        if !self.apply_window_background(window) {
            // A failed native activation must not expose an unfiltered desktop.
            self.appearance.window_capabilities.composition = false;
            self.apply_window_background(window);
        }
        window.refresh();
        cx.notify();
    }

    pub(super) fn set_animation_speed_preference(
        &mut self,
        speed: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings().clone();
        self.core.settings_mut().set_animation_speed(speed);
        if self.core.settings() == &before {
            return;
        }
        self.refresh_os_motion(window, cx);
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    pub(super) fn set_reduce_motion_preference(
        &mut self,
        preference: ReduceMotion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings().clone();
        self.core.settings_mut().set_reduce_motion(preference);
        if self.core.settings() == &before {
            return;
        }
        self.refresh_os_motion(window, cx);
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn refresh_os_motion(&self, window: &mut Window, cx: &mut Context<Self>) {
        let reduced = self
            .core
            .settings()
            .reduce_motion()
            .resolve(native::reduce_motion());
        let old = ::ui::design::effective_motion();
        cx.set_reduce_motion(reduced);
        ::ui::design::apply_motion(self.core.settings().animation_speed(), reduced);
        if old != ::ui::design::effective_motion() {
            window.refresh();
            cx.notify();
        }
    }
}

fn native_window_appearance(theme: ThemePreference) -> Option<WindowAppearance> {
    match theme {
        ThemePreference::Dark => Some(WindowAppearance::Dark),
        ThemePreference::Light => Some(WindowAppearance::Light),
        ThemePreference::System => None,
    }
}

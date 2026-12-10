//! Shell route transitions, visible-surface coordination and shortcut dispatch.
use super::{
    ApolloRoot, lifecycle::ExitState, settings_view::SettingsPage, shortcut_editor::ShortcutEdit,
};
use crate::surface::SurfaceKey;
use ::ui::{components, design::SurfaceEntrance, motion::SmoothScroll};
use app_core::{
    app::{Application, NavigationState, Operation},
    settings::shortcuts::Command,
};
use gpui::{Context, Window};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

type ShortcutAction = Rc<dyn Fn(&mut ApolloRoot, &mut Window, &mut Context<ApolloRoot>)>;

#[derive(Default)]
pub(super) struct ShellState {
    // Registered by the same enabled controls that render each frame.
    shortcut_actions: RefCell<HashMap<Command, ShortcutAction>>,
    shortcut_space_down: bool,
    pub(super) entrance: SurfaceEntrance<SurfaceKey>,
    scroll_surface: Option<SurfaceKey>,
}

impl ApolloRoot {
    /// A single action feeds both its rendered button and the shortcut router.
    /// Only enabled, currently presented commands are registered.
    pub(super) fn shortcut_click(
        &self,
        command: Command,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> components::Click {
        let action: ShortcutAction = Rc::new(action);
        self.shell_state
            .shortcut_actions
            .borrow_mut()
            .insert(command, action.clone());
        Box::new(cx.listener(move |root, _, window, cx| action(root, window, cx)))
    }

    fn dispatch_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() {
            return;
        }
        let Some(chord) = crate::shortcuts::chord(event) else {
            return;
        };
        let Some(command) = self
            .core
            .settings()
            .shortcuts
            .resolve(self.core.navigation(), &chord)
        else {
            return;
        };
        if chord != "escape" && crate::shortcuts::local_input(window) {
            return;
        }
        let action = self
            .shell_state
            .shortcut_actions
            .borrow()
            .get(&command)
            .cloned();
        if let Some(action) = action {
            // GPUI buttons activate on key-up. A consumed Space shortcut must
            // not also click the focused button when the key is released.
            if crate::shortcuts::plain_space(event) {
                self.shell_state.shortcut_space_down = true;
            }
            // Held keys must not repeatedly submit jobs, toggle views, or
            // open dialogs. Frame jumps alone intentionally support repeat.
            if !event.is_held
                || matches!(
                    command,
                    Command::PreviousFrame
                        | Command::NextFrame
                        | Command::PreviousFrames
                        | Command::NextFrames
                )
            {
                action(self, window, cx);
            }
            cx.stop_propagation();
        }
    }

    pub(super) fn can_navigate(&self) -> bool {
        self.lifecycle.exit == ExitState::Open
            && self.bulk_edit_confirmation.is_none()
            && self.theme_remove_id.is_none()
            && self.shortcut_edit.is_none()
            && self.queue_confirmation.is_none()
            && self.queue_removal.is_none()
            && !self.intake.is_pending()
    }

    pub(super) fn operation_editing_enabled(&self) -> bool {
        self.can_navigate()
            && match self.core.navigation() {
                NavigationState::SourceWorkspace { .. } => self.core.source_workspace_is_editable(),
                NavigationState::BatchEdit => self.core.queue_bulk_edit_summary().is_some(),
                _ => false,
            }
    }

    pub(super) fn navigate(
        &mut self,
        enter: fn(&mut Application) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() {
            return;
        }
        if enter(&mut self.core) {
            if matches!(self.core.navigation(), NavigationState::Settings { .. }) {
                self.reload_themes();
                self.settings_page = SettingsPage::Appearance;
                self.theme_message = None;
                self.settings_scroll = SmoothScroll::vertical(cx.entity_id());
                self.theme_scroll =
                    std::array::from_fn(|_| SmoothScroll::horizontal(cx.entity_id()));
                self.settings_whole_page_scroll.set(false);
            }
            self.invalidate_drag();
            self.resume_frame_position(cx);
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(super) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate() {
            return;
        }
        match self.core.navigation() {
            NavigationState::Queue { .. } => self.core.return_from_queue(),
            NavigationState::Settings { .. } => {
                self.cancel_appearance_drags(cx);
                self.persist_settings();
                self.core.return_from_settings();
            }
            NavigationState::BatchEdit => {
                self.finish_batch_edit(false, window, cx);
                return;
            }
            _ => return,
        }
        self.invalidate_drag();
        self.resume_frame_position(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn select_operation(&mut self, operation: Operation, cx: &mut Context<Self>) {
        let before = self.core.settings().clone();
        if self.can_navigate() && self.core.select_operation(operation) {
            self.persist_changed_settings(&before);
            self.invalidate_drag();
            self.resume_frame_position(cx);
            // The selector keeps its stable element ID and focus across operation switches.
            cx.notify();
        }
    }

    pub(super) fn capture_shell_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::shortcuts::plain_space(event) {
            if !event.is_held {
                self.shell_state.shortcut_space_down = false;
            }
            // Capture Space before a focused modal button records it
            // as an activation. Enter remains available for actions.
            if self.lifecycle.exit == ExitState::Open
                && self.bulk_edit_confirmation.is_none()
                && self.queue_confirmation.is_none()
                && self.queue_removal.is_none()
                && self.theme_remove_id.is_none()
                && matches!(self.shortcut_edit, Some(ShortcutEdit::Capture { .. }))
            {
                self.shell_state.shortcut_space_down = true;
                self.handle_shortcut_edit_key(event, window, cx);
            }
        }
    }

    pub(super) fn capture_shell_key_up(
        &mut self,
        event: &gpui::KeyUpEvent,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "space"
            && std::mem::take(&mut self.shell_state.shortcut_space_down)
        {
            cx.stop_propagation();
        }
    }

    pub(super) fn handle_shell_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lifecycle.exit == ExitState::Confirming
            || self.bulk_edit_confirmation.is_some()
            || self.queue_confirmation.is_some()
            || self.queue_removal.is_some()
            || self.theme_remove_id.is_some()
        {
            if event.keystroke.key == "escape" {
                if self.bulk_edit_confirmation.is_some() {
                    self.resolve_bulk_edit_confirmation(false, window, cx);
                } else if self.lifecycle.exit == ExitState::Confirming {
                    self.dismiss_close(window, cx);
                } else if self.queue_removal.is_some() {
                    self.resolve_queue_removal(false, window, cx);
                } else if self.theme_remove_id.is_some() {
                    self.resolve_theme_removal(false, window, cx);
                } else {
                    self.resolve_queue_confirmation(false, window, cx);
                }
                cx.stop_propagation();
            } else if event.keystroke.key == "tab"
                && !event.keystroke.modifiers.control
                && !event.keystroke.modifiers.alt
                && !event.keystroke.modifiers.platform
            {
                self.confirmation_modal.cycle_focus(window, cx);
                cx.stop_propagation();
            }
        } else if self.shortcut_edit.is_some() {
            self.handle_shortcut_edit_key(event, window, cx);
        } else if event.keystroke.key == "tab"
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform
        {
            if event.keystroke.modifiers.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            cx.stop_propagation();
        } else {
            self.dispatch_shortcut(event, window, cx);
        }
    }

    pub(super) fn prepare_shell(&mut self) {
        self.shell_state.shortcut_actions.get_mut().clear();
        let scroll_surface = SurfaceKey::current(&self.core);
        if self.shell_state.scroll_surface != Some(scroll_surface) || !self.can_navigate() {
            self.page_scroll.stop();
            self.settings_scroll.stop();
            for scroll in &self.theme_scroll {
                scroll.stop();
            }
            self.shell_state.scroll_surface = Some(scroll_surface);
        }
    }

    pub(super) fn register_settings_back(&self, route: NavigationState) {
        if self.can_navigate() && matches!(route, NavigationState::Settings { .. }) {
            let back = self
                .shell_state
                .shortcut_actions
                .borrow()
                .get(&Command::Back)
                .cloned();
            if let Some(back) = back {
                self.shell_state
                    .shortcut_actions
                    .borrow_mut()
                    .insert(Command::Settings, back);
            }
        }
    }
}

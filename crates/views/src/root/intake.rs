//! Native file-dialog routing, initiating focus and source intake/drop coordination.
use super::{ApolloRoot, lifecycle::ExitState};
use crate::platform::{
    file_dialog::{FileDialogOwner, FileDialogStartError},
    native::WindowOwner,
};
use ::ui::{
    components::{self, ActionState, Button, Tone},
    design::Palette,
};
use app_core::app::{
    NavigationState, background,
    dialogs::{
        DialogOutcome, DialogTarget, ExternalDrop, FileDialogCompletion, FileDialogRequest,
        InputDialogOrigin,
    },
};
use app_core::settings::shortcuts::Command;
use gpui::{Context, ExternalPaths, FocusHandle, Window, div, prelude::*};

pub(super) struct IntakeState {
    file_dialog: FileDialogOwner,
    dialog_origin: Option<InputDialogOrigin>,
    browse_pending: bool,
    picker_focus: Option<FocusHandle>,
    external_drop: ExternalDrop,
}

impl IntakeState {
    pub(super) fn new(
        wake: &async_channel::Sender<()>,
        window: &Window,
        cx: &Context<ApolloRoot>,
    ) -> Self {
        let dialog_wake = wake.clone();
        let file_dialog = FileDialogOwner::new(
            move || background::notify(&dialog_wake),
            WindowOwner::from_window(window),
            cx.foreground_executor().clone(),
        );
        Self {
            file_dialog,
            dialog_origin: None,
            browse_pending: false,
            picker_focus: None,
            external_drop: ExternalDrop::default(),
        }
    }

    pub(super) fn is_pending(&self) -> bool {
        self.file_dialog.is_pending()
    }

    pub(super) fn is_browsing_output(&self) -> bool {
        self.browse_pending
    }
}

impl ApolloRoot {
    pub(super) fn can_open_files(&self) -> bool {
        self.can_navigate()
            && matches!(
                self.core.navigation(),
                NavigationState::NoSource | NavigationState::SourceWorkspace { .. }
            )
            && self.core.can_accept_source_paths()
    }

    pub(super) fn render_open_button(
        &self,
        has_source: bool,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut open = Button::new(
            "open-files",
            if has_source {
                "Change file"
            } else {
                "Open files"
            },
            Tone::Standard,
        );
        open.alternate_labels = &["Open files", "Change file"];
        if self.intake.file_dialog.is_pending() && !self.intake.browse_pending {
            open.state = ActionState::Busy;
        } else if self.can_open_files() {
            open.state = ActionState::Enabled(self.shortcut_click(
                Command::OpenFiles,
                cx,
                |root, window, cx| {
                    root.open_source_files(window, cx);
                    cx.stop_propagation();
                },
            ));
        }
        let open = open.render(palette, window);
        if self.can_open_files() {
            open.track_focus(&self.open_focus)
        } else {
            open
        }
    }

    pub(super) fn open_source_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_open_files() {
            return;
        }
        window.focus(&self.open_focus, cx);
        self.start_file_dialog(
            FileDialogRequest::OpenSources {
                initial_directory: None,
                target: DialogTarget::SourceInput,
            },
            window,
            cx,
        );
    }

    pub(super) fn render_close_source_button(
        &self,
        label: &'static str,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut close = Button::new("close-source", label, Tone::Quiet);
        if self.lifecycle.exit == ExitState::Open && !self.intake.file_dialog.is_pending() {
            close.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.close_source(window, cx);
            })));
        }
        close.render_icon(components::IconRole::Back, palette, window)
    }

    /// Retry inspection through the core owner; it shares eligibility with the
    /// rendered control and never starts processing.
    pub(super) fn retry_inspection(
        &mut self,
        id: app_core::app::queue::entries::QueueEntryId,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_navigate() {
            return false;
        }
        let wake = self.lifecycle.wake.clone();
        if !self
            .core
            .retry_inspection(id, move || background::notify(&wake))
        {
            return false;
        }
        cx.notify();
        true
    }

    /// The source's own failure beneath the output controls, used only when
    /// the footer explanation is not already showing it. A recoverable source
    /// puts Retry on the same row, like the footer's message and action.
    pub(super) fn inspection_recovery(
        &self,
        message: String,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let notice = components::inline_message(message, palette);
        if !self.core.source_workspace_can_retry_inspection() {
            return notice;
        }
        div()
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .gap(::ui::design::ui_px(::ui::design::METRICS.action_gap))
            .child(notice.flex_1())
            .child(self.inspection_retry_button(window, cx, palette))
    }

    pub(super) fn inspection_retry_button(
        &self,
        window: &Window,
        cx: &Context<Self>,
        palette: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let mut retry = Button::new("retry-inspection", "Retry", Tone::Standard);
        let enabled = self.can_navigate() && self.core.source_workspace_can_retry_inspection();
        if enabled {
            retry.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                let Some(id) = root.core.source_workspace_entry_id() else {
                    return;
                };
                if root.retry_inspection(id, cx) {
                    // The control is replaced by inspection progress.
                    window.focus(&root.focus, cx);
                }
            })));
        }
        let retry = retry.render(palette, window);
        if enabled {
            retry.track_focus(&self.inspection_retry_focus)
        } else {
            retry
        }
    }

    fn can_drop_files(&self) -> bool {
        self.can_open_files() || self.can_add_queue_files()
    }

    pub(super) fn can_add_queue_files(&self) -> bool {
        self.can_navigate()
            && self.core.queue_origin().is_some()
            && self.core.can_accept_source_paths()
    }

    pub(super) fn add_queue_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_add_queue_files() {
            return;
        }
        let progress = &mut self.lifecycle.progress_wake;
        if matches!(
            self.core
                .queue_action(app_core::app::QueueAction::AddFiles, || progress.begin()),
            app_core::app::queue::QueueEffect::AddFiles
        ) {
            window.focus(&self.open_focus, cx);
            self.start_file_dialog(
                FileDialogRequest::OpenSources {
                    initial_directory: None,
                    target: DialogTarget::SourceInput,
                },
                window,
                cx,
            );
        }
    }

    pub(super) fn accept_drop(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let allowed = self.can_drop_files() && !paths.paths().is_empty();
        let Some(origin) = self.intake.external_drop.take(&self.core, allowed) else {
            return;
        };
        self.apply_dialog(
            origin,
            FileDialogCompletion {
                target: DialogTarget::SourceInput,
                outcome: DialogOutcome::SelectedMany(paths.paths().to_vec()),
            },
        );
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn invalidate_drag(&mut self) {
        self.intake.external_drop.invalidate();
    }

    pub(super) fn start_file_dialog(
        &mut self,
        request: FileDialogRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lifecycle.exit != ExitState::Open || self.intake.file_dialog.is_pending() {
            return;
        }
        self.invalidate_drag();
        let request = self.core.prepare_file_dialog_request(request);
        let target = request.target();
        let origin = InputDialogOrigin::capture(&self.core);
        match self.intake.file_dialog.request(request) {
            Ok(()) => {
                self.intake.dialog_origin = Some(origin);
                self.intake.browse_pending = target.output().is_some();
                self.intake.picker_focus =
                    window.focused(cx).or_else(|| Some(self.open_focus.clone()));
            }
            Err(FileDialogStartError::AlreadyPending) => return,
            Err(error) => self.apply_dialog(
                origin,
                FileDialogCompletion {
                    target,
                    outcome: DialogOutcome::Failed(error.to_string()),
                },
            ),
        }
        cx.notify();
    }

    fn apply_dialog(&mut self, origin: InputDialogOrigin, completion: FileDialogCompletion) {
        if completion.target == DialogTarget::OutputFolder {
            self.settle_output_folder(completion.outcome);
            return;
        }
        if matches!(
            completion.target,
            DialogTarget::ThemeImport | DialogTarget::ThemeExport
        ) {
            self.settle_theme_dialog(completion);
            return;
        }
        let before = self.core.settings().clone();
        let wake = self.lifecycle.wake.clone();
        self.core
            .settle_native_dialog(origin, completion, move || background::notify(&wake));
        self.persist_changed_settings(&before);
    }

    pub(super) fn poll_file_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(completion) = self.intake.file_dialog.poll() else {
            return;
        };
        self.intake.browse_pending = false;
        let origin = self.intake.dialog_origin.take();
        if let Some(origin) = origin.filter(|_| !self.core.is_closing()) {
            self.apply_dialog(origin, completion);
        }
        if let Some(focus) = self.intake.picker_focus.take() {
            if self.lifecycle.exit == ExitState::Open {
                // Restore the initiating control when still actionable; otherwise use the root.
                if self.can_open_files() || self.can_add_queue_files() || focus != self.open_focus {
                    window.focus(&focus, cx);
                } else {
                    window.focus(&self.focus, cx);
                }
            } else if self.lifecycle.exit == ExitState::Confirming {
                self.previous_focus = Some(focus);
                self.confirmation_modal.focus_cancel(window, cx);
            }
        }
        cx.notify();
    }

    fn close_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lifecycle.exit != ExitState::Open
            || self.intake.file_dialog.is_pending()
            || !matches!(
                self.core.navigation(),
                NavigationState::SourceWorkspace { .. }
            )
        {
            return;
        }
        let entry_id = self.core.source_workspace_entry_id();
        let returns_to_queue = self.core.source_workspace_return_to().is_some();
        let from_fix = self.core.fix_origin().is_some();
        self.core.close_source();
        self.resume_frame_position(cx);
        self.invalidate_drag();
        if from_fix {
            let focus = if self
                .core
                .start_status()
                .is_some_and(|status| status.first_fix.is_some())
            {
                &self.queue_ui.fix_focus
            } else {
                &self.queue_ui.primary_focus
            };
            window.focus(focus, cx);
        } else if returns_to_queue
            && let Some(focus) = entry_id.and_then(|id| self.queue_ui.pending_edit_focus(id))
        {
            window.focus(focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(super) fn reset_drop_if_inactive(&mut self, cx: &Context<Self>) {
        if !cx.has_active_drag() {
            self.intake.external_drop.reset();
        }
    }

    pub(super) fn valid_drop(&self) -> bool {
        self.can_drop_files() && self.intake.external_drop.is_current(&self.core)
    }

    pub(super) fn drop_exit(&mut self, cx: &mut Context<Self>) {
        self.intake.external_drop.reset();
        cx.notify();
    }

    pub(super) fn observe_drop(
        &mut self,
        event: &gpui::DragMoveEvent<ExternalPaths>,
        cx: &mut Context<Self>,
    ) {
        let allowed = self.can_drop_files() && !event.drag(cx).paths().is_empty();
        if self.intake.external_drop.observe(&self.core, allowed) {
            cx.notify();
        }
    }
}

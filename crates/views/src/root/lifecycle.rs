//! Foreground wake subscription, worker settlement and graceful close.
use super::ApolloRoot;
use crate::settings_file::CloseStatus;
use ::ui::{
    components::{self, ActionState, Button, Tone},
    design::Palette,
};
use app_core::{
    app::{background, discovery::MediaToolsState},
    progress_wake::MediaProgressWakeOwner,
    settings,
};
use gpui::{Context, InteractiveElement, Task, Window, div, prelude::*};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ExitState {
    Open,
    Confirming,
    Settling,
    Failed,
}

pub(super) struct ForegroundLifecycle {
    pub(super) exit: ExitState,
    pub(super) wake: async_channel::Sender<()>,
    pub(super) progress_wake: MediaProgressWakeOwner,
    // Dropping the root cancels its subscription and closes the wake receiver.
    _background_task: Task<()>,
}

impl ForegroundLifecycle {
    pub(super) fn new(window: &mut Window, cx: &mut Context<ApolloRoot>) -> Self {
        let (wake, receiver) = background::wake_channel();
        let progress_sender = wake.clone();
        let progress_wake =
            MediaProgressWakeOwner::new(move || background::notify(&progress_sender));
        let task = cx.spawn_in(window, async move |root, cx| {
            while receiver.recv().await.is_ok() {
                if root.update_in(cx, ApolloRoot::settle_background).is_err() {
                    break;
                }
            }
        });
        Self {
            exit: ExitState::Open,
            wake,
            progress_wake,
            _background_task: task,
        }
    }
}

impl ApolloRoot {
    pub(super) fn install_close_handler(window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            // Defer the decision until GPUI has returned the window to the app.
            let _ = weak.update(cx, |root, cx| {
                if root.lifecycle.exit == ExitState::Open {
                    cx.defer_in(window, ApolloRoot::request_close);
                }
            });
            false
        });
    }

    pub(super) fn retry_discovery(&mut self) -> bool {
        if self.lifecycle.exit != ExitState::Open
            || self.core.discovery().is_pending()
            || !matches!(
                self.core.discovery().state(),
                MediaToolsState::Unavailable(_)
            )
        {
            return false;
        }
        let sender = self.lifecycle.wake.clone();
        self.core
            .start_discovery(move || background::notify(&sender));
        true
    }

    pub(super) fn settle_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lifecycle.exit == ExitState::Failed {
            return;
        }
        let previous_queue_revision = self.core.queue_origin().map(|_| {
            self.core
                .queue()
                .projection_revision(self.core.discovery().upscale_capabilities())
        });
        self.poll_file_dialog(window, cx);
        let theme_changed = self.settle_theme_work();
        let finished_changed = self.settle_finished();
        let wake = self.lifecycle.wake.clone();
        let settings_changed =
            self.settings_file
                .poll(self.core.settings(), settings::settings_path, move || {
                    background::notify(&wake)
                });
        let progress = &mut self.lifecycle.progress_wake;
        if self.core.is_closing() {
            if self.core.poll_shutdown(|| progress.begin())
                && !self.checking_finished()
                && !self.intake.is_pending()
                && !self.appearance.theme_work.is_pending()
                && self.settings_file.close_status() != CloseStatus::Pending
            {
                if self.core.shutdown_failure().is_some()
                    || self.settings_file.close_status() == CloseStatus::Failed
                {
                    self.lifecycle.exit = ExitState::Failed;
                    window.focus(&self.dialog_focus, cx);
                    cx.notify();
                } else {
                    window.remove_window();
                }
            }
        } else {
            let last_operation = self.core.settings().last_operation();
            let changed = self.core.poll_background(|| progress.begin());
            if self.core.settings().last_operation() != last_operation {
                self.settings_file.mark_dirty();
                self.persist_settings();
            }
            let frame_changed = self.settle_frame_work(window, cx);
            if !changed
                && !frame_changed
                && !settings_changed
                && !theme_changed
                && !finished_changed
            {
                return;
            }
            if previous_queue_revision.is_some_and(|before| {
                before
                    != self
                        .core
                        .queue()
                        .projection_revision(self.core.discovery().upscale_capabilities())
            }) {
                self.reconcile_queue_focus(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lifecycle.exit != ExitState::Open {
            return;
        }
        if self.settings_ui.shortcut_edit.is_some() {
            self.dismiss_shortcut_edit(window, cx);
        }
        if self.settings_ui.theme_remove_id.is_some() {
            self.resolve_theme_removal(false, window, cx);
        }
        if self.queue_ui.has_confirmation() {
            self.resolve_queue_confirmation(false, window, cx);
        }
        if self.queue_ui.has_removal() {
            self.resolve_queue_removal(false, window, cx);
        }
        self.invalidate_drag();
        if !self.core.has_unfinished_work() {
            self.begin_close(window, cx);
        } else {
            self.previous_focus = window.focused(cx);
            self.lifecycle.exit = ExitState::Confirming;
            self.confirmation_modal.focus_cancel(window, cx);
            cx.notify();
        }
    }

    pub(super) fn dismiss_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lifecycle.exit != ExitState::Confirming {
            return;
        }
        self.lifecycle.exit = ExitState::Open;
        let focus = self
            .previous_focus
            .take()
            .unwrap_or_else(|| self.focus.clone());
        // The retry action may have disappeared while background discovery settled.
        if (focus == self.retry_focus
            && !matches!(
                self.core.discovery().state(),
                MediaToolsState::Unavailable(_)
            ))
            || (focus == self.open_focus && !self.can_open_files() && !self.can_add_queue_files())
            || (focus == self.inspection_retry_focus
                && !self.core.source_workspace_can_retry_inspection())
        {
            window.focus(&self.focus, cx);
        } else {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn begin_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.core.begin_shutdown() {
            self.cancel_appearance_drags(cx);
            self.flush_settings_on_close(window, cx);
            self.frame_ui.clear_preview(window);
            self.lifecycle.exit = ExitState::Settling;
            self.previous_focus = None;
            window.focus(&self.focus, cx);
            cx.notify();
            self.settle_background(window, cx);
        }
    }

    pub(super) fn discovery_retry_button(
        &self,
        window: &Window,
        cx: &Context<Self>,
        palette: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let mut retry = Button::new("retry-tools", "Retry", Tone::Standard);
        if self.lifecycle.exit == ExitState::Open && !self.core.discovery().is_pending() {
            retry.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                if root.retry_discovery() {
                    window.focus(&root.focus, cx);
                    cx.notify();
                }
            })));
        }
        retry.render(palette, window).track_focus(&self.retry_focus)
    }

    /// Missing tools do not block intake. Opened files wait in the queue and
    /// inspection resumes once Retry finds a complete FFmpeg/FFprobe pair.
    pub(super) fn tools_unavailable_landing(
        &self,
        has_source: bool,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let MediaToolsState::Unavailable(error) = self.core.discovery().state() else {
            return self.discovery_view(palette, window, cx);
        };
        let error = ::media::media::error::MediaError::from_tools_error(error);
        components::centered_state(
            components::StateIcon::Error,
            "Media tools unavailable",
            format!(
                "{} {}",
                error.message(),
                error.guidance().unwrap_or_default()
            ),
            Some(
                div()
                    .id("tools-unavailable-actions")
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(::ui::design::ui_px(::ui::design::METRICS.action_gap))
                    .child(self.render_open_button(has_source, palette, window, cx))
                    .child(self.discovery_retry_button(window, cx, palette)),
            ),
            palette,
        )
    }

    pub(super) fn discovery_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        match self.core.discovery().state() {
            MediaToolsState::Ready(_) => div(),
            MediaToolsState::Discovering => {
                components::centered_spinner("discover-tools", "Discovering media tools", palette)
            }
            MediaToolsState::Unavailable(error) => {
                let error = ::media::media::error::MediaError::from_tools_error(error);
                components::centered_state(
                    components::StateIcon::Error,
                    "Media tools unavailable",
                    format!(
                        "{} {}",
                        error.message(),
                        error.guidance().unwrap_or_default()
                    ),
                    Some(self.discovery_retry_button(window, cx, palette)),
                    palette,
                )
            }
        }
    }

    pub(super) fn exit_confirmation_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let mut keep = Button::new("keep-working", "Keep working", Tone::Standard);
        keep.state = ActionState::Enabled(Box::new(
            cx.listener(|root, _, window, cx| root.dismiss_close(window, cx)),
        ));
        let mut exit = Button::new("confirm-exit", "Exit", Tone::Primary);
        exit.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
            if root.lifecycle.exit == ExitState::Confirming {
                root.begin_close(window, cx);
            }
        })));
        let message = "Cancel unfinished jobs and exit? Completed files are kept.";
        self.confirmation_modal
            .render("Exit Apollo?", message, keep, exit, palette, window)
    }

    pub(super) fn exit_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        match self.lifecycle.exit {
            ExitState::Settling => {
                components::centered_spinner("shutdown", "Closing Apollo", palette)
            }
            ExitState::Failed => {
                let settings_failed = self.settings_file.close_status() == CloseStatus::Failed;
                let mut exit = Button::new(
                    "acknowledge-close",
                    if settings_failed {
                        "Exit without saving"
                    } else {
                        "Exit"
                    },
                    if settings_failed {
                        Tone::Standard
                    } else {
                        Tone::Primary
                    },
                );
                exit.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, _| {
                    if root.lifecycle.exit == ExitState::Failed {
                        window.remove_window();
                    }
                })));
                let mut message =
                    "Existing output files are kept. Check the diagnostic before exiting."
                        .to_owned();
                if let Some(error) = self.core.shutdown_failure() {
                    message.push_str("\n\n");
                    message.push_str(&error.to_string());
                }
                let (title, action) = if settings_failed {
                    message.push_str("\n\nYour latest preferences have not been saved.");
                    if let Some(error) = self.settings_file.error() {
                        message.push_str("\n\n");
                        message.push_str(error);
                    }
                    let mut retry =
                        Button::new("retry-close-settings", "Retry saving", Tone::Primary);
                    retry.state =
                        ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                            if root.lifecycle.exit == ExitState::Failed {
                                root.lifecycle.exit = ExitState::Settling;
                                root.persist_settings();
                                window.focus(&root.focus, cx);
                                cx.notify();
                                root.settle_background(window, cx);
                            }
                        })));
                    (
                        "Could not save preferences",
                        div()
                            .id("close-settings-actions")
                            .flex()
                            .flex_wrap()
                            .gap(::ui::design::ui_px(::ui::design::METRICS.related))
                            .child(exit.render(palette, window))
                            .child(
                                retry
                                    .render(palette, window)
                                    .track_focus(&self.dialog_focus),
                            ),
                    )
                } else {
                    (
                        "A job failed while closing",
                        exit.render(palette, window).track_focus(&self.dialog_focus),
                    )
                };
                components::centered_state(
                    components::StateIcon::Error,
                    title,
                    message,
                    Some(action),
                    palette,
                )
            }
            ExitState::Open | ExitState::Confirming => div(),
        }
    }
}

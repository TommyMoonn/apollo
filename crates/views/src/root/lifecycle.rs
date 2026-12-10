//! Foreground wake subscription, worker settlement and graceful close.
use std::time::Instant;

use super::ApolloRoot;
use crate::{platform::native::WindowOwner, queue::WaitingControls};
use ::ui::{
    components::{self, ActionState, Button, Tone},
    design::Palette,
};
use app_core::{
    app::{background, discovery::MediaToolsState},
    progress_wake::MediaProgressWakeOwner,
};
use gpui::{Context, InteractiveElement, Task, Window, div};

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
        self.poll_file_dialog(window, cx);
        let progress = &mut self.lifecycle.progress_wake;
        if self.core.is_closing() {
            if self.core.poll_shutdown(|| progress.begin()) && !self.intake.is_pending() {
                if self.core.shutdown_failure().is_some() {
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
                self.settings_dirty = true;
                self.persist_settings();
            }
            self.resume_frame_position(cx);
            let wake = self.lifecycle.wake.clone();
            let frame_changed = self
                .core
                .poll_frame_position(Instant::now(), move || background::notify(&wake));
            let wake = self.lifecycle.wake.clone();
            let copy_changed = self.core.poll_frame_copy(
                WindowOwner::from_window(window)
                    .ok()
                    .map(WindowOwner::native_handle),
                move || background::notify(&wake),
            );
            if !changed && !frame_changed && !copy_changed {
                return;
            }
            if self.can_navigate()
                && self.core.queue_origin().is_some()
                && let Some(focused) = window.focused(cx)
                && let Some((&(id, action), _)) = self
                    .waiting_focus
                    .iter()
                    .find(|(_, handle)| **handle == focused)
            {
                match WaitingControls::for_job(self.core.queue().scheduler(), id) {
                    Some(controls) if !controls.allows(action) => {
                        self.focus_waiting_after(id, controls.index, action, window, cx)
                    }
                    None => window.focus(&self.queue_back_focus, cx),
                    _ => {}
                }
            }
            cx.notify();
        }
    }

    pub(super) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lifecycle.exit != ExitState::Open {
            return;
        }
        if self.shortcut_edit.is_some() {
            self.dismiss_shortcut_edit(window, cx);
        }
        if self.theme_remove_id.is_some() {
            self.resolve_theme_removal(false, window, cx);
        }
        if self.queue_confirmation.is_some() {
            self.resolve_queue_confirmation(false, window, cx);
        }
        if self.queue_removal.is_some() {
            self.resolve_queue_removal(false, window, cx);
        }
        if self.bulk_edit_confirmation.is_some() {
            self.resolve_bulk_edit_confirmation(false, window, cx);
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
        {
            window.focus(&self.focus, cx);
        } else {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn begin_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.core.begin_shutdown() {
            self.window_geometry_save = None;
            let before = self.core.settings().clone();
            self.capture_window_geometry(window, cx);
            self.persist_changed_settings(&before);
            self.persist_settings();
            self.frame_preview.clear(window);
            self.lifecycle.exit = ExitState::Settling;
            self.previous_focus = None;
            window.focus(&self.focus, cx);
            cx.notify();
            self.settle_background(window, cx);
        }
    }

    pub(super) fn discovery_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        match self.core.discovery().state() {
            MediaToolsState::Ready(_) => div(),
            MediaToolsState::Unavailable(error) => {
                let mut retry = Button::new("retry-tools", "Retry", Tone::Standard);
                if self.lifecycle.exit == ExitState::Open && !self.core.discovery().is_pending() {
                    retry.state =
                        ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                            if root.retry_discovery() {
                                if root.core.discovery().ready().is_some() {
                                    window.focus(&root.focus, cx);
                                }
                                cx.notify();
                            }
                        })));
                }
                let error = ::media::media::error::MediaError::from_tools_error(error);
                components::centered_state(
                    components::StateIcon::Error,
                    "Media tools unavailable",
                    format!(
                        "{} {}",
                        error.message(),
                        error.guidance().unwrap_or_default()
                    ),
                    Some(retry.render(palette, window).track_focus(&self.retry_focus)),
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
        let message = if self.core.queue_bulk_edit_dirty() {
            "Discard unapplied bulk settings, cancel unfinished jobs and exit? Completed files are kept."
        } else {
            "Cancel unfinished jobs and exit? Completed files are kept."
        };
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
                let mut exit = Button::new("acknowledge-close", "Exit", Tone::Primary);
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
                components::centered_state(
                    components::StateIcon::Error,
                    "A job failed while closing",
                    message,
                    Some(exit.render(palette, window).track_focus(&self.dialog_focus)),
                    palette,
                )
            }
            ExitState::Open | ExitState::Confirming => div(),
        }
    }
}

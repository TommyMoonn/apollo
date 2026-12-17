//! Queue controls, row focus, native action dispatch and confirmation presentation.
mod finished;
use super::ApolloRoot;
use crate::queue::{
    self, FinishedAction, QueueDrag, QueueDragItem, WaitingAction, WaitingControls,
};
use ::ui::{
    components::{self, ActionState, Button, ProgressState, Tone},
    design::{METRICS as M, Palette, TextRole, ui_px},
};
use app_core::{
    app::{
        QueueAction,
        queue::{
            QueueConfirmation, QueueEffect, QueueRemoval, WaitingTarget, entries::QueueEntryId,
        },
    },
    queue::JobId,
    settings::shortcuts::Command,
};
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*};
use std::collections::{HashMap, HashSet};

/// The active job owns progress through cancellation settlement, even after the queue is stopped.
pub(super) fn queue_progress_state(
    run_state: app_core::queue::QueueRunState,
    active: bool,
    cancelling: bool,
    finalizing: bool,
    fraction: Option<f32>,
) -> ProgressState<'static> {
    if active || cancelling {
        ProgressState::Active {
            label: if cancelling {
                "Cancelling queue job"
            } else if finalizing {
                "Finalizing output"
            } else {
                "Processing queue"
            },
            fraction: if cancelling {
                None
            } else {
                queue::unsettled_fraction(fraction)
            },
        }
    } else if run_state != app_core::queue::QueueRunState::Stopped {
        ProgressState::Waiting("Waiting to process queue")
    } else {
        ProgressState::Idle
    }
}

pub(super) struct QueuePresentation {
    drag: QueueDrag,
    viewport: queue::RowViewport,
    projection: queue::QueueProjection,
    drag_scroll_armed: bool,
    queue_confirmation: Option<(QueueConfirmation, String)>,
    active_cancel_focus: FocusHandle,
    clear_finished_focus: FocusHandle,
    queue_removal: Option<(QueueRemoval, String, Option<usize>)>,
    queue_cancel_focus: FocusHandle,
    queue_back_focus: FocusHandle,
    pub(super) primary_focus: FocusHandle,
    pub(super) fix_focus: FocusHandle,
    pub(super) focus_fix: Option<QueueEntryId>,
    waiting_focus: HashMap<(JobId, WaitingAction), FocusHandle>,
    finished_focus: HashMap<(JobId, FinishedAction), FocusHandle>,
    pending_entry_focus: HashMap<(QueueEntryId, WaitingAction), FocusHandle>,
    inspection_retry_focus: HashMap<QueueEntryId, FocusHandle>,
    expanded_failure: Option<JobId>,
    finished: finished::FinishedWork,
    deferred_finished_wake: bool,
}

impl QueuePresentation {
    pub(super) fn new(cx: &Context<ApolloRoot>) -> Self {
        Self {
            drag: QueueDrag::new(cx.entity_id()),
            viewport: queue::RowViewport::new(cx.entity_id()),
            projection: queue::QueueProjection::default(),
            drag_scroll_armed: false,
            queue_confirmation: None,
            active_cancel_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            clear_finished_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            queue_removal: None,
            queue_cancel_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            primary_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            fix_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            focus_fix: None,
            queue_back_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            waiting_focus: HashMap::new(),
            finished_focus: HashMap::new(),
            pending_entry_focus: HashMap::new(),
            inspection_retry_focus: HashMap::new(),
            expanded_failure: None,
            finished: finished::FinishedWork::default(),
            deferred_finished_wake: false,
        }
    }

    pub(super) fn has_confirmation(&self) -> bool {
        self.queue_confirmation.is_some()
    }

    pub(super) fn has_removal(&self) -> bool {
        self.queue_removal.is_some()
    }

    pub(super) fn back_focus(&self) -> &FocusHandle {
        &self.queue_back_focus
    }

    pub(super) fn pending_edit_focus(&self, id: QueueEntryId) -> Option<&FocusHandle> {
        self.pending_entry_focus.get(&(id, WaitingAction::Edit))
    }
}

impl ApolloRoot {
    fn waiting_groups(&self) -> [Vec<WaitingTarget>; 2] {
        [
            self.core
                .queue()
                .scheduler()
                .waiting_jobs()
                .map(|job| WaitingTarget::Admitted(job.id()))
                .collect(),
            self.core
                .queue()
                .pending_entry_ids()
                .map(WaitingTarget::Pending)
                .collect(),
        ]
    }

    pub(super) fn reset_queue_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.queue_ui.drag.active()
            && (!cx.has_active_drag()
                || !window.is_window_active()
                || !self.can_navigate()
                || self.core.queue_origin().is_none())
        {
            self.queue_ui.drag.clear();
            cx.stop_active_drag(window);
        }
    }

    pub(super) fn cancel_queue_drag(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.queue_ui.drag.clear() {
            return false;
        }
        cx.stop_active_drag(window);
        cx.notify();
        true
    }

    pub(super) fn observe_queue_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.queue_ui.drag.active() {
            return;
        }
        if cx.active_drag_cursor_style() != Some(gpui::CursorStyle::ClosedHand) {
            cx.set_active_drag_cursor_style(gpui::CursorStyle::ClosedHand, window);
        }
        if self.queue_ui.drag.update(window.mouse_position()) {
            cx.notify();
        }
        self.arm_queue_drag_scroll(window, cx);
    }

    fn arm_queue_drag_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.queue_ui.drag_scroll_armed || !self.queue_ui.drag.active() {
            return;
        }
        self.queue_ui.drag_scroll_armed = true;
        // on_next_frame wakes the platform even from input callbacks;
        // request_animation_frame requires an active paint/prepaint view.
        cx.on_next_frame(window, |root, window, cx| {
            root.queue_ui.drag_scroll_armed = false;
            if !root.queue_ui.drag.active() || !cx.has_active_drag() || !window.is_window_active() {
                return;
            }
            if root.queue_ui.drag.scroll_at_edge(window.mouse_position()) {
                root.page_scroll.stop();
                root.queue_ui.drag.update(window.mouse_position());
                cx.notify();
                root.arm_queue_drag_scroll(window, cx);
            }
        });
    }

    pub(super) fn finish_queue_drag(
        &mut self,
        item: QueueDragItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            self.queue_ui.drag.clear();
            cx.notify();
            return;
        }
        let groups = self.waiting_groups();
        if self.queue_ui.drag.sync(
            Some(&groups),
            self.page_scroll.handle(),
            window.viewport_size(),
        ) {
            cx.notify();
            return;
        }
        let current = groups.iter().find(|group| group.contains(&item.0));
        if let Some((earlier, distance)) = self.queue_ui.drag.finish(
            item,
            window.mouse_position(),
            current.map_or(&[], Vec::as_slice),
        ) {
            // Exact group identity was rechecked above. No worker or event can
            // advance the scheduler between these synchronous adjacent moves.
            for _ in 0..distance {
                let moved = match item.0 {
                    WaitingTarget::Pending(id) => self.core.move_pending_entry(id, earlier),
                    WaitingTarget::Admitted(id) => {
                        let action = if earlier {
                            QueueAction::MoveEarlier(id)
                        } else {
                            QueueAction::MoveLater(id)
                        };
                        let progress = &mut self.lifecycle.progress_wake;
                        matches!(
                            self.core.queue_action(action, || progress.begin()),
                            QueueEffect::Handled(true)
                        )
                    }
                };
                if !moved {
                    break;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn start_explanation(
        &self,
        message: String,
        target: Option<WaitingTarget>,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        // Missing tools block every file. The explanation row names the missing
        // tool and carries discovery Retry, rather than a separate panel.
        let tools_error = match self.core.discovery().state() {
            app_core::app::discovery::MediaToolsState::Unavailable(error) if target.is_none() => {
                Some(::media::media::error::MediaError::from_tools_error(error))
            }
            _ => None,
        };
        let message = tools_error
            .as_ref()
            .map_or(message, |error| error.message().to_owned());
        let mut row = div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .h(gpui::px(2. * TextRole::Status.resolve().line_height).max(ui_px(M.primary_height)))
            .gap(ui_px(M.action_gap))
            .child(
                TextRole::Status
                    .apply(div())
                    .flex_1()
                    .min_w_0()
                    .id("start-explanation")
                    .role(gpui::Role::Status)
                    .aria_label(message.clone())
                    .line_clamp(2)
                    .text_color(gpui::rgba(if target.is_some() {
                        palette.status_negative
                    } else {
                        palette.foreground
                    }))
                    .child(message),
            );
        if let Some(target) = target {
            // In the file's own workspace the fix is Retry itself: one action in
            // the same slot, never a second button for the same problem.
            let retry = match target {
                WaitingTarget::Pending(id)
                    if self.core.queue_origin().is_none()
                        && self.core.source_workspace_entry_id() == Some(id)
                        && self.core.can_retry_inspection(id) =>
                {
                    Some(id)
                }
                _ => None,
            };
            let mut fix = Button::new(
                "first-fix",
                if retry.is_some() {
                    "Retry"
                } else {
                    "Fix first"
                },
                Tone::Standard,
            );
            fix.alternate_labels = &["Fix first", "Retry"];
            if self.can_navigate() {
                fix.state = ActionState::Enabled(match retry {
                    Some(id) => Box::new(cx.listener(move |root, _, window, cx| {
                        if root.retry_inspection(id, cx) {
                            window.focus(&root.focus, cx);
                        }
                    })),
                    None => Box::new(cx.listener(move |root, _, window, cx| {
                        root.open_first_fix(target, window, cx);
                    })),
                });
            }
            row = row.child(
                fix.render(palette, window)
                    .track_focus(&self.queue_ui.fix_focus),
            );
        } else if tools_error.is_some() {
            row = row.child(self.discovery_retry_button(window, cx, palette));
        }
        row
    }

    fn open_first_fix(
        &mut self,
        target: WaitingTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || self.core.start_status().and_then(|status| status.first_fix) != Some(target)
        {
            return;
        }
        let source = self
            .core
            .active_operation()
            .and_then(|_| self.core.source_workspace_entry_id());
        if let WaitingTarget::Pending(id) = target
            && source == Some(id)
            && self.core.source_workspace_error().is_none()
        {
            self.focus_output(window, cx);
            return;
        }
        let opened = self.core.open_start_fix(target);
        self.invalidate_drag();
        self.resume_frame_position(cx);
        if opened && let Some(id) = self.core.source_workspace_entry_id() {
            self.queue_ui.focus_fix = Some(id);
            window.focus(&self.focus, cx);
        } else {
            // Failed probes have no editable draft. Offer the row's Retry, or
            // removal when the failure cannot be retried.
            cx.on_next_frame(window, move |root, window, cx| {
                if root.core.queue_origin().is_some() && root.can_navigate() {
                    let focus = match target {
                        WaitingTarget::Pending(id) => {
                            root.queue_ui.inspection_retry_focus.get(&id).or_else(|| {
                                root.queue_ui
                                    .pending_entry_focus
                                    .get(&(id, WaitingAction::Remove))
                            })
                        }
                        WaitingTarget::Admitted(id) => {
                            root.queue_ui.waiting_focus.get(&(id, WaitingAction::Edit))
                        }
                    };
                    window.focus(focus.unwrap_or(root.queue_ui.back_focus()), cx);
                }
            });
        }
        cx.notify();
    }

    fn queue_controls(&self) -> queue::Controls {
        queue::Controls::for_app(&self.core)
    }

    fn dispatch_queue_action(
        &mut self,
        action: QueueAction,
        expected_job: Option<JobId>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        if !self.queue_controls().allows(action, expected_job) {
            *self.core.queue_action_error_mut() =
                Some("The queue has changed. Check its current state before trying again.".into());
            cx.notify();
            return;
        }
        let progress = &mut self.lifecycle.progress_wake;
        if matches!(
            self.core.queue_action(action, || progress.begin()),
            app_core::app::queue::QueueEffect::Handled(false)
        ) {
            self.core.queue_action_error_mut().get_or_insert_with(|| "The action could not be completed. Check the current queue state and try again if available.".into());
        }
        cx.notify();
    }

    fn dispatch_waiting_action(
        &mut self,
        id: JobId,
        action: WaitingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let Some(controls) = WaitingControls::for_job(self.core.queue().scheduler(), id) else {
            *self.core.queue_action_error_mut() = Some("This job is no longer waiting.".into());
            window.focus(&self.queue_ui.queue_back_focus, cx);
            cx.notify();
            return;
        };
        if !controls.allows(action) {
            *self.core.queue_action_error_mut() =
                Some("The waiting order has changed. Choose an available move.".into());
            self.focus_waiting_after(id, controls.index, action, window, cx);
            cx.notify();
            return;
        }
        let target = WaitingTarget::Admitted(id);
        if action == WaitingAction::Remove {
            if let Some(focus) = self.queue_ui.waiting_focus.get(&(id, action)) {
                window.focus(focus, cx);
            }
            self.request_queue_removal(Some(target), window, cx);
            return;
        }
        if action == WaitingAction::Duplicate {
            self.core.duplicate_waiting(target);
            cx.notify();
            return;
        }
        if action == WaitingAction::Edit {
            if self.core.open_waiting_job(id) {
                if let Some(entry) = self.core.source_workspace_entry_id() {
                    self.queue_ui
                        .pending_entry_focus
                        .entry((entry, WaitingAction::Edit))
                        .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
                }
                self.invalidate_drag();
                self.resume_frame_position(cx);
                window.focus(&self.focus, cx);
            }
            cx.notify();
            return;
        }
        let Some(command) = action.command(id) else {
            return;
        };
        let progress = &mut self.lifecycle.progress_wake;
        match self.core.queue_action(command, || progress.begin()) {
            QueueEffect::Handled(true) => {
                self.focus_waiting_after(id, controls.index, action, window, cx)
            }
            _ => {
                self.core.queue_action_error_mut().get_or_insert_with(|| {
                    "The waiting job could not be changed. Check the queue and try again.".into()
                });
            }
        }
        cx.notify();
    }

    fn dispatch_pending_action(
        &mut self,
        id: QueueEntryId,
        action: WaitingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let target = WaitingTarget::Pending(id);
        if !self.core.queue().can_remove(target) {
            return;
        }
        match action {
            WaitingAction::Remove => {
                if let Some(focus) = self.queue_ui.pending_entry_focus.get(&(id, action)) {
                    window.focus(focus, cx);
                }
                self.request_queue_removal(Some(target), window, cx);
            }
            WaitingAction::Duplicate => {
                self.core.duplicate_waiting(target);
            }
            WaitingAction::Earlier | WaitingAction::Later => {
                if self
                    .core
                    .move_pending_entry(id, action == WaitingAction::Earlier)
                {
                    *self.core.queue_action_error_mut() = None;
                    let ids: Vec<_> = self.core.queue().pending_entry_ids().collect();
                    let Some(index) = ids.iter().position(|entry| *entry == id) else {
                        return;
                    };
                    let focus_action = match action {
                        WaitingAction::Earlier if index == 0 => WaitingAction::Later,
                        WaitingAction::Later if index + 1 == ids.len() => WaitingAction::Earlier,
                        _ => action,
                    };
                    if let Some(focus) = self.queue_ui.pending_entry_focus.get(&(id, focus_action))
                    {
                        window.focus(focus, cx);
                    }
                }
            }
            WaitingAction::Edit => {
                if self.core.open_queue_entry(id) {
                    self.invalidate_drag();
                    self.resume_frame_position(cx);
                    window.focus(&self.focus, cx);
                }
            }
        }
        cx.notify();
    }

    fn retry_pending_inspection(
        &mut self,
        id: QueueEntryId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.core.queue_origin().is_none() || !self.retry_inspection(id, cx) {
            return;
        }
        // The retry control leaves the row. A retried entry keeps its editable
        // draft, so focus stays on the same file's Edit settings.
        if let Some(focus) = self
            .queue_ui
            .pending_entry_focus
            .get(&(id, WaitingAction::Edit))
        {
            window.focus(focus, cx);
        }
    }

    fn request_queue_removal(
        &mut self,
        target: Option<WaitingTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let (removal, message, index) = if let Some(target) = target {
            if !self.core.queue().can_remove(target) {
                return;
            }
            let Some(name) = self.core.queue().waiting_name(target) else {
                return;
            };
            let index = match target {
                WaitingTarget::Pending(id) => self
                    .core
                    .queue()
                    .pending_entry_ids()
                    .position(|entry| entry == id),
                WaitingTarget::Admitted(id) => self
                    .core
                    .queue()
                    .scheduler()
                    .waiting_jobs()
                    .position(|job| job.id() == id),
            };
            (
                QueueRemoval::One(target),
                format!(
                    "Remove {name} and its configuration from the queue? The source and existing output files are kept."
                ),
                index,
            )
        } else {
            let Some(QueueRemoval::All(targets)) = self.core.queue().removal_all() else {
                return;
            };
            let message = format!(
                "Remove {} unfinished jobs and their configurations? Finished records, source files and existing outputs are kept.",
                targets.len()
            );
            (QueueRemoval::All(targets), message, None)
        };
        self.invalidate_drag();
        self.previous_focus = window.focused(cx);
        self.queue_ui.queue_removal = Some((removal, message, index));
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    pub(super) fn resolve_queue_removal(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((removal, _, index)) = self.queue_ui.queue_removal.take() else {
            return;
        };
        let target = match &removal {
            QueueRemoval::One(target) => Some(*target),
            QueueRemoval::All(_) => None,
        };
        let previous = self.previous_focus.take();
        let changed = confirmed
            && self.can_navigate()
            && self.core.queue_origin().is_some()
            && self.core.confirm_queue_removal(removal);
        if confirmed && !changed {
            *self.core.queue_action_error_mut() =
                Some("The selected jobs are no longer eligible for removal.".into());
        } else if changed {
            *self.core.queue_action_error_mut() = None;
        }
        let surviving_focus = match target {
            Some(WaitingTarget::Pending(id)) => {
                if self.core.queue().can_remove(WaitingTarget::Pending(id)) {
                    previous.clone()
                } else {
                    queue::focus_after_removal(
                        self.core.queue().pending_entry_ids(),
                        index.unwrap_or(0),
                    )
                    .and_then(|id| {
                        self.queue_ui
                            .pending_entry_focus
                            .get(&(id, WaitingAction::Remove))
                            .cloned()
                    })
                }
            }
            Some(WaitingTarget::Admitted(id)) => {
                if self.core.queue().can_remove(WaitingTarget::Admitted(id)) {
                    previous.clone()
                } else {
                    queue::waiting_focus_after(
                        self.core.queue().scheduler(),
                        id,
                        index.unwrap_or(0),
                        WaitingAction::Remove,
                    )
                    .and_then(|key| self.queue_ui.waiting_focus.get(&key).cloned())
                }
            }
            None if !changed && self.core.queue().can_remove_all() => previous,
            None => None,
        };
        window.focus(
            &surviving_focus.unwrap_or_else(|| self.queue_ui.queue_back_focus.clone()),
            cx,
        );
        cx.notify();
    }

    pub(super) fn queue_removal_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let (removal, message, _) = self
            .queue_ui
            .queue_removal
            .as_ref()
            .expect("open queue removal");
        let (title, label) = match removal {
            QueueRemoval::One(_) => ("Remove job?", "Remove job"),
            QueueRemoval::All(_) => ("Remove all?", "Remove all"),
        };
        let mut keep = Button::new("keep-jobs", "Keep", Tone::Standard);
        keep.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_queue_removal(false, window, cx)
            })));
        let mut remove = Button::new("confirm-remove-jobs", label, Tone::Primary);
        remove.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_queue_removal(true, window, cx)
            })));
        self.confirmation_modal
            .render(title, message, keep, remove, palette, window)
    }

    pub(super) fn resume_finished_checks(&mut self) {
        if self.queue_ui.deferred_finished_wake && self.can_navigate() {
            self.queue_ui.deferred_finished_wake = false;
            app_core::app::background::notify(&self.lifecycle.wake);
        }
    }

    pub(super) fn settle_finished(&mut self) -> bool {
        // A confirmation or native picker temporarily owns focus. Keep the result
        // until dismissal, or drain it without effects once shutdown starts.
        if !self.core.is_closing() && !self.can_navigate() && self.core.queue_origin().is_some() {
            self.queue_ui.deferred_finished_wake = self.checking_finished();
            return false;
        }
        self.queue_ui.finished.settle(
            &mut self.core,
            &self.lifecycle.wake,
            crate::platform::native::ValidatedOutput::launch,
        )
    }

    pub(super) fn checking_finished(&self) -> bool {
        self.queue_ui.finished.active()
    }

    fn dispatch_finished_action(
        &mut self,
        id: JobId,
        action: FinishedAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        if self
            .queue_ui
            .finished
            .checking((id, action), self.core.navigation_revision())
        {
            return;
        }
        let Some(job) = self
            .core
            .queue()
            .scheduler()
            .jobs()
            .iter()
            .find(|job| job.id() == id)
        else {
            window.focus(&self.queue_ui.queue_back_focus, cx);
            cx.notify();
            return;
        };
        if !action.allows(job)
            || (action == FinishedAction::CopyDetails && self.queue_ui.expanded_failure != Some(id))
        {
            return;
        }
        if let Some(focus) = self.queue_ui.finished_focus.get(&(id, action)) {
            window.focus(focus, cx);
        }
        match action {
            FinishedAction::Details => {
                self.queue_ui.expanded_failure =
                    (self.queue_ui.expanded_failure != Some(id)).then_some(id);
            }
            FinishedAction::CopyDetails => {
                if let Some(details) = queue::failure_details(job) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(details));
                }
            }
            _ => {
                let Some(command) = action.command(id) else {
                    return;
                };
                let progress = &mut self.lifecycle.progress_wake;
                let effect = self.core.queue_action(command, || progress.begin());
                self.queue_ui.finished.request(
                    (id, action),
                    effect,
                    &mut self.core,
                    &self.lifecycle.wake,
                );
            }
        }
        cx.notify();
    }

    fn focus_waiting_after(
        &self,
        id: JobId,
        previous_index: usize,
        action: WaitingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target =
            queue::waiting_focus_after(self.core.queue().scheduler(), id, previous_index, action);
        let focus = target
            .and_then(|target| self.queue_ui.waiting_focus.get(&target))
            .unwrap_or(&self.queue_ui.queue_back_focus);
        window.focus(focus, cx);
    }

    fn request_queue_confirmation(
        &mut self,
        action: QueueAction,
        expected_job: Option<JobId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let (target, message, focus) = match action {
            QueueAction::CancelCurrent if self.queue_controls().allows(action, expected_job) => {
                let Some(id) = expected_job else {
                    return;
                };
                let Some(job) = self
                    .core
                    .queue()
                    .scheduler()
                    .jobs()
                    .iter()
                    .find(|job| job.id() == id)
                else {
                    return;
                };
                let path = &job.media().path;
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                (
                    QueueConfirmation::CancelJob(id),
                    format!(
                        "Cancel {name} ({})? Other queued jobs continue according to the current run state. Source and completed files are kept.",
                        job.operation().display_name()
                    ),
                    self.queue_ui.active_cancel_focus.clone(),
                )
            }
            QueueAction::CancelQueue if self.queue_controls().cancel_queue => {
                let target = self.core.queue().cancellation_targets();
                let QueueConfirmation::CancelQueue { jobs, pending } = &target else {
                    unreachable!()
                };
                let message = format!(
                    "Cancel {} unfinished jobs and stop processing? Jobs already finalizing will settle normally. Finished records, source files and completed files are kept.",
                    jobs.len() + pending.len()
                );
                (target, message, self.queue_ui.queue_cancel_focus.clone())
            }
            QueueAction::ClearFinished => {
                let target = self.core.queue().finished_targets();
                let QueueConfirmation::ClearFinished { jobs, pending } = &target else {
                    unreachable!()
                };
                let count = jobs.len() + pending.len();
                if count == 0 {
                    return;
                }
                (
                    target,
                    format!(
                        "Remove {count} finished records? Source and completed files are kept."
                    ),
                    self.queue_ui.clear_finished_focus.clone(),
                )
            }
            _ => return,
        };
        self.invalidate_drag();
        self.previous_focus = Some(focus);
        self.queue_ui.queue_confirmation = Some((target, message));
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    pub(super) fn resolve_queue_confirmation(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, _)) = self.queue_ui.queue_confirmation.take() else {
            return;
        };
        let previous = self.previous_focus.take();
        let active = match &target {
            QueueConfirmation::CancelJob(id) => Some(*id),
            _ => None,
        };
        let clearing = matches!(&target, QueueConfirmation::ClearFinished { .. });
        if confirmed && self.can_navigate() && self.core.queue_origin().is_some() {
            if self.core.confirm_queue_action(target) {
                *self.core.queue_action_error_mut() = None;
                if clearing {
                    let scheduler = self.core.queue().scheduler();
                    if self
                        .queue_ui
                        .expanded_failure
                        .is_some_and(|id| !scheduler.jobs().iter().any(|job| job.id() == id))
                    {
                        self.queue_ui.expanded_failure = None;
                    }
                    self.queue_ui.finished.prune(&self.core);
                }
            } else {
                let scheduler = self.core.queue().scheduler();
                let message = if active.is_some()
                    && scheduler.active_job() == active
                    && scheduler.is_finalizing()
                {
                    "Output is already finalizing and can no longer be cancelled."
                } else {
                    "The selected jobs are no longer eligible for this action."
                };
                *self.core.queue_action_error_mut() = Some(message.into());
            }
        }
        let survives = if clearing {
            let QueueConfirmation::ClearFinished { jobs, pending } =
                self.core.queue().finished_targets()
            else {
                unreachable!()
            };
            !jobs.is_empty() || !pending.is_empty()
        } else if let Some(id) = active {
            self.queue_controls().cancel_job == Some(id)
        } else {
            self.queue_controls().cancel_queue
        };
        let focus = if survives && self.can_navigate() {
            previous.unwrap_or_else(|| self.queue_ui.queue_back_focus.clone())
        } else {
            self.queue_ui.queue_back_focus.clone()
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn queue_confirmation_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let (target, message) = self
            .queue_ui
            .queue_confirmation
            .as_ref()
            .expect("open queue confirmation");
        let (title, label) = match target {
            QueueConfirmation::CancelJob(_) => ("Cancel job?", "Cancel job"),
            QueueConfirmation::CancelQueue { .. } => ("Cancel queue?", "Cancel queue"),
            QueueConfirmation::ClearFinished { .. } => ("Clear finished?", "Clear finished"),
        };
        let mut keep = Button::new("keep-queue-records", "Keep", Tone::Standard);
        keep.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_queue_confirmation(false, window, cx)
            })));
        let mut confirm = Button::new("confirm-queue-action", label, Tone::Primary);
        confirm.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_queue_confirmation(true, window, cx)
            })));
        self.confirmation_modal
            .render(title, message, keep, confirm, palette, window)
    }

    pub(super) fn reconcile_queue_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_navigate()
            && self.core.queue_origin().is_some()
            && let Some(focused) = window.focused(cx)
            && let Some((&(id, action), _)) = self
                .queue_ui
                .waiting_focus
                .iter()
                .find(|(_, handle)| **handle == focused)
        {
            match WaitingControls::for_job(self.core.queue().scheduler(), id) {
                Some(controls) if !controls.allows(action) => {
                    self.focus_waiting_after(id, controls.index, action, window, cx)
                }
                None => window.focus(&self.queue_ui.queue_back_focus, cx),
                _ => {}
            }
        }
    }

    fn sync_queue_focus_handles(&mut self, cx: &mut Context<Self>) {
        let scheduler = self.core.queue().scheduler();
        let projection = &self.queue_ui.projection;
        let waiting_ids: HashSet<_> = projection
            .waiting_jobs(scheduler)
            .map(|job| job.id())
            .collect();
        self.queue_ui
            .waiting_focus
            .retain(|(id, _), _| waiting_ids.contains(id));
        for id in waiting_ids {
            for action in WaitingAction::ALL {
                self.queue_ui
                    .waiting_focus
                    .entry((id, action))
                    .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
            }
        }
        let finished_ids: HashSet<_> = projection
            .finished_jobs(scheduler)
            .map(|job| job.id())
            .collect();
        self.queue_ui
            .finished_focus
            .retain(|(id, _), _| finished_ids.contains(id));
        for job in projection.finished_jobs(scheduler) {
            for action in FinishedAction::ALL
                .into_iter()
                .filter(|action| action.allows(job))
            {
                self.queue_ui
                    .finished_focus
                    .entry((job.id(), action))
                    .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
            }
        }
        let retry_ids: HashSet<_> = projection
            .pending
            .iter()
            .filter(|entry| entry.retry_inspection)
            .map(|entry| entry.id)
            .collect();
        self.queue_ui
            .inspection_retry_focus
            .retain(|id, _| retry_ids.contains(id));
        for id in retry_ids {
            self.queue_ui
                .inspection_retry_focus
                .entry(id)
                .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
        }
        let pending_ids: HashSet<_> = projection.pending.iter().map(|entry| entry.id).collect();
        self.queue_ui
            .pending_entry_focus
            .retain(|(id, _), _| pending_ids.contains(id));
        for id in pending_ids {
            for action in WaitingAction::ALL {
                self.queue_ui
                    .pending_entry_focus
                    .entry((id, action))
                    .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
            }
        }
    }

    pub(super) fn render_queue(
        &mut self,
        back: Button<'_>,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Div, Div) {
        let focus_changed = self
            .queue_ui
            .projection
            .refresh(
                self.core.queue(),
                self.core.discovery().upscale_capabilities(),
            )
            .unwrap_or(false);
        if self.queue_ui.drag.sync(
            focus_changed.then_some(&self.queue_ui.projection.waiting_groups),
            self.page_scroll.handle(),
            window.viewport_size(),
        ) {
            cx.stop_active_drag(window);
        }
        if focus_changed {
            self.sync_queue_focus_handles(cx);
        }
        self.queue_ui.viewport.sync(
            self.page_scroll.handle(),
            window,
            focus_changed,
            self.queue_ui.drag.active(),
        );
        let has_finished = self.queue_ui.projection.has_finished();
        let mut add = Button::new("queue-add-files", "Add files", Tone::Standard);
        if self.intake.is_pending() {
            add.state = ActionState::Busy;
        } else if self.can_add_queue_files() {
            add.state = ActionState::Enabled(self.shortcut_click(
                Command::OpenFiles,
                cx,
                |root, window, cx| {
                    root.add_queue_files(window, cx);
                },
            ));
        }
        let add_width = add.measured_width(window);
        let add = add.render(palette, window).w(add_width);
        let add = if self.can_add_queue_files() {
            add.track_focus(&self.open_focus)
        } else {
            add
        };
        let scheduler = self.core.queue().scheduler();
        let controls = queue::Controls::for_projection(&self.core, &self.queue_ui.projection);
        let mut primary = Button::new("queue-primary", controls.primary_label, Tone::Primary);
        primary.alternate_labels = &[
            "Start processing",
            "Start queue",
            "Stop queue",
            "Stop after current",
            "Cancel start",
            "Cancelling",
        ];
        if let Some(action) = controls.primary.filter(|_| self.can_navigate()) {
            let command = match action {
                QueueAction::Start => Command::Start,
                QueueAction::StopAfterCurrent | QueueAction::CancelAdmission => {
                    Command::StopAfterCurrent
                }
                _ => unreachable!("queue primary action"),
            };
            primary.state =
                ActionState::Enabled(self.shortcut_click(command, cx, move |root, _, cx| {
                    root.dispatch_queue_action(action, None, cx);
                }));
        }
        let mut message = controls.explanation();
        if message.is_empty()
            && self.queue_ui.projection.admitted_count() + self.queue_ui.projection.pending.len()
                == 1
        {
            message = "Move up and Move down require another waiting file.".to_owned();
        }
        let explanation = self.start_explanation(
            message.clone(),
            controls
                .start_blocker
                .as_ref()
                .and_then(|blocker| blocker.first_fix),
            palette,
            window,
            cx,
        );
        let primary = primary
            .render(palette, window)
            .track_focus(&self.queue_ui.primary_focus)
            .tab_stop(controls.primary.is_some() && self.can_navigate())
            .when(!message.is_empty(), |button| {
                button.aria_description(message)
            });
        let active_cancel = scheduler.active_job().map(|id| {
            let mut cancel = Button::new(("cancel-active", id.get()), "Cancel job", Tone::Standard);
            if controls.cancel_job == Some(id) && self.can_navigate() {
                cancel.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                        root.request_queue_confirmation(
                            QueueAction::CancelCurrent,
                            Some(id),
                            window,
                            cx,
                        );
                    })));
            }
            let cancel = cancel.render(palette, window);
            if controls.cancel_job == Some(id) && self.can_navigate() {
                cancel.track_focus(&self.queue_ui.active_cancel_focus)
            } else if scheduler.is_finalizing() {
                cancel.aria_description("Unavailable. Output is already finalizing.")
            } else {
                cancel
            }
        });
        let mut cancel_queue = Button::new("cancel-queue", "Cancel queue", Tone::Destructive);
        if controls.cancel_queue && self.can_navigate() {
            cancel_queue.state =
                ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                    window.focus(&root.queue_ui.queue_cancel_focus, cx);
                    root.request_queue_confirmation(QueueAction::CancelQueue, None, window, cx);
                })));
        }
        let cancel_queue = cancel_queue.render(palette, window);
        let cancel_queue = if controls.cancel_queue && self.can_navigate() {
            cancel_queue.track_focus(&self.queue_ui.queue_cancel_focus)
        } else {
            cancel_queue
        };
        let remove_all_available = scheduler.can_edit()
            && self
                .queue_ui
                .projection
                .waiting_groups
                .iter()
                .any(|group| !group.is_empty());
        let mut remove_all = Button::new("queue-remove-all", "Remove all", Tone::Destructive);
        if remove_all_available && self.can_navigate() {
            remove_all.state =
                ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                    window.focus(&root.queue_ui.queue_cancel_focus, cx);
                    root.request_queue_removal(None, window, cx);
                })));
        }
        let remove_all = remove_all.render(palette, window);
        let remove_all = if remove_all_available && self.can_navigate() {
            remove_all.track_focus(&self.queue_ui.queue_cancel_focus)
        } else {
            remove_all
        };
        let mut clear = Button::new("clear-finished", "Clear finished", Tone::Standard);
        if has_finished && self.can_navigate() {
            clear.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.request_queue_confirmation(QueueAction::ClearFinished, None, window, cx);
            })));
        }
        let clear = clear
            .render(palette, window)
            .aria_description("Remove finished job records only. Output files are kept.");
        let clear = if has_finished && self.can_navigate() {
            clear.track_focus(&self.queue_ui.clear_finished_focus)
        } else {
            clear
        };
        let back = back.render_icon(components::IconRole::Back, palette, window);
        let back = if self.can_navigate() {
            back.track_focus(&self.queue_ui.queue_back_focus)
        } else {
            back
        };
        (
            queue::header(
                queue::HeaderState {
                    pending_entries: self.queue_ui.projection.pending.len(),
                    cancelled_entries: self.queue_ui.projection.cancelled.len(),
                    projection: &self.queue_ui.projection,
                    back,
                    add,
                    scheduler_actions: components::selector(
                        (self.queue_ui.projection.admitted_count() > 0 && !scheduler.can_edit())
                            .then_some(cancel_queue)
                            .into_iter()
                            .chain(remove_all_available.then_some(remove_all))
                            .chain(std::iter::once(primary)),
                    )
                    .justify_end(),
                    controls,
                    explanation,
                },
                palette,
                window,
            ),
            {
                let mut retry_inspection = |id| {
                    if !self.can_navigate() {
                        return (ActionState::Disabled, None);
                    }
                    let state =
                        ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                            root.retry_pending_inspection(id, window, cx);
                        })));
                    (
                        state,
                        self.queue_ui.inspection_retry_focus.get(&id).cloned(),
                    )
                };
                queue::body(
                    scheduler,
                    queue::BodyState {
                        projection: &self.queue_ui.projection,
                        active_cancel,
                        clear_finished: has_finished.then_some(clear),
                        action_error: self.core.queue_action_error().map(String::as_str),
                        expanded: self.queue_ui.expanded_failure,
                        drag: &self.queue_ui.drag,
                        viewport: &self.queue_ui.viewport,
                        reorder_enabled: self.can_navigate(),
                        row_errors: &self.queue_ui.finished.errors,
                        retry_inspection: &mut retry_inspection,
                    },
                    palette,
                    window,
                    |id, action| {
                        if !self.can_navigate() {
                            return (ActionState::Disabled, None);
                        }
                        let state = ActionState::Enabled(Box::new(cx.listener(
                            move |root, _, window, cx| {
                                root.dispatch_waiting_action(id, action, window, cx);
                            },
                        )));
                        (
                            state,
                            self.queue_ui.waiting_focus.get(&(id, action)).cloned(),
                        )
                    },
                    |id, action| {
                        if !self.can_navigate() {
                            return (ActionState::Disabled, None);
                        }
                        let state = ActionState::Enabled(Box::new(cx.listener(
                            move |root, _, window, cx| {
                                root.dispatch_pending_action(id, action, window, cx);
                            },
                        )));
                        (
                            state,
                            self.queue_ui
                                .pending_entry_focus
                                .get(&(id, action))
                                .cloned(),
                        )
                    },
                    |id, action| {
                        let focus = self.queue_ui.finished_focus.get(&(id, action)).cloned();
                        if self
                            .queue_ui
                            .finished
                            .checking((id, action), self.core.navigation_revision())
                        {
                            return (ActionState::Busy, focus);
                        }
                        if !self.can_navigate() {
                            return (ActionState::Disabled, None);
                        }
                        let state = ActionState::Enabled(Box::new(cx.listener(
                            move |root, _, window, cx| {
                                root.dispatch_finished_action(id, action, window, cx);
                            },
                        )));
                        (state, focus)
                    },
                )
            },
            div(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::queue::QueueRunState;

    #[test]
    fn queue_indicator_follows_active_work_not_pending_count_or_last_progress() {
        let stale = Some(0.5);
        assert_eq!(
            queue_progress_state(QueueRunState::Stopped, false, false, false, stale),
            ProgressState::Idle
        );
        assert_eq!(
            queue_progress_state(QueueRunState::Running, false, false, false, stale),
            ProgressState::Waiting("Waiting to process queue")
        );
        for fraction in [None, Some(0.42)] {
            assert_eq!(
                queue_progress_state(QueueRunState::Running, true, false, false, fraction),
                ProgressState::Active {
                    label: "Processing queue",
                    fraction
                }
            );
            assert_eq!(
                queue_progress_state(QueueRunState::Stopped, true, true, false, fraction),
                ProgressState::Active {
                    label: "Cancelling queue job",
                    fraction: None
                }
            );
        }
        assert_eq!(
            queue_progress_state(QueueRunState::Running, true, false, false, Some(1.)),
            ProgressState::Active {
                label: "Processing queue",
                fraction: Some(0.99)
            }
        );
        assert_eq!(
            queue_progress_state(QueueRunState::Running, true, false, true, Some(1.)),
            ProgressState::Active {
                label: "Finalizing output",
                fraction: Some(0.99)
            }
        );
        assert_eq!(
            queue_progress_state(QueueRunState::Stopped, false, false, false, None),
            ProgressState::Idle
        );
    }
}

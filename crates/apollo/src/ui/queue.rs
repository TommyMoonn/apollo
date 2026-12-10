//! Queue presentation derived directly from the scheduler's retained records.

#[cfg(any(windows, test))]
use crate::{
    app::{Application, QueueAction},
    queue::{JobId, MediaQueue, QueueJobFailure, QueueJobState, QueueRunState, QueuedJob},
};
#[cfg(any(windows, test))]
use ::media::media::{
    error::{MediaError, MediaOutputContainer},
    progress::MediaProgress,
};
#[cfg(any(windows, test))]
use std::path::Path;

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Processing,
    Waiting,
    Finished,
}

#[cfg(any(windows, test))]
impl Section {
    const ALL: [Self; 3] = [Self::Processing, Self::Waiting, Self::Finished];
    fn of(job: &QueuedJob) -> Self {
        match job.state() {
            QueueJobState::Running { .. } => Self::Processing,
            QueueJobState::Waiting => Self::Waiting,
            QueueJobState::Completed { .. }
            | QueueJobState::Failed(_)
            | QueueJobState::Cancelled => Self::Finished,
        }
    }
    fn jobs(self, jobs: &[QueuedJob]) -> impl Iterator<Item = &QueuedJob> {
        jobs.iter().filter(move |job| Self::of(job) == self)
    }
    fn title(self) -> &'static str {
        match self {
            Self::Processing => "Active job",
            Self::Waiting => "Waiting",
            Self::Finished => "Finished",
        }
    }
}

#[cfg(any(windows, test))]
fn summary(jobs: &[QueuedJob], pending_entries: usize, cancelled_entries: usize) -> String {
    let [processing, waiting, finished] = Section::ALL.map(|section| section.jobs(jobs).count());
    let waiting = waiting + pending_entries;
    let finished = finished + cancelled_entries;
    format!("{processing} processing · {waiting} waiting · {finished} finished")
}

#[cfg(any(windows, test))]
fn destination(job: &QueuedJob) -> &Path {
    match job.state() {
        QueueJobState::Running { output } | QueueJobState::Completed { output } => output,
        _ => job.operation().output(),
    }
}

#[cfg(any(windows, test))]
fn status(job: &QueuedJob, cancelling: bool) -> &'static str {
    match job.state() {
        QueueJobState::Running { .. } if cancelling => "Cancelling",
        QueueJobState::Running { .. } => "Processing",
        QueueJobState::Waiting => "Waiting",
        QueueJobState::Completed { .. } => "Completed",
        QueueJobState::Failed(_) => "Failed",
        QueueJobState::Cancelled => "Cancelled",
    }
}

#[cfg(any(windows, test))]
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Presentation state, derived from the scheduler rather than stored separately.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchedulerStatus {
    Idle,
    Running,
    CheckingEncoders,
    StartUnavailable,
    Finishing,
    Cancelling,
}

#[cfg(windows)]
impl SchedulerStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Running => "Running",
            Self::CheckingEncoders => "Checking encoders",
            Self::StartUnavailable => "Start unavailable",
            Self::Finishing => "Finishing current job",
            Self::Cancelling => "Cancelling",
        }
    }

    fn color(self, palette: crate::ui::design::Palette) -> u32 {
        match self {
            Self::Idle => palette.faint(),
            Self::Running => palette.status_positive,
            Self::StartUnavailable => palette.status_negative,
            Self::CheckingEncoders | Self::Finishing | Self::Cancelling => palette.status_pending,
        }
    }
}

/// Derive availability from the same readiness and ownership checks used at launch.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Controls {
    pub primary_label: &'static str,
    pub primary: Option<QueueAction>,
    pub status: SchedulerStatus,
    pub cancel_job: Option<JobId>,
    pub cancel_queue: bool,
    pub start_blocker: Option<String>,
}

#[cfg(any(windows, test))]
impl Controls {
    pub(crate) fn for_app(app: &Application) -> Self {
        let queue = app.queue().scheduler();
        let pending = app.queue().pending_entry_count();
        let blocker = if queue.can_edit() && app.unfinished_work_count() > 0 {
            app.start_blocker()
        } else {
            None
        };
        Self::new(queue, pending, blocker)
    }

    pub(crate) fn new(queue: &MediaQueue, pending: usize, start_blocker: Option<String>) -> Self {
        let active = queue.active_job();
        let cancelling = queue.cancellation_pending();
        let count = queue.pending_count() + pending;
        let unfinished = count > 0;
        let start_label = crate::app::queue::start_label(count);
        let (primary_label, primary, status) = if cancelling {
            (
                if queue.run_state() == QueueRunState::Stopped {
                    "Start queue"
                } else {
                    "Stop after current"
                },
                None,
                SchedulerStatus::Cancelling,
            )
        } else {
            match queue.run_state() {
                QueueRunState::Running => (
                    if active.is_some() {
                        "Stop after current"
                    } else {
                        "Stop queue"
                    },
                    Some(QueueAction::StopAfterCurrent),
                    if active.is_some() {
                        SchedulerStatus::Running
                    } else {
                        SchedulerStatus::CheckingEncoders
                    },
                ),
                QueueRunState::StoppingAfterCurrent => {
                    ("Stop after current", None, SchedulerStatus::Finishing)
                }
                QueueRunState::Stopped if active.is_some() => {
                    (start_label, None, SchedulerStatus::Finishing)
                }
                QueueRunState::Stopped => (
                    start_label,
                    (unfinished && start_blocker.is_none()).then_some(QueueAction::Start),
                    if unfinished && start_blocker.is_some() {
                        SchedulerStatus::StartUnavailable
                    } else {
                        SchedulerStatus::Idle
                    },
                ),
            }
        };
        Self {
            primary_label,
            primary,
            status,
            cancel_job: active.filter(|_| !cancelling),
            cancel_queue: !queue.can_edit() && queue.pending_count() > 0 && !cancelling,
            start_blocker,
        }
    }

    pub(crate) fn allows(&self, action: QueueAction, expected_job: Option<JobId>) -> bool {
        match action {
            QueueAction::Start | QueueAction::StopAfterCurrent => self.primary == Some(action),
            QueueAction::CancelCurrent => expected_job.is_some() && self.cancel_job == expected_job,
            QueueAction::CancelQueue => self.cancel_queue,
            _ => false,
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum WaitingAction {
    Earlier,
    Later,
    Edit,
    Duplicate,
    Remove,
}

#[cfg(any(windows, test))]
impl WaitingAction {
    pub(crate) const ALL: [Self; 5] = [
        Self::Earlier,
        Self::Later,
        Self::Edit,
        Self::Duplicate,
        Self::Remove,
    ];
    #[cfg(windows)]
    fn pending_label_id(self) -> &'static str {
        match self {
            Self::Earlier => "pending-move-up",
            Self::Later => "pending-move-down",
            Self::Edit => "pending-edit",
            Self::Duplicate => "pending-duplicate",
            Self::Remove => "pending-remove",
        }
    }
    #[cfg(windows)]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Earlier => "Move up",
            Self::Later => "Move down",
            Self::Edit => "Edit settings",
            Self::Duplicate => "Duplicate job",
            Self::Remove => "Remove job",
        }
    }

    #[cfg(windows)]
    pub(crate) fn command(self, id: JobId) -> Option<QueueAction> {
        Some(match self {
            Self::Earlier => QueueAction::MoveEarlier(id),
            Self::Later => QueueAction::MoveLater(id),
            Self::Remove => QueueAction::Remove(id),
            Self::Edit | Self::Duplicate => return None,
        })
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WaitingControls {
    pub index: usize,
    count: usize,
}

#[cfg(any(windows, test))]
impl WaitingControls {
    pub(crate) fn for_job(queue: &MediaQueue, id: JobId) -> Option<Self> {
        let index = queue.waiting_jobs().position(|job| job.id() == id)?;
        Some(Self {
            index,
            count: queue.waiting_jobs().count(),
        })
    }

    pub(crate) fn allows(self, action: WaitingAction) -> bool {
        match action {
            WaitingAction::Earlier => self.index > 0,
            WaitingAction::Later => self.index + 1 < self.count,
            WaitingAction::Edit | WaitingAction::Duplicate | WaitingAction::Remove => true,
        }
    }
}

/// Keep focus on the moved job, or the nearest surviving waiting row after removal.
#[cfg(any(windows, test))]
pub(crate) fn waiting_focus_after(
    queue: &MediaQueue,
    id: JobId,
    previous_index: usize,
    action: WaitingAction,
) -> Option<(JobId, WaitingAction)> {
    if action == WaitingAction::Remove {
        let job = queue
            .waiting_jobs()
            .nth(previous_index)
            .or_else(|| queue.waiting_jobs().last())?;
        return Some((job.id(), WaitingAction::Remove));
    }
    let controls = WaitingControls::for_job(queue, id)?;
    let action = if controls.allows(action) {
        action
    } else {
        match action {
            WaitingAction::Earlier if controls.allows(WaitingAction::Later) => WaitingAction::Later,
            WaitingAction::Later if controls.allows(WaitingAction::Earlier) => {
                WaitingAction::Earlier
            }
            _ => WaitingAction::Remove,
        }
    };
    Some((id, action))
}

/// FFmpeg may report its last timestamp before publication and cleanup settle.
#[cfg(any(windows, test))]
pub(crate) fn unsettled_fraction(fraction: Option<f32>) -> Option<f32> {
    fraction.filter(|value| value.is_finite() && (0.0..1.0).contains(value))
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
enum ActiveFeedback {
    Determinate(f32),
    Busy(&'static str),
}

#[cfg(any(windows, test))]
impl ActiveFeedback {
    fn new(fraction: Option<f32>, cancelling: bool) -> Self {
        if cancelling {
            Self::Busy("Cancelling job")
        } else if let Some(fraction) = unsettled_fraction(fraction) {
            Self::Determinate(fraction)
        } else if fraction.is_some_and(|value| value.is_finite() && value >= 1.) {
            Self::Busy("Finalizing output")
        } else {
            Self::Busy("Processing")
        }
    }

    fn busy_label(self) -> Option<&'static str> {
        match self {
            Self::Busy(label) => Some(label),
            Self::Determinate(_) => None,
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) fn job_progress(queue: &MediaQueue, job_id: JobId) -> Option<&MediaProgress> {
    if queue.active_job() == Some(job_id) {
        queue.active_progress()
    } else {
        None
    }
}

#[cfg(any(windows, test))]
pub(crate) fn failure_error(job: &QueuedJob) -> Option<MediaError> {
    let QueueJobState::Failed(failure) = job.state() else {
        return None;
    };
    let error = match failure {
        QueueJobFailure::SourceUnavailable(error) => MediaError::from_intake_error(error),
        QueueJobFailure::SourceChanged => MediaError::source_changed(failure.to_string()),
        QueueJobFailure::Preparation(error) => error.user_error(),
        QueueJobFailure::ProcessStart(error) => MediaError::from_process_start_error(error),
        QueueJobFailure::Execution(error) => {
            let container = match job
                .operation()
                .output()
                .extension()
                .and_then(|ext| ext.to_str())
            {
                Some(ext) if ext.eq_ignore_ascii_case("mp4") => MediaOutputContainer::Mp4,
                Some(ext) if ext.eq_ignore_ascii_case("mkv") => MediaOutputContainer::Mkv,
                _ => MediaOutputContainer::Other,
            };
            MediaError::from_execution_failure(error, container)
        }
    };
    Some(error)
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FinishedAction {
    Open,
    Reveal,
    Retry,
    Details,
    CopyDetails,
}

#[cfg(any(windows, test))]
impl FinishedAction {
    pub(crate) const ALL: [Self; 5] = [
        Self::Open,
        Self::Reveal,
        Self::Retry,
        Self::Details,
        Self::CopyDetails,
    ];

    pub(crate) fn allows(self, job: &QueuedJob) -> bool {
        match job.state() {
            QueueJobState::Completed { .. } => {
                matches!(self, Self::Open | Self::Reveal)
            }
            QueueJobState::Failed(_) => {
                matches!(self, Self::Retry | Self::Details | Self::CopyDetails)
            }
            QueueJobState::Cancelled => matches!(self, Self::Retry),
            _ => false,
        }
    }

    #[cfg(windows)]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open => "Open output",
            Self::Reveal => "Show in folder",
            Self::Retry => "Retry",
            Self::Details => "Details",
            Self::CopyDetails => "Copy details",
        }
    }

    #[cfg(windows)]
    pub(crate) fn command(self, id: JobId) -> Option<QueueAction> {
        match self {
            Self::Open => Some(QueueAction::OpenOutput(id)),
            Self::Reveal => Some(QueueAction::ShowInFolder(id)),
            Self::Retry => Some(QueueAction::Retry(id)),
            Self::Details | Self::CopyDetails => None,
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) fn failure_details(job: &QueuedJob) -> Option<String> {
    let error = failure_error(job)?;
    let mut details = error.message().to_owned();
    if let Some(guidance) = error.guidance() {
        details.push_str("\n\n");
        details.push_str(guidance);
    }
    if let Some(diagnostic) = error.diagnostic() {
        details.push_str("\n\n");
        details.push_str(diagnostic);
    }
    Some(details)
}

#[cfg(windows)]
mod view {
    use super::*;
    use crate::app::queue::entries::{PendingEntryRow, QueueEntryId};
    use crate::ui::{
        components::{self, ActionState, Button, IconRole, StatusIcon, Tone},
        design::{METRICS as M, Palette, TextRole, density_metrics, ui_px},
        shell,
    };
    use gpui::{Div, FocusHandle, Pixels, Role, Stateful, Window, div, prelude::*, px, rgba};

    pub(crate) struct HeaderState {
        pub pending_entries: usize,
        pub cancelled_entries: usize,
        pub back: Stateful<Div>,
        pub add: Stateful<Div>,
        pub scheduler_actions: Div,
        pub controls: Controls,
    }

    pub(crate) fn header(
        queue: &MediaQueue,
        state: HeaderState,
        palette: Palette,
        window: &Window,
    ) -> Div {
        let HeaderState {
            pending_entries,
            cancelled_entries,
            back,
            add,
            scheduler_actions,
            controls,
        } = state;
        let status = div()
            .flex()
            .items_center()
            .gap(ui_px(M.tight))
            .min_w_0()
            .max_w_full()
            .child(
                div()
                    .size(window.pixel_snap(ui_px(8.)))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(rgba(controls.status.color(palette))),
            )
            .child(components::with_tooltip(
                TextRole::Status
                    .apply(div())
                    .id("scheduler-status")
                    .relative()
                    .top(components::text_center_offset(TextRole::Status, window))
                    .min_w_0()
                    .truncate()
                    .child(controls.status.label()),
                controls.status.label(),
                palette,
            ));
        shell::header(
            shell::header_row(
                Some(back),
                "Queue",
                TextRole::PageTitle,
                Some(summary(queue.jobs(), pending_entries, cancelled_entries)),
                Some(status),
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(ui_px(M.action_gap))
                    .child(add)
                    .when(
                        queue.pending_count() > 0 || pending_entries > 0,
                        |actions| actions.child(scheduler_actions),
                    ),
                palette,
            ),
            None,
            palette,
        )
    }

    pub(crate) fn bulk_edit_buttons(
        bulk_edit_groups: &[crate::app::queue::BulkEditGroup],
        palette: Palette,
        window: &Window,
        mut bulk_edit_action: impl FnMut(crate::app::Operation) -> (ActionState, Option<FocusHandle>),
    ) -> Vec<Stateful<Div>> {
        bulk_edit_groups
            .iter()
            .map(|group| {
                let label = if bulk_edit_groups.len() == 1 {
                    "Edit all".to_owned()
                } else {
                    format!("Edit all · {}", group.operation.label())
                };
                let index = crate::app::Operation::ALL
                    .iter()
                    .position(|operation| *operation == group.operation)
                    .expect("bulk edit operation is supported");
                let (state, focus) = bulk_edit_action(group.operation);
                let mut button = Button::new(("queue-bulk-edit", index), &label, Tone::Standard);
                button.state = state;
                let description = format!(
                    "Edit shared {} settings for {} compatible waiting entries. {} entries have custom settings.",
                    group.operation.label(),
                    group.count,
                    group.overridden,
                );
                let element = button
                    .render_leading_icon(IconRole::Edit, palette, window)
                    .aria_description(description);
                if let Some(focus) = focus {
                    element.track_focus(&focus)
                } else {
                    element
                }
            })
            .collect()
    }

    pub(crate) struct BodyState<'a> {
        pub pending_entries: &'a [PendingEntryRow],
        pub cancelled_entries: &'a [PendingEntryRow],
        pub bulk_edit_buttons: Vec<Stateful<Div>>,
        pub active_cancel: Option<Stateful<Div>>,
        pub clear_finished: Option<Stateful<Div>>,
        pub action_error: Option<&'a str>,
        pub expanded: Option<JobId>,
        pub row_error: Option<(JobId, &'a str)>,
    }

    pub(crate) fn body(
        queue: &MediaQueue,
        state: BodyState<'_>,
        palette: Palette,
        window: &Window,
        mut waiting_action: impl FnMut(JobId, WaitingAction) -> (ActionState, Option<FocusHandle>),
        mut pending_action: impl FnMut(
            QueueEntryId,
            WaitingAction,
        ) -> (ActionState, Option<FocusHandle>),
        mut finished_action: impl FnMut(JobId, FinishedAction) -> (ActionState, Option<FocusHandle>),
    ) -> Div {
        let BodyState {
            pending_entries,
            cancelled_entries,
            mut bulk_edit_buttons,
            active_cancel,
            clear_finished,
            action_error,
            expanded,
            row_error,
        } = state;
        let jobs = queue.jobs();
        if jobs.is_empty() && pending_entries.is_empty() && cancelled_entries.is_empty() {
            return div()
                .flex()
                .flex_col()
                .flex_auto()
                .flex_shrink_0()
                .w_full()
                .gap(ui_px(M.related))
                .children(
                    action_error.map(|error| components::inline_message(error.to_owned(), palette)),
                )
                .child(components::centered_state(
                    components::StateIcon::Queue,
                    "Queue is empty",
                    "Add files or drop videos here to get started.",
                    None,
                    palette,
                ));
        }
        let measure_actions = |labels: &[&str]| {
            labels.iter().fold(ui_px(0.), |width, label| {
                width
                    + Button::new("measure-queue-action", label, Tone::Standard)
                        .measured_width(window)
                    + ui_px(M.compact)
            })
        };
        // Icon-only actions are square and share the standard button height.
        let icon_width = Button::new("measure-queue-icon", "Move up", Tone::Standard)
            .minimum_height()
            + ui_px(M.compact);
        let waiting_width = icon_width * WaitingAction::ALL.len() as f32;
        let active_width = measure_actions(&["Cancel job"])
            + ["Processing", "Finalizing output", "Cancelling job"]
                .into_iter()
                .map(|label| components::text_width(window.text_system(), TextRole::Status, label))
                .fold(ui_px(0.), Pixels::max)
            + ui_px(M.spinner_size + M.compact + M.related);
        let status_width = ["Completed", "Failed", "Cancelled"]
            .into_iter()
            .map(|label| components::text_width(window.text_system(), TextRole::Status, label))
            .fold(ui_px(0.), Pixels::max)
            + window.pixel_snap(ui_px(16.))
            + ui_px(M.tight);
        let finished_actions_width =
            (measure_actions(&["Open"]) + icon_width).max(measure_actions(&[
                FinishedAction::Details.label(),
                FinishedAction::Retry.label(),
            ]));
        let finished_width = status_width + ui_px(M.related) + finished_actions_width;
        let stacked = |section| {
            let actions = match section {
                Section::Processing => active_width,
                Section::Waiting => waiting_width,
                Section::Finished => finished_width,
            };
            shell::content_width(window) < actions + ui_px(M.related + 140.)
        };
        let mut active_cancel = active_cancel;
        let mut clear_finished = clear_finished;
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .children(
                action_error.map(|error| components::inline_message(error.to_owned(), palette)),
            )
            .children(
                Section::ALL
                    .into_iter()
                    .filter(|section| {
                        section.jobs(jobs).next().is_some()
                            || (*section == Section::Waiting && !pending_entries.is_empty())
                            || (*section == Section::Finished && !cancelled_entries.is_empty())
                    })
                    .enumerate()
                    .map(|(section_index, section)| {
                        let count = section.jobs(jobs).count();
                        div()
                            .flex()
                            .flex_col()
                            .gap(ui_px(density_metrics().queue_gap))
                            .when(section_index > 0, |group| {
                                group.child(components::separator(palette))
                            })
                            .child(div().flex().flex_col().min_w_0().gap(ui_px(M.rule)).child({
                                let actions = match section {
                                    Section::Waiting => std::mem::take(&mut bulk_edit_buttons),
                                    Section::Finished => {
                                        clear_finished.take().into_iter().collect::<Vec<_>>()
                                    }
                                    Section::Processing => Vec::new(),
                                };
                                components::section_header(section.title(), actions)
                            }))
                            .children(section.jobs(jobs).enumerate().map(|(index, job)| {
                                let active = queue.active_job() == Some(job.id());
                                let cancelling = active && queue.cancellation_pending();
                                let progress = job_progress(queue, job.id());
                                let feedback = ActiveFeedback::new(
                                    progress.and_then(|progress| progress.fraction),
                                    cancelling,
                                );
                                let actions = match section {
                                    Section::Processing => div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_end()
                                        .gap(ui_px(M.related))
                                        .children(feedback.busy_label().map(|label| {
                                            components::spinner("active-job-status", label, palette)
                                                .flex_shrink_0()
                                        }))
                                        .children(active_cancel.take()),
                                    Section::Waiting => waiting_actions(
                                        job,
                                        WaitingControls { index, count },
                                        palette,
                                        window,
                                        &mut waiting_action,
                                    ),
                                    Section::Finished => {
                                        let buttons = [
                                            FinishedAction::Reveal,
                                            FinishedAction::Open,
                                            FinishedAction::Details,
                                            FinishedAction::Retry,
                                        ]
                                        .into_iter()
                                        .filter(|action| action.allows(job))
                                        .map(|action| {
                                            finished_button(
                                                job,
                                                action,
                                                expanded,
                                                palette,
                                                window,
                                                &mut finished_action,
                                            )
                                        });
                                        let status_icon = match job.state() {
                                            QueueJobState::Completed { .. } => {
                                                Some(StatusIcon::Completed)
                                            }
                                            QueueJobState::Failed(_) => Some(StatusIcon::Failed),
                                            QueueJobState::Cancelled => Some(StatusIcon::Cancelled),
                                            _ => None,
                                        };
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .gap(ui_px(M.related))
                                            .when(stacked(section), |group| group.flex_wrap())
                                            .when(!stacked(section), |group| {
                                                group.w(finished_width)
                                            })
                                            .child(
                                                components::status(
                                                    status_icon,
                                                    status(job, cancelling),
                                                    palette,
                                                    window,
                                                    None,
                                                )
                                                .when(!stacked(section), |status| {
                                                    status.w(status_width)
                                                }),
                                            )
                                            .child(
                                                components::selector(buttons)
                                                    .justify_end()
                                                    .max_w_full()
                                                    .when(!stacked(section), |actions| {
                                                        actions
                                                            .w(finished_actions_width)
                                                            .flex_shrink_0()
                                                    }),
                                            )
                                    }
                                };
                                let mut content = div()
                                    .flex()
                                    .flex_col()
                                    .gap(ui_px(density_metrics().row_gap))
                                    .when(index > 0, |row| {
                                        row.child(components::separator(palette))
                                    })
                                    .child(row(
                                        job,
                                        cancelling,
                                        palette,
                                        stacked(section),
                                        actions,
                                    ));
                                if active {
                                    content = content.children(active_progress(
                                        job, progress, feedback, palette,
                                    ));
                                }
                                if section == Section::Finished {
                                    if expanded == Some(job.id())
                                        && let Some(error) = failure_error(job)
                                    {
                                        content = content.child(failure_panel(
                                            job,
                                            &error,
                                            palette,
                                            finished_button(
                                                job,
                                                FinishedAction::CopyDetails,
                                                expanded,
                                                palette,
                                                window,
                                                &mut finished_action,
                                            ),
                                        ));
                                    }
                                    if let Some((id, error)) = row_error
                                        && id == job.id()
                                    {
                                        content = content.child(components::inline_message(
                                            error.to_owned(),
                                            palette,
                                        ));
                                    }
                                }
                                content
                            }))
                            .children(if section == Section::Waiting {
                                pending_entries
                                    .iter()
                                    .enumerate()
                                    .map(|(index, entry)| {
                                        let actions = WaitingAction::ALL.map(|action| {
                                            let mut button = Button::new(
                                                (action.pending_label_id(), entry.id.get()),
                                                action.label(),
                                                Tone::Standard,
                                            );
                                            let allowed = match action {
                                                WaitingAction::Earlier => index > 0,
                                                WaitingAction::Later => {
                                                    index + 1 < pending_entries.len()
                                                }
                                                WaitingAction::Edit | WaitingAction::Duplicate => {
                                                    entry.editable
                                                }
                                                WaitingAction::Remove => true,
                                            };
                                            let focus = if allowed {
                                                let (state, focus) =
                                                    pending_action(entry.id, action);
                                                button.state = state;
                                                focus
                                            } else {
                                                None
                                            };
                                            let element = button
                                                .render_icon(waiting_icon(action), palette, window)
                                                .aria_label(format!(
                                                    "{} for {}",
                                                    action.label(),
                                                    entry.name
                                                ));
                                            if let Some(focus) = focus {
                                                element.track_focus(&focus)
                                            } else {
                                                element
                                            }
                                        });
                                        let actions = components::selector(actions).justify_end();
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(ui_px(density_metrics().row_gap))
                                            .when(index > 0 || count > 0, |row| {
                                                row.child(components::separator(palette))
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .when(stacked(section), |row| {
                                                        row.flex_col().items_start()
                                                    })
                                                    .gap(ui_px(M.related))
                                                    .child(
                                                        div()
                                                            .when(stacked(section), |identity| {
                                                                identity.w_full()
                                                            })
                                                            .when(!stacked(section), |identity| {
                                                                identity.flex_1()
                                                            })
                                                            .min_w_0()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(ui_px(M.tight))
                                                            .child(
                                                                TextRole::Body
                                                                    .apply(div())
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .child(entry.name.clone()),
                                                            )
                                                            .child(
                                                                TextRole::Status
                                                                    .apply(div())
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .child(format!(
                                                                        "{} · {}{}",
                                                                        entry.operation.label(),
                                                                        entry.status,
                                                                        if queue.can_edit() {
                                                                            ""
                                                                        } else {
                                                                            " · Next start"
                                                                        }
                                                                    )),
                                                            ),
                                                    )
                                                    .child(
                                                        actions
                                                            .when(stacked(section), |actions| {
                                                                actions.w_full()
                                                            })
                                                            .when(!stacked(section), |actions| {
                                                                actions.flex_shrink_0()
                                                            }),
                                                    ),
                                            )
                                    })
                                    .collect::<Vec<_>>()
                            } else if section == Section::Finished {
                                cancelled_entries
                                    .iter()
                                    .enumerate()
                                    .map(|(index, entry)| {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(ui_px(density_metrics().row_gap))
                                            .when(index > 0 || count > 0, |row| {
                                                row.child(components::separator(palette))
                                            })
                                            .child(
                                                div()
                                                    .id(("cancelled-entry", entry.id.get()))
                                                    .role(Role::Group)
                                                    .aria_label(format!(
                                                        "{}, {}, Cancelled",
                                                        entry.name,
                                                        entry.operation.label()
                                                    ))
                                                    .flex()
                                                    .items_center()
                                                    .w_full()
                                                    .min_w_0()
                                                    .flex_shrink_0()
                                                    .py(ui_px(density_metrics().extra_row_padding))
                                                    .gap(ui_px(M.related))
                                                    .when(stacked(section), |row| {
                                                        row.flex_col().items_start()
                                                    })
                                                    .child(
                                                        div()
                                                            .when(stacked(section), |identity| {
                                                                identity.w_full()
                                                            })
                                                            .when(!stacked(section), |identity| {
                                                                identity.flex_1()
                                                            })
                                                            .min_w_0()
                                                            .flex()
                                                            .flex_col()
                                                            .justify_center()
                                                            .gap(ui_px(
                                                                density_metrics().detail_gap,
                                                            ))
                                                            .child(components::with_tooltip(
                                                                TextRole::Body
                                                                    .apply(div())
                                                                    .id("cancelled-source-name")
                                                                    .truncate()
                                                                    .child(entry.name.clone()),
                                                                entry.name.clone(),
                                                                palette,
                                                            ))
                                                            .child(
                                                                TextRole::Secondary
                                                                    .apply(div())
                                                                    .text_color(rgba(
                                                                        palette.secondary(),
                                                                    ))
                                                                    .child(entry.operation.label()),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(ui_px(M.related))
                                                            .when(stacked(section), |group| {
                                                                group.w_full()
                                                            })
                                                            .when(!stacked(section), |group| {
                                                                group
                                                                    .w(finished_width)
                                                                    .flex_shrink_0()
                                                            })
                                                            .child(
                                                                components::status(
                                                                    Some(StatusIcon::Cancelled),
                                                                    "Cancelled",
                                                                    palette,
                                                                    window,
                                                                    None,
                                                                )
                                                                .when(!stacked(section), |status| {
                                                                    status.w(status_width)
                                                                }),
                                                            ),
                                                    ),
                                            )
                                    })
                                    .collect::<Vec<_>>()
                            } else {
                                Vec::new()
                            })
                    }),
            )
    }
    fn waiting_icon(action: WaitingAction) -> IconRole {
        match action {
            WaitingAction::Earlier => IconRole::MoveEarlier,
            WaitingAction::Later => IconRole::MoveLater,
            WaitingAction::Edit => IconRole::Edit,
            WaitingAction::Duplicate => IconRole::Copy,
            WaitingAction::Remove => IconRole::Delete,
        }
    }

    fn waiting_actions(
        job: &QueuedJob,
        controls: WaitingControls,
        palette: Palette,
        window: &Window,
        action_state: &mut impl FnMut(JobId, WaitingAction) -> (ActionState, Option<FocusHandle>),
    ) -> Div {
        let id = job.id();
        let name = file_name(job.operation().input());
        let output = destination(job).to_string_lossy();
        let buttons = WaitingAction::ALL.map(|action| {
            let mut button =
                Button::new((action.label(), id.get()), action.label(), Tone::Standard);
            let focus = if controls.allows(action) {
                let (state, focus) = action_state(id, action);
                button.state = state;
                focus
            } else {
                None
            };
            let element = button.render_icon(waiting_icon(action), palette, window);
            let mut element = element.aria_label(format!(
                "{} for {} ({})",
                action.label(),
                name,
                job.operation().display_name()
            ));
            let description = if action == WaitingAction::Edit {
                format!("Edit this job for the next start. Destination: {output}")
            } else {
                format!("Destination: {output}")
            };
            element = element.aria_description(description);
            if let Some(focus) = focus {
                element = element.track_focus(&focus);
            }
            element
        });
        components::selector(buttons).justify_end()
    }

    fn finished_button(
        job: &QueuedJob,
        action: FinishedAction,
        expanded: Option<JobId>,
        palette: Palette,
        window: &Window,
        action_state: &mut impl FnMut(JobId, FinishedAction) -> (ActionState, Option<FocusHandle>),
    ) -> Stateful<Div> {
        let (state, focus) = action_state(job.id(), action);
        let mut button = Button::new(
            (action.label(), job.id().get()),
            if action == FinishedAction::Open {
                "Open"
            } else {
                action.label()
            },
            Tone::Standard,
        );
        button.state = match state {
            ActionState::Enabled(callback)
                if action == FinishedAction::Details && expanded == Some(job.id()) =>
            {
                ActionState::Selected(callback)
            }
            state => state,
        };
        let element = if action == FinishedAction::Reveal {
            button.render_icon(IconRole::OpenFolder, palette, window)
        } else {
            button.render(palette, window)
        };
        let mut element = element.aria_label(format!(
            "{} for {} ({})",
            action.label(),
            file_name(job.operation().input()),
            job.operation().display_name()
        ));
        if action == FinishedAction::Details {
            element = element.aria_description(if expanded == Some(job.id()) {
                "Collapse failure details"
            } else {
                "Expand failure details"
            });
        }
        if let Some(focus) = focus {
            element = element.track_focus(&focus);
        }
        element
    }

    fn failure_panel(
        job: &QueuedJob,
        error: &MediaError,
        palette: Palette,
        copy: Stateful<Div>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(ui_px(M.tight))
            .min_w_0()
            .child(components::inline_message(error.message(), palette))
            .children(
                error
                    .guidance()
                    .map(|guidance| components::inline_message(guidance, palette)),
            )
            .children(error.diagnostic().map(|diagnostic| {
                div()
                    .id(("queue-diagnostic", job.id().get()))
                    .w_full()
                    .min_w_0()
                    .max_h(ui_px(crate::ui::layout::DIAGNOSTIC_MAX_HEIGHT))
                    .overflow_scroll()
                    .border(ui_px(M.rule))
                    .border_color(rgba(palette.border()))
                    .p(ui_px(M.compact))
                    .child(
                        TextRole::Secondary
                            .apply(div())
                            .whitespace_normal()
                            .child(diagnostic.to_owned()),
                    )
            }))
            .child(components::selector([copy]).justify_end())
    }

    fn active_progress(
        job: &QueuedJob,
        progress: Option<&MediaProgress>,
        feedback: ActiveFeedback,
        palette: Palette,
    ) -> Option<Stateful<Div>> {
        let timing = progress.and_then(|progress| {
            progress.processed.map(|processed| {
                let processed = super::super::media_lifecycle::format_duration(processed);
                match progress.total {
                    Some(total) => format!(
                        "{processed} / {}",
                        super::super::media_lifecycle::format_duration(total)
                    ),
                    None => format!("{processed} processed"),
                }
            })
        });
        let region = div()
            .id(("queue-active", job.id().get()))
            .flex()
            .flex_col()
            .w_full()
            .justify_center();
        if let ActiveFeedback::Determinate(fraction) = feedback {
            return Some(
                region
                    .gap(ui_px(M.tight))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(ui_px(M.compact))
                            .child(
                                TextRole::Secondary
                                    .apply(div())
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(rgba(palette.secondary()))
                                    .child(timing.unwrap_or_default()),
                            )
                            .child(
                                TextRole::Status
                                    .apply(div())
                                    .flex_shrink_0()
                                    .child(format!("{}%", (fraction * 100.).floor() as u32)),
                            ),
                    )
                    .child(components::progress_track(
                        "job-progress",
                        "Job progress",
                        fraction,
                        palette,
                    )),
            );
        }
        timing.map(|timing| {
            region.child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child(timing),
            )
        })
    }

    fn row(
        job: &QueuedJob,
        cancelling: bool,
        palette: Palette,
        stacked: bool,
        actions: Div,
    ) -> Stateful<Div> {
        let source_name = file_name(job.operation().input());
        let output = destination(job);
        let output_name = file_name(output);
        let operation = job.operation().display_name();
        let state = status(job, cancelling);
        let output_path = output.to_string_lossy().into_owned();
        let requested = matches!(
            job.state(),
            QueueJobState::Failed(_) | QueueJobState::Cancelled
        );
        let destination_label = if requested {
            format!("Requested: {output_name}")
        } else {
            format!("→ {output_name}")
        };
        let destination_description = if requested {
            format!("Requested destination: {output_path}")
        } else {
            format!("Destination: {output_path}")
        };
        div()
            .id(("queue-job", job.id().get()))
            .role(Role::Group)
            .aria_label(format!("{source_name}, {operation}, {state}"))
            .aria_description(destination_description)
            .flex()
            .items_center()
            .gap(ui_px(M.related))
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .py(ui_px(density_metrics().extra_row_padding))
            .min_h(
                px(TextRole::Body.resolve().line_height
                    + TextRole::Secondary.resolve().line_height)
                    + ui_px(density_metrics().detail_gap),
            )
            .when(stacked, |row| row.flex_col().items_start())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .justify_center()
                    .gap(ui_px(density_metrics().detail_gap))
                    .when(stacked, |identity| identity.w_full())
                    .when(!stacked, |identity| identity.flex_1())
                    .child(components::with_tooltip(
                        TextRole::Body
                            .apply(div())
                            .id("source-name")
                            .truncate()
                            .child(source_name.clone()),
                        source_name,
                        palette,
                    ))
                    .child(components::with_tooltip(
                        TextRole::Secondary
                            .apply(div())
                            .id("destination")
                            .text_color(rgba(palette.secondary()))
                            .text_ellipsis_middle()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(format!("{operation} · {destination_label}")),
                        output_path,
                        palette,
                    )),
            )
            .child(
                actions
                    .when(stacked, |actions| actions.w_full())
                    .when(!stacked, |actions| actions.flex_shrink_0().items_center()),
            )
    }
}
#[cfg(windows)]
pub(crate) use view::{BodyState, HeaderState, body, bulk_edit_buttons, header};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::QueuedOperation;
    use crate::queue::execution::test_support::{
        FakeProcessControl, TestDirectory, media, poll, remux, start, tools,
    };
    use ::media::media::process::MediaProcessState;
    use ::media::{
        audio_extract::model::{AudioExtractFormat, AudioExtractRequest},
        media::{container::MediaContainer, intake::SourceIdentity, model::MediaFile},
        remux::model::RemuxRequest,
    };

    #[test]
    fn waiting_controls_follow_order_while_running_stopping_and_settling() {
        use super::WaitingAction as Action;
        use crate::queue::WaitingJobMove;
        let directory = TestDirectory::new("waiting-controls");
        let (identity, media) = media(&directory, "source.mkv");
        let mut queue = MediaQueue::new();
        let enqueue = |queue: &mut MediaQueue, name: &str| {
            queue
                .enqueue(
                    &identity,
                    &media,
                    remux(&media, directory.path().join(name)),
                )
                .unwrap()
        };
        let terminal = enqueue(&mut queue, "terminal.mkv");
        assert!(queue.cancel_queue());
        let active = enqueue(&mut queue, "active.mkv");
        let first = enqueue(&mut queue, "first.mkv");
        let second = enqueue(&mut queue, "second.mkv");
        let third = enqueue(&mut queue, "third.mkv");
        let process = FakeProcessControl::deferred_cancellation();
        let handle = process.clone();
        let mut launched = Vec::new();
        let mut launcher = |id, _| {
            launched.push(id);
            Ok(if id == active {
                process.clone()
            } else {
                FakeProcessControl::running()
            })
        };
        let tools = tools(&directory);
        let stopped = WaitingControls::for_job(&queue, first).unwrap();
        assert!(stopped.allows(Action::Edit));
        assert!(start(&mut queue, &tools, true, &mut launcher));
        assert_eq!(queue.active_job(), Some(active));
        assert!(WaitingControls::for_job(&queue, active).is_none());
        assert!(WaitingControls::for_job(&queue, terminal).is_none());
        let first_controls = WaitingControls::for_job(&queue, first).unwrap();
        assert_eq!(
            Action::ALL.map(|action| first_controls.allows(action)),
            [false, true, true, true, true]
        );
        let third_controls = WaitingControls::for_job(&queue, third).unwrap();
        assert_eq!(
            Action::ALL.map(|action| third_controls.allows(action)),
            [true, false, true, true, true]
        );
        assert!(queue.move_waiting(third, WaitingJobMove::Earlier).unwrap());
        assert_eq!(
            waiting_focus_after(&queue, third, third_controls.index, Action::Earlier),
            Some((third, Action::Earlier))
        );
        assert!(queue.move_waiting(third, WaitingJobMove::Earlier).unwrap());
        assert_eq!(
            waiting_focus_after(&queue, third, 1, Action::Earlier),
            Some((third, Action::Later))
        );
        assert!(queue.remove_waiting(first));
        assert_eq!(
            waiting_focus_after(&queue, first, 1, Action::Remove),
            Some((second, Action::Remove))
        );
        assert!(WaitingControls::for_job(&queue, first).is_none());
        assert!(queue.move_waiting(first, WaitingJobMove::Later).is_err());
        assert!(!queue.remove_waiting(active));
        assert!(
            queue
                .move_waiting(terminal, WaitingJobMove::Earlier)
                .is_err()
        );
        assert_eq!(queue.run_state(), QueueRunState::Running);
        assert!(queue.stop_after_current());
        assert!(queue.move_waiting(second, WaitingJobMove::Earlier).unwrap());
        assert!(queue.remove_waiting(third));
        assert_eq!(
            waiting_focus_after(&queue, third, 1, Action::Remove),
            Some((second, Action::Remove))
        );
        assert_eq!(queue.run_state(), QueueRunState::StoppingAfterCurrent);
        assert!(queue.cancel_current());
        assert!(
            WaitingControls::for_job(&queue, second)
                .unwrap()
                .allows(Action::Edit)
        );
        handle.set_state(MediaProcessState::Cancelled);
        poll(&mut queue, &tools, true, &mut launcher);
        assert_eq!(queue.run_state(), QueueRunState::Stopped);
        let remaining = WaitingControls::for_job(&queue, second).unwrap();
        assert_eq!(
            Action::ALL.map(|action| remaining.allows(action)),
            [false, false, true, true, true]
        );
        assert!(start(&mut queue, &tools, true, &mut launcher));
        assert_eq!(queue.active_job(), Some(second));
        assert_eq!(launched, [active, second]);
        assert_eq!(queue.jobs()[0].id(), terminal);
        assert_eq!(queue.jobs()[0].state(), &QueueJobState::Cancelled);
        assert_eq!(queue.jobs()[1].id(), active);
        assert_eq!(queue.jobs()[1].state(), &QueueJobState::Cancelled);
        assert_eq!(waiting_focus_after(&queue, second, 0, Action::Remove), None);
    }

    #[test]
    fn scheduler_controls_follow_owned_job_across_cancel_stop_and_restart() {
        use std::collections::VecDeque;
        let directory = TestDirectory::new("queue-control-transitions");
        let (identity, media) = media(&directory, "source.mkv");
        let mut queue = MediaQueue::new();
        let first_id = queue
            .enqueue(
                &identity,
                &media,
                remux(&media, directory.path().join("first.mkv")),
            )
            .unwrap();
        let second_id = queue
            .enqueue(
                &identity,
                &media,
                remux(&media, directory.path().join("second.mkv")),
            )
            .unwrap();
        let first = FakeProcessControl::deferred_cancellation();
        let first_handle = first.clone();
        let second = FakeProcessControl::deferred_cancellation();
        let second_handle = second.clone();
        let mut processes = VecDeque::from([first, second]);
        let mut launcher = |_, _| Ok(processes.pop_front().expect("one launch per job"));
        let tools = tools(&directory);
        let controls = |queue: &MediaQueue| Controls::new(queue, 0, None);
        assert_eq!(controls(&queue).status, SchedulerStatus::Idle);
        assert!(controls(&queue).allows(QueueAction::Start, None));
        assert!(!controls(&queue).allows(QueueAction::CancelQueue, None));
        assert_eq!(
            Controls::new(&queue, 0, Some("Media tools unavailable".to_owned())).status,
            SchedulerStatus::StartUnavailable
        );
        assert!(
            !Controls::new(&queue, 0, Some("Media tools unavailable".to_owned()))
                .allows(QueueAction::Start, None)
        );
        assert!(start(&mut queue, &tools, true, &mut launcher));
        assert_eq!(controls(&queue).status, SchedulerStatus::Running);
        assert!(controls(&queue).allows(QueueAction::CancelQueue, None));
        assert!(controls(&queue).allows(QueueAction::StopAfterCurrent, None));
        assert!(controls(&queue).allows(QueueAction::CancelCurrent, Some(first_id)));
        assert!(!controls(&queue).allows(QueueAction::CancelCurrent, Some(second_id)));
        first_handle.report_progress([
            "out_time_us=5000000".to_owned(),
            "progress=continue".to_owned(),
        ]);
        poll(&mut queue, &tools, true, &mut launcher);
        assert_eq!(
            job_progress(&queue, first_id).and_then(|progress| progress.fraction),
            Some(0.5)
        );
        assert!(job_progress(&queue, second_id).is_none());
        assert!(queue.stop_after_current());
        assert_eq!(controls(&queue).primary_label, "Stop after current");
        assert_eq!(controls(&queue).status, SchedulerStatus::Finishing);
        assert!(queue.cancel_current());
        assert_eq!(controls(&queue).status, SchedulerStatus::Cancelling);
        assert!(!controls(&queue).allows(QueueAction::CancelCurrent, Some(first_id)));
        assert!(!controls(&queue).allows(QueueAction::CancelQueue, None));
        assert!(!controls(&queue).allows(QueueAction::Start, None));
        poll(&mut queue, &tools, true, &mut launcher);
        assert_eq!(queue.active_job(), Some(first_id));
        assert_eq!(
            job_progress(&queue, first_id).and_then(|progress| progress.fraction),
            Some(0.5)
        );
        first_handle.set_state(MediaProcessState::Cancelled);
        poll(&mut queue, &tools, true, &mut launcher);
        assert_eq!(controls(&queue).status, SchedulerStatus::Idle);
        assert!(controls(&queue).allows(QueueAction::Start, None));
        assert!(start(&mut queue, &tools, true, &mut launcher));
        assert!(job_progress(&queue, first_id).is_none());
        assert!(job_progress(&queue, second_id).is_none()); // no measured progress yet
        assert!(!controls(&queue).allows(QueueAction::CancelCurrent, Some(first_id)));
        assert!(controls(&queue).allows(QueueAction::CancelCurrent, Some(second_id)));
        assert!(queue.cancel_queue());
        assert_eq!(controls(&queue).primary_label, "Start queue");
        assert_eq!(controls(&queue).status, SchedulerStatus::Cancelling);
        assert_eq!(queue.run_state(), QueueRunState::Stopped);
        assert!(!controls(&queue).allows(QueueAction::Start, None));
        assert!(!controls(&queue).allows(QueueAction::CancelQueue, None));
        second_handle.set_state(MediaProcessState::Cancelled);
        poll(&mut queue, &tools, true, &mut launcher);
        assert_eq!(controls(&queue).primary_label, "Start queue");
        assert_eq!(controls(&queue).status, SchedulerStatus::Idle);
        assert!(!controls(&queue).allows(QueueAction::Start, None));
        assert_eq!(queue.pending_count(), 0);
    }

    #[test]
    fn controls_show_encoder_discovery_when_the_admitted_head_cannot_launch() {
        use crate::queue::execution::test_support::{upscale, video_media};
        use ::media::{
            media::tools::VideoEncoderCapability, upscale::model::VideoEncoderSelection,
        };
        let directory = TestDirectory::new("encoder-controls");
        let (identity, media) = video_media(&directory);
        let mut queue = MediaQueue::new();
        let first = queue
            .enqueue(
                &identity,
                &media,
                upscale(
                    &media,
                    directory.path().join("cpu.mp4"),
                    VideoEncoderSelection::Cpu,
                    VideoEncoderCapability::Available,
                ),
            )
            .unwrap();
        let second = queue
            .enqueue(
                &identity,
                &media,
                upscale(
                    &media,
                    directory.path().join("auto.mp4"),
                    VideoEncoderSelection::Auto,
                    VideoEncoderCapability::Available,
                ),
            )
            .unwrap();
        let process = FakeProcessControl::running();
        let tools = tools(&directory);
        let mut launcher = |_, _| Ok(process.clone());
        assert!(start(&mut queue, &tools, false, &mut launcher));
        assert_eq!(queue.active_job(), Some(first));
        assert!(queue.cancel_current());
        poll(&mut queue, &tools, false, &mut launcher);
        assert_eq!(queue.active_job(), None);
        assert_eq!(queue.waiting_jobs().next().unwrap().id(), second);
        let controls = Controls::new(&queue, 0, None);
        assert_eq!(controls.status, SchedulerStatus::CheckingEncoders);
        assert_eq!(controls.primary_label, "Stop queue");
        assert!(controls.allows(QueueAction::StopAfterCurrent, None));
    }

    #[test]
    fn start_controls_project_the_entire_pending_set_and_readiness() {
        use crate::app::{
            Operation,
            discovery::{MediaToolsDiscovery, MediaToolsState},
        };
        let directory = TestDirectory::new("pending-controls");
        let mut app = Application::default();
        app.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Ready(tools(&directory)));
        let (identity, source) = media(&directory, "one.mkv");
        app.open_test_source(identity, source, Operation::Remux);
        let controls = Controls::for_app(&app);
        assert_eq!(controls.primary_label, "Start processing");
        assert_eq!(controls.primary, Some(QueueAction::Start));
        let (identity, source) = media(&directory, "two.mkv");
        app.open_test_source(identity, source, Operation::Remux);
        let controls = Controls::for_app(&app);
        assert_eq!(controls.primary_label, "Start queue");
        assert_eq!(controls.primary, Some(QueueAction::Start));
        app.source_workspace_editor_mut()
            .unwrap()
            .remux
            .set_custom_output_path(directory.path().join("missing/output.mkv"));
        let controls = Controls::for_app(&app);
        assert_eq!(controls.primary, None);
        assert_eq!(controls.status, SchedulerStatus::StartUnavailable);
        assert!(controls.start_blocker.unwrap().contains("two.mkv"));
    }

    fn job(id: u64, source: &Path, output: &Path, state: QueueJobState) -> QueuedJob {
        let mut job = QueuedJob::new(
            JobId::new(id),
            SourceIdentity::read(source).unwrap(),
            MediaFile {
                path: source.to_owned(),
                duration: None,
                streams: vec![],
                video_streams: vec![],
                audio_streams: vec![],
            },
            QueuedOperation::Remux(RemuxRequest {
                input: source.to_owned(),
                output: output.to_owned(),
                container: MediaContainer::Matroska,
            }),
        );
        job.set_state(state);
        job
    }
    #[test]
    fn empty_application_disables_scheduler_actions() {
        let controls = Controls::for_app(&Application::default());
        assert_eq!(controls.primary_label, "Start queue");
        assert_eq!(controls.status, SchedulerStatus::Idle);
        assert!(!controls.allows(QueueAction::Start, None));
        assert!(!controls.allows(QueueAction::CancelQueue, None));
        assert!(!controls.allows(QueueAction::CancelCurrent, Some(JobId::new(1))));
    }

    #[test]
    fn active_feedback_distinguishes_processing_finalization_and_cancellation() {
        assert_eq!(
            ActiveFeedback::new(None, false).busy_label(),
            Some("Processing")
        );
        let determinate = ActiveFeedback::new(Some(0.5), false);
        assert_eq!(determinate, ActiveFeedback::Determinate(0.5));
        assert_eq!(determinate.busy_label(), None);
        assert_eq!(
            ActiveFeedback::new(Some(1.), false).busy_label(),
            Some("Finalizing output")
        );
        assert_eq!(
            ActiveFeedback::new(Some(0.5), true).busy_label(),
            Some("Cancelling job")
        );
        assert_eq!(
            ActiveFeedback::new(Some(1.), true).busy_label(),
            Some("Cancelling job")
        );
    }

    #[test]
    fn progress_never_claims_completion_before_settlement() {
        for fraction in [None, Some(f32::NAN), Some(-0.1), Some(1.), Some(1.1)] {
            assert_eq!(unsettled_fraction(fraction), None);
        }
        assert_eq!(unsettled_fraction(Some(0.)), Some(0.));
        assert_eq!(unsettled_fraction(Some(0.999)), Some(0.999));
    }

    #[test]
    fn failure_details_use_the_bounded_diagnostic_and_actionable_reason() {
        use ::media::media::{
            execution::MediaExecutionFailure,
            process::{DEFAULT_DIAGNOSTIC_STDERR_LIMIT_BYTES, MediaProcessFailure},
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.mkv");
        std::fs::write(&source, b"media").unwrap();
        let output = dir.path().join("out.mkv");
        let diagnostic = format!(
            "{}\nfinal error marker",
            "x".repeat(DEFAULT_DIAGNOSTIC_STDERR_LIMIT_BYTES * 2)
        );
        let failed = job(
            1,
            &source,
            &output,
            QueueJobState::Failed(QueueJobFailure::Execution(MediaExecutionFailure::Process {
                reason: MediaProcessFailure::Exit(Some(1)),
                diagnostic,
            })),
        );
        let error = failure_error(&failed).unwrap();
        let retained = error.diagnostic().unwrap();
        assert!(retained.len() <= DEFAULT_DIAGNOSTIC_STDERR_LIMIT_BYTES);
        let details = failure_details(&failed).unwrap();
        assert!(details.starts_with(error.message()));
        assert!(details.contains(error.guidance().unwrap()));
        assert!(details.ends_with("final error marker"));
    }

    #[test]
    fn groups_preserve_job_identity_and_scheduler_order_across_states() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("a long source filename with spaces.mkv");
        std::fs::write(&source, b"media").unwrap();
        let requested = dir.path().join("output.mkv");
        let actual = dir.path().join("output (1).mkv");
        let mut jobs = [
            job(
                1,
                &source,
                &requested,
                QueueJobState::Completed {
                    output: actual.clone(),
                },
            ),
            job(4, &source, &requested, QueueJobState::Waiting),
            job(
                2,
                &source,
                &requested,
                QueueJobState::Running {
                    output: actual.clone(),
                },
            ),
            job(3, &source, &requested, QueueJobState::Waiting),
            job(
                5,
                &source,
                &requested,
                QueueJobState::Failed(QueueJobFailure::SourceChanged),
            ),
            job(6, &source, &requested, QueueJobState::Cancelled),
        ];
        let audio_output = dir.path().join("output.m4a");
        jobs[3].replace_operation(QueuedOperation::AudioExtract(AudioExtractRequest {
            input: source.clone(),
            output: audio_output.clone(),
            audio_stream_index: 1,
            format: AudioExtractFormat::Aac,
        }));
        let ids = |section: Section| {
            section
                .jobs(&jobs)
                .map(|job| job.id().get())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Section::Processing), [2]);
        assert_eq!(ids(Section::Waiting), [4, 3]);
        assert_eq!(ids(Section::Finished), [1, 5, 6]);
        assert_eq!(
            summary(&jobs, 0, 0),
            "1 processing · 2 waiting · 3 finished"
        );
        assert!(
            failure_details(&jobs[4])
                .unwrap()
                .contains("source has changed")
        );
        let allowed = |job: &QueuedJob| {
            FinishedAction::ALL
                .into_iter()
                .filter(|action| action.allows(job))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            allowed(&jobs[0]),
            [FinishedAction::Open, FinishedAction::Reveal,]
        );
        assert_eq!(
            allowed(&jobs[4]),
            [
                FinishedAction::Retry,
                FinishedAction::Details,
                FinishedAction::CopyDetails,
            ]
        );
        assert_eq!(allowed(&jobs[5]), [FinishedAction::Retry]);
        assert!(allowed(&jobs[1]).is_empty());
        assert!(allowed(&jobs[2]).is_empty());
        assert!(failure_details(&jobs[0]).is_none());
        assert_eq!(summary(&[], 0, 0), "0 processing · 0 waiting · 0 finished");
        assert_eq!(summary(&[], 3, 0), "0 processing · 3 waiting · 0 finished");
        assert_eq!(summary(&[], 1, 2), "0 processing · 1 waiting · 2 finished");
        assert_eq!(
            summary(&jobs[0..1], 0, 0),
            "0 processing · 0 waiting · 1 finished"
        );
        assert_eq!(
            summary(&jobs[1..2], 0, 0),
            "0 processing · 1 waiting · 0 finished"
        );
        assert_eq!(
            summary(&jobs[2..3], 0, 0),
            "1 processing · 0 waiting · 0 finished"
        );
        assert_eq!(Section::Waiting.title(), "Waiting");
        assert_eq!(destination(&jobs[0]), actual);
        assert_eq!(destination(&jobs[2]), actual);
        assert_eq!(destination(&jobs[1]), requested);
        assert_eq!(destination(&jobs[3]), audio_output);
        assert_eq!(jobs[3].operation().display_name(), "Audio Extract");
        assert_eq!(destination(&jobs[4]), requested);
        assert_eq!(status(&jobs[2], true), "Cancelling");
        assert_eq!(status(&jobs[2], false), "Processing");
        assert_eq!(status(&jobs[0], true), "Completed");
        assert_eq!(status(&jobs[4], false), "Failed");
        assert_eq!(status(&jobs[5], false), "Cancelled");
        assert_eq!(file_name(&source), "a long source filename with spaces.mkv");
    }
}

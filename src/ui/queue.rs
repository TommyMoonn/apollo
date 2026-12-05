//! Queue presentation derived directly from the scheduler's retained records.

#[cfg(any(windows, test))]
use crate::{
    app::{Application, Operation, QueueAction},
    media::{
        error::{MediaError, MediaOutputContainer},
        progress::MediaProgress,
    },
    queue::{JobId, MediaQueue, QueueJobFailure, QueueJobState, QueueRunState, QueuedJob},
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
fn summary(jobs: &[QueuedJob]) -> String {
    let [processing, waiting, finished] = Section::ALL.map(|section| section.jobs(jobs).count());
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
    Stopped,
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
            Self::Stopped => "Stopped",
            Self::CheckingEncoders => "Checking encoders",
            Self::StartUnavailable => "Start unavailable",
            Self::Finishing => "Finishing current job",
            Self::Cancelling => "Cancelling",
        }
    }

    fn color(self, palette: crate::ui::design::Palette) -> u32 {
        use crate::ui::design::{STATUS_NEGATIVE, STATUS_PENDING, STATUS_POSITIVE};

        match self {
            Self::Idle => palette.faint(),
            Self::Running => STATUS_POSITIVE,
            Self::Stopped | Self::StartUnavailable => STATUS_NEGATIVE,
            Self::CheckingEncoders | Self::Finishing | Self::Cancelling => STATUS_PENDING,
        }
    }
}

/// Derive availability from the same readiness and ownership checks used at launch.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Controls {
    pub primary_label: &'static str,
    pub primary: Option<QueueAction>,
    pub status: SchedulerStatus,
    pub cancel_job: Option<JobId>,
    pub cancel_queue: bool,
}

#[cfg(any(windows, test))]
impl Controls {
    pub(crate) fn for_app(app: &Application) -> Self {
        Self::new(
            app.queue.scheduler(),
            app.queue_start_allowed(),
            app.discovery.settled_capabilities().is_some(),
        )
    }

    pub(crate) fn new(queue: &MediaQueue, start_allowed: bool, capabilities_ready: bool) -> Self {
        let active = queue.active_job();
        let cancelling = queue.cancellation_pending();
        let waiting = queue.waiting_jobs().next().is_some();
        let ready = queue.next_job_ready(capabilities_ready);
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
                    ("Start queue", None, SchedulerStatus::Finishing)
                }
                QueueRunState::Stopped => (
                    "Start queue",
                    (start_allowed && queue.can_start(capabilities_ready))
                        .then_some(QueueAction::Start),
                    if !waiting {
                        SchedulerStatus::Idle
                    } else if !start_allowed {
                        SchedulerStatus::StartUnavailable
                    } else if !ready {
                        SchedulerStatus::CheckingEncoders
                    } else {
                        SchedulerStatus::Stopped
                    },
                ),
            }
        };
        Self {
            primary_label,
            primary,
            status,
            cancel_job: active.filter(|_| !cancelling),
            cancel_queue: queue.pending_count() > 0 && !cancelling,
        }
    }

    pub(crate) fn allows(self, action: QueueAction, expected_job: Option<JobId>) -> bool {
        match action {
            QueueAction::Start | QueueAction::StopAfterCurrent => self.primary == Some(action),
            QueueAction::CancelCurrent => expected_job.is_some() && self.cancel_job == expected_job,
            QueueAction::CancelQueue => self.cancel_queue,
            _ => false,
        }
    }
}

/// Only forms that implement the shared QueueEdit mode may be opened from Queue.
#[cfg(any(windows, test))]
pub(crate) const fn editor_migrated(operation: Operation) -> bool {
    match operation {
        Operation::Remux
        | Operation::AudioMix
        | Operation::AudioExtract
        | Operation::VideoUpscale => true,
        Operation::FrameCapture => false,
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum WaitingAction {
    Earlier,
    Later,
    Edit,
    Remove,
}

#[cfg(any(windows, test))]
impl WaitingAction {
    pub(crate) const ALL: [Self; 4] = [Self::Earlier, Self::Later, Self::Edit, Self::Remove];

    #[cfg(windows)]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Earlier => "Move up",
            Self::Later => "Move down",
            Self::Edit => "Edit settings",
            Self::Remove => "Remove from queue",
        }
    }

    pub(crate) fn command(self, id: JobId) -> QueueAction {
        match self {
            Self::Earlier => QueueAction::MoveEarlier(id),
            Self::Later => QueueAction::MoveLater(id),
            Self::Edit => QueueAction::Edit(id),
            Self::Remove => QueueAction::Remove(id),
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WaitingControls {
    pub index: usize,
    count: usize,
    pub edit_blocked: Option<&'static str>,
}

#[cfg(any(windows, test))]
fn edit_unavailable(queue: &MediaQueue, job: &QueuedJob) -> Option<&'static str> {
    if !queue.can_edit() {
        return Some(match queue.run_state() {
            QueueRunState::Running => {
                "Stop the queue and wait for any active job to finish before editing."
            }
            QueueRunState::StoppingAfterCurrent | QueueRunState::Stopped => {
                "Wait for the active job to settle before editing."
            }
        });
    }
    (!editor_migrated(Operation::from(job.operation())))
        .then_some("Editing is unavailable for operations that have not been migrated.")
}

#[cfg(any(windows, test))]
impl WaitingControls {
    fn at(queue: &MediaQueue, job: &QueuedJob, index: usize, count: usize) -> Self {
        let edit_blocked = edit_unavailable(queue, job);
        Self {
            index,
            count,
            edit_blocked,
        }
    }

    pub(crate) fn for_job(queue: &MediaQueue, id: JobId) -> Option<Self> {
        let index = queue.waiting_jobs().position(|job| job.id() == id)?;
        let job = queue.waiting_jobs().nth(index)?;
        Some(Self::at(queue, job, index, queue.waiting_jobs().count()))
    }

    pub(crate) fn allows(self, action: WaitingAction) -> bool {
        match action {
            WaitingAction::Earlier => self.index > 0,
            WaitingAction::Later => self.index + 1 < self.count,
            WaitingAction::Edit => self.edit_blocked.is_none(),
            WaitingAction::Remove => true,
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
            QueueJobState::Completed { .. } => matches!(self, Self::Open | Self::Reveal),
            QueueJobState::Failed(_) => {
                matches!(self, Self::Retry | Self::Details | Self::CopyDetails)
            }
            QueueJobState::Cancelled => self == Self::Retry,
            _ => false,
        }
    }

    #[cfg(windows)]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open => crate::native::OutputAction::Open.label(),
            Self::Reveal => crate::native::OutputAction::Reveal.label(),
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
    use crate::ui::{
        components::{self, ActionIcon, ActionState, Button, StatusIcon, Tone},
        design::{METRICS as M, Palette, TextRole},
        shell,
    };
    use gpui::{Div, FocusHandle, Pixels, Role, Stateful, Window, div, prelude::*, px, rgba};

    pub(crate) fn header(
        queue: &MediaQueue,
        back: Stateful<Div>,
        add: Stateful<Div>,
        primary: Stateful<Div>,
        controls: Controls,
        palette: Palette,
    ) -> Div {
        shell::header(
            shell::header_row(
                Some(back),
                "Queue",
                TextRole::PageTitle,
                Some(summary(queue.jobs())),
                div().child(add),
                palette,
            ),
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(M.related))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(M.compact))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(8.))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(rgba(controls.status.color(palette))),
                            )
                            .child(components::with_tooltip(
                                TextRole::Status
                                    .apply(div())
                                    .id("scheduler-status")
                                    .min_w_0()
                                    .truncate()
                                    .child(controls.status.label()),
                                controls.status.label(),
                                palette,
                            )),
                    )
                    .child(primary),
            ),
            palette,
        )
    }
    pub(crate) struct BodyState<'a> {
        pub active_cancel: Option<Stateful<Div>>,
        pub action_error: Option<&'a str>,
        pub expanded: Option<JobId>,
        pub row_error: Option<(JobId, &'a str)>,
    }

    pub(crate) fn body(
        queue: &MediaQueue,
        state: BodyState<'_>,
        palette: Palette,
        window: &Window,
        animate: bool,
        mut waiting_action: impl FnMut(JobId, WaitingAction) -> (ActionState, Option<FocusHandle>),
        mut finished_action: impl FnMut(JobId, FinishedAction) -> (ActionState, Option<FocusHandle>),
    ) -> Div {
        let BodyState {
            active_cancel,
            action_error,
            expanded,
            row_error,
        } = state;
        let jobs = queue.jobs();
        if jobs.is_empty() {
            return div()
                .flex()
                .flex_col()
                .flex_auto()
                .flex_shrink_0()
                .w_full()
                .gap(px(M.related))
                .children(
                    action_error.map(|error| components::inline_message(error.to_owned(), palette)),
                )
                .child(components::centered_state(
                    components::StateIcon::Queue,
                    "Queue is empty",
                    "Choose a source and add a job to get started.",
                    None,
                    palette,
                ));
        }
        let measure_actions = |labels: &[&str]| {
            labels.iter().fold(px(0.), |width, label| {
                width
                    + Button::new("measure-queue-action", label, Tone::Standard)
                        .measured_width(window)
                    + px(M.compact)
            })
        };
        // Icon-only actions are square and share the standard button height.
        let icon_width = Button::new("measure-queue-icon", "Move up", Tone::Standard)
            .minimum_height()
            + px(M.compact);
        let waiting_width = icon_width * WaitingAction::ALL.len() as f32;
        let active_width = measure_actions(&["Cancel job"]);
        let status_width = ["Completed", "Failed", "Cancelled"]
            .into_iter()
            .map(|label| components::text_width(window.text_system(), TextRole::Status, label))
            .fold(px(0.), Pixels::max)
            + px(M.icon_size + M.tight);
        let finished_width = status_width
            + px(M.related)
            + (measure_actions(&["Open"]) + icon_width).max(measure_actions(&[
                FinishedAction::Details.label(),
                FinishedAction::Retry.label(),
            ]));
        let stacked = |section| {
            let actions = match section {
                Section::Processing => active_width,
                Section::Waiting => waiting_width,
                Section::Finished => finished_width,
            };
            window.viewport_size().width < actions + px(2. * (M.inset + M.rule) + M.related + 140.)
        };
        let mut active_cancel = active_cancel;
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(px(M.related))
            .children(
                action_error.map(|error| components::inline_message(error.to_owned(), palette)),
            )
            .children(
                Section::ALL
                    .into_iter()
                    .filter(|section| section.jobs(jobs).next().is_some())
                    .enumerate()
                    .map(|(section_index, section)| {
                        let count = section.jobs(jobs).count();
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(M.related))
                            .when(section_index > 0, |group| {
                                group.child(components::separator(palette))
                            })
                            .child(components::section_header(section.title(), []))
                            .children(
                                (section == Section::Waiting)
                                    .then(|| {
                                        section
                                            .jobs(jobs)
                                            .find_map(|job| edit_unavailable(queue, job))
                                    })
                                    .flatten()
                                    .map(|reason| {
                                        TextRole::Secondary
                                            .apply(div())
                                            .text_color(rgba(palette.secondary()))
                                            .child(reason)
                                    }),
                            )
                            .children(section.jobs(jobs).enumerate().map(|(index, job)| {
                                let active = queue.active_job() == Some(job.id());
                                let cancelling = active && queue.cancellation_pending();
                                let details = FinishedAction::Details.allows(job).then(|| {
                                    finished_button(
                                        job,
                                        FinishedAction::Details,
                                        expanded,
                                        palette,
                                        window,
                                        &mut finished_action,
                                    )
                                });
                                let actions = match section {
                                    Section::Processing => {
                                        components::selector(active_cancel.take()).justify_end()
                                    }
                                    Section::Waiting => waiting_actions(
                                        job,
                                        WaitingControls::at(queue, job, index, count),
                                        palette,
                                        window,
                                        &mut waiting_action,
                                    ),
                                    Section::Finished => {
                                        let buttons = [
                                            FinishedAction::Open,
                                            FinishedAction::Reveal,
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
                                            .flex_wrap()
                                            .items_center()
                                            .justify_end()
                                            .gap(px(M.related))
                                            .child(components::status(
                                                status_icon,
                                                status(job, cancelling),
                                                palette,
                                                details,
                                            ))
                                            .child(
                                                components::selector(buttons)
                                                    .justify_end()
                                                    .max_w_full(),
                                            )
                                    }
                                };
                                let mut content = div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(M.compact))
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
                                    content = content.child(active_progress(
                                        job,
                                        job_progress(queue, job.id()),
                                        cancelling,
                                        palette,
                                        animate,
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
                    }),
            )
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
            let icon = match action {
                WaitingAction::Earlier => ActionIcon::ArrowUp,
                WaitingAction::Later => ActionIcon::ArrowDown,
                WaitingAction::Edit => ActionIcon::Pencil,
                WaitingAction::Remove => ActionIcon::Trash,
            };
            let mut element = button
                .render_icon(icon, palette, window)
                .aria_label(format!(
                    "{} for {} ({})",
                    action.label(),
                    name,
                    job.operation().display_name()
                ));
            let description = if action == WaitingAction::Edit {
                controls
                    .edit_blocked
                    .map(|reason| format!("{reason} Destination: {output}"))
            } else {
                None
            };
            element = element
                .aria_description(description.unwrap_or_else(|| format!("Destination: {output}")));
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
            button.render_icon(ActionIcon::Folder, palette, window)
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
            .gap(px(M.tight))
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
                    .max_h(px(crate::ui::layout::DIAGNOSTIC_MAX_HEIGHT))
                    .overflow_scroll()
                    .border(px(M.rule))
                    .border_color(rgba(palette.border()))
                    .p(px(M.compact))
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
        cancelling: bool,
        palette: Palette,
        animate: bool,
    ) -> Stateful<Div> {
        let fraction = progress.and_then(|progress| progress.fraction);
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
            .min_h(px(M.progress_height))
            .justify_center();
        if !cancelling && let Some(fraction) = unsettled_fraction(fraction) {
            return region
                .gap(px(M.tight))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(M.compact))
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
                ));
        }
        let label = if cancelling {
            "Cancelling job"
        } else if fraction.is_some_and(|value| value.is_finite() && value >= 1.) {
            "Finalizing output"
        } else {
            "Processing"
        };
        region.child(
            div()
                .flex()
                .items_center()
                .gap(px(M.related))
                .child(
                    components::spinner("job-progress", label, palette, animate)
                        .justify_start()
                        .flex_1()
                        .min_w_0(),
                )
                .children(timing.map(|timing| {
                    TextRole::Secondary
                        .apply(div())
                        .text_color(rgba(palette.secondary()))
                        .child(timing)
                })),
        )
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
            .gap(px(M.related))
            .min_w_0()
            .when(stacked, |row| row.flex_col().items_start().w_full())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(M.tight))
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
                    .when(!stacked, |actions| actions.flex_shrink_0()),
            )
    }
}
#[cfg(windows)]
pub(crate) use view::{BodyState, body, header};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio_extract::model::{AudioExtractFormat, AudioExtractRequest},
        media::{container::MediaContainer, intake::SourceIdentity, model::MediaFile},
        queue::QueuedOperation,
        remux::model::RemuxRequest,
    };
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
    fn progress_never_claims_completion_before_settlement() {
        for fraction in [None, Some(f32::NAN), Some(-0.1), Some(1.), Some(1.1)] {
            assert_eq!(unsettled_fraction(fraction), None);
        }
        assert_eq!(unsettled_fraction(Some(0.)), Some(0.));
        assert_eq!(unsettled_fraction(Some(0.999)), Some(0.999));
    }

    #[test]
    fn failure_details_use_the_bounded_diagnostic_and_actionable_reason() {
        use crate::media::{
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
        assert_eq!(summary(&jobs), "1 processing · 2 waiting · 3 finished");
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
            [FinishedAction::Open, FinishedAction::Reveal]
        );
        assert_eq!(
            allowed(&jobs[4]),
            [
                FinishedAction::Retry,
                FinishedAction::Details,
                FinishedAction::CopyDetails
            ]
        );
        assert_eq!(allowed(&jobs[5]), [FinishedAction::Retry]);
        assert!(allowed(&jobs[1]).is_empty());
        assert!(allowed(&jobs[2]).is_empty());
        assert!(failure_details(&jobs[0]).is_none());
        assert_eq!(summary(&[]), "0 processing · 0 waiting · 0 finished");
        assert_eq!(
            summary(&jobs[0..1]),
            "0 processing · 0 waiting · 1 finished"
        );
        assert_eq!(
            summary(&jobs[1..2]),
            "0 processing · 1 waiting · 0 finished"
        );
        assert_eq!(
            summary(&jobs[2..3]),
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

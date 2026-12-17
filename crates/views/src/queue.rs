//! Queue presentation derived directly from the scheduler's retained records.

#[cfg(any(windows, test))]
mod drag;
#[cfg(any(windows, test))]
mod viewport;
#[cfg(windows)]
pub(crate) use drag::{QueueDrag, QueueDragItem};
#[cfg(windows)]
pub(crate) use viewport::RowViewport;

#[cfg(any(windows, test))]
use ::media::media::{
    error::{MediaError, MediaOutputContainer},
    progress::MediaProgress,
};
#[cfg(any(windows, test))]
use app_core::{
    app::{
        Application, QueueAction,
        queue::{
            QueueProjectionRevision, QueueWorkflow, StartBlocker, WaitingTarget,
            entries::PendingEntryRow,
        },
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
        Self::of_state(job.state())
    }
    fn of_state(state: &QueueJobState) -> Self {
        match state {
            QueueJobState::Preparing
            | QueueJobState::Starting { .. }
            | QueueJobState::Running { .. }
            | QueueJobState::Finalizing { .. } => Self::Processing,
            QueueJobState::Waiting => Self::Waiting,
            QueueJobState::Completed { .. }
            | QueueJobState::Failed(_)
            | QueueJobState::Cancelled => Self::Finished,
        }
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
#[derive(Default)]
struct JobSections {
    indices: [Vec<usize>; 3],
}

#[cfg(any(windows, test))]
impl JobSections {
    fn new(jobs: &[QueuedJob]) -> Self {
        let mut sections = Self::default();
        for (index, job) in jobs.iter().enumerate() {
            sections.indices[Section::of(job) as usize].push(index);
        }
        sections
    }

    fn jobs<'a>(
        &'a self,
        section: Section,
        jobs: &'a [QueuedJob],
    ) -> impl Iterator<Item = &'a QueuedJob> + 'a {
        self.indices[section as usize]
            .iter()
            .map(|&index| &jobs[index])
    }

    fn count(&self, section: Section) -> usize {
        self.indices[section as usize].len()
    }
}

/// Section indices and pending labels only; current job state/progress stays in the scheduler.
#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct QueueProjection {
    revision: Option<QueueProjectionRevision>,
    sections: JobSections,
    pub(crate) pending: Vec<PendingEntryRow>,
    pub(crate) cancelled: Vec<PendingEntryRow>,
    pub(crate) waiting_groups: [Vec<WaitingTarget>; 2],
}

#[cfg(any(windows, test))]
impl QueueProjection {
    /// None means no work; Some reports whether focus membership may have changed.
    pub(crate) fn refresh(
        &mut self,
        queue: &QueueWorkflow,
        capabilities: Option<::media::upscale::draft::UpscaleEncoderCapabilities<'_>>,
    ) -> Option<bool> {
        let revision = queue.projection_revision(capabilities);
        if self.revision.as_ref() == Some(&revision) {
            return None;
        }
        let sections_changed = self
            .revision
            .as_ref()
            .is_none_or(|previous| previous.scheduler_revision() != revision.scheduler_revision());
        if sections_changed {
            self.sections = JobSections::new(queue.scheduler().jobs());
            self.waiting_groups[0] = self
                .sections
                .jobs(Section::Waiting, queue.scheduler().jobs())
                .map(|job| WaitingTarget::Admitted(job.id()))
                .collect();
        }
        // A row gaining or losing Retry needs its focus handle synced too.
        let retryable = |rows: &[PendingEntryRow]| {
            rows.iter()
                .filter(|row| row.retry_inspection)
                .map(|row| row.id)
                .collect::<Vec<_>>()
        };
        let retry_before = retryable(&self.pending);
        self.pending = queue.pending_entry_rows(capabilities);
        let retry_changed = retry_before != retryable(&self.pending);
        self.cancelled = queue.cancelled_entry_rows();
        let pending_order: Vec<_> = self
            .pending
            .iter()
            .map(|entry| WaitingTarget::Pending(entry.id))
            .collect();
        let focus_changed =
            sections_changed || retry_changed || self.waiting_groups[1] != pending_order;
        self.waiting_groups[1] = pending_order;
        self.revision = Some(revision);
        Some(focus_changed)
    }

    pub(crate) fn waiting_jobs<'a>(
        &'a self,
        queue: &'a MediaQueue,
    ) -> impl Iterator<Item = &'a QueuedJob> + 'a {
        self.sections.jobs(Section::Waiting, queue.jobs())
    }

    pub(crate) fn finished_jobs<'a>(
        &'a self,
        queue: &'a MediaQueue,
    ) -> impl Iterator<Item = &'a QueuedJob> + 'a {
        self.sections.jobs(Section::Finished, queue.jobs())
    }

    pub(crate) fn admitted_count(&self) -> usize {
        self.sections.count(Section::Processing) + self.sections.count(Section::Waiting)
    }

    pub(crate) fn has_finished(&self) -> bool {
        self.sections.count(Section::Finished) > 0 || !self.cancelled.is_empty()
    }
}

#[cfg(any(windows, test))]
fn summary(sections: &JobSections, pending_entries: usize, cancelled_entries: usize) -> String {
    let [processing, waiting, finished] = Section::ALL.map(|section| sections.count(section));
    let waiting = waiting + pending_entries;
    let finished = finished + cancelled_entries;
    format!("{processing} processing · {waiting} waiting · {finished} finished")
}

#[cfg(any(windows, test))]
fn destination(job: &QueuedJob) -> &Path {
    destination_for(job.state(), job.operation().output())
}

#[cfg(any(windows, test))]
fn destination_for<'a>(state: &'a QueueJobState, requested: &'a Path) -> &'a Path {
    match state {
        QueueJobState::Starting { output }
        | QueueJobState::Running { output }
        | QueueJobState::Finalizing { output }
        | QueueJobState::Completed { output } => output,
        _ => requested,
    }
}

#[cfg(any(windows, test))]
fn status(job: &QueuedJob, cancelling: bool) -> &'static str {
    status_for(job.state(), cancelling)
}

#[cfg(any(windows, test))]
fn status_for(state: &QueueJobState, cancelling: bool) -> &'static str {
    match state {
        QueueJobState::Preparing
        | QueueJobState::Starting { .. }
        | QueueJobState::Running { .. }
        | QueueJobState::Finalizing { .. }
            if cancelling =>
        {
            "Cancelling"
        }
        QueueJobState::Preparing => "Preparing",
        QueueJobState::Starting { .. } => "Starting",
        QueueJobState::Running { .. } => "Processing",
        QueueJobState::Finalizing { .. } => "Finalizing",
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
    CheckingAdmission,
    Attention,
    Checking,
    Finalizing,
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
            Self::CheckingAdmission => "Checking queue",
            Self::Attention => "Needs attention",
            Self::Checking => "Checking",
            Self::Finalizing => "Finalizing",
            Self::Finishing => "Finishing current job",
            Self::Cancelling => "Cancelling",
        }
    }

    fn color(self, palette: ::ui::design::Palette) -> u32 {
        match self {
            Self::Idle | Self::Checking => palette.faint(),
            Self::Finalizing => palette.status_pending,
            Self::Running => palette.status_positive,
            Self::Attention => palette.status_negative,
            Self::CheckingEncoders
            | Self::CheckingAdmission
            | Self::Finishing
            | Self::Cancelling => palette.status_pending,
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
    pub start_blocker: Option<StartBlocker>,
}

#[cfg(any(windows, test))]
impl Controls {
    pub(crate) fn for_app(app: &Application) -> Self {
        let queue = app.queue().scheduler();
        Self::for_counts(
            app,
            queue.pending_count(),
            app.queue().pending_entry_count(),
        )
    }

    pub(crate) fn for_projection(app: &Application, projection: &QueueProjection) -> Self {
        Self::for_counts(app, projection.admitted_count(), projection.pending.len())
    }

    fn for_counts(app: &Application, admitted: usize, pending: usize) -> Self {
        let queue = app.queue().scheduler();
        let blocker = if queue.can_edit() && admitted + pending > 0 {
            app.start_status()
        } else {
            None
        };
        let mut controls = Self::from_counts(queue, admitted, pending, blocker);
        if app.admission_active() {
            controls.primary_label = if app.admission_retired() {
                "Cancelling"
            } else {
                "Cancel start"
            };
            controls.primary = (!app.admission_retired()).then_some(QueueAction::CancelAdmission);
            controls.status = if app.admission_retired() {
                SchedulerStatus::Cancelling
            } else {
                SchedulerStatus::CheckingAdmission
            };
            controls.start_blocker = None;
        }
        controls
    }

    #[cfg(test)]
    pub(crate) fn new(
        queue: &MediaQueue,
        pending: usize,
        start_blocker: Option<StartBlocker>,
    ) -> Self {
        Self::from_counts(queue, queue.pending_count(), pending, start_blocker)
    }

    fn from_counts(
        queue: &MediaQueue,
        admitted: usize,
        pending: usize,
        start_blocker: Option<StartBlocker>,
    ) -> Self {
        let mut controls = Self::project(
            queue.run_state(),
            queue.active_job(),
            queue.cancellation_pending(),
            queue.can_edit(),
            admitted,
            pending,
            start_blocker,
        );
        if queue.is_finalizing() {
            controls.cancel_job = None;
            controls.status = SchedulerStatus::Finalizing;
        }
        controls
    }

    fn project(
        run_state: QueueRunState,
        active: Option<JobId>,
        cancelling: bool,
        can_edit: bool,
        admitted: usize,
        pending: usize,
        start_blocker: Option<StartBlocker>,
    ) -> Self {
        let count = admitted + pending;
        let unfinished = count > 0;
        let start_label = app_core::app::queue::start_label(count);
        let (primary_label, primary, status) = if cancelling {
            (
                if run_state == QueueRunState::Stopped {
                    "Start queue"
                } else {
                    "Stop after current"
                },
                None,
                SchedulerStatus::Cancelling,
            )
        } else {
            match run_state {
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
                    if let Some(blocker) = &start_blocker {
                        if blocker.attention > 0 {
                            SchedulerStatus::Attention
                        } else {
                            SchedulerStatus::Checking
                        }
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
            cancel_queue: !can_edit && admitted > 0 && !cancelling,
            start_blocker,
        }
    }

    pub(crate) fn explanation(&self) -> String {
        if let Some(blocker) = &self.start_blocker {
            return blocker.message();
        }
        match self.status {
            SchedulerStatus::CheckingAdmission => "Checking queue",
            SchedulerStatus::Finalizing => {
                "Finalizing output. This job can no longer be cancelled."
            }
            SchedulerStatus::Finishing => "Stopping after the current job",
            SchedulerStatus::Cancelling => "Cancelling",
            SchedulerStatus::Running => "Processing queue",
            SchedulerStatus::CheckingEncoders => "Checking encoders",
            _ => "",
        }
        .to_owned()
    }

    pub(crate) fn allows(&self, action: QueueAction, expected_job: Option<JobId>) -> bool {
        match action {
            QueueAction::Start | QueueAction::StopAfterCurrent | QueueAction::CancelAdmission => {
                self.primary == Some(action)
            }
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
    fn unavailable(self) -> &'static str {
        match self {
            Self::Earlier => "Unavailable. Already first in this group.",
            Self::Later => "Unavailable. Already last in this group.",
            Self::Duplicate | Self::Edit => "Unavailable. A successful inspection is required.",
            Self::Remove => "Unavailable",
        }
    }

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

/// The next row takes the removed row's position; at the end, use the previous row.
#[cfg(any(windows, test))]
pub(crate) fn focus_after_removal<T>(
    rows: impl Iterator<Item = T>,
    previous_index: usize,
) -> Option<T> {
    rows.take(previous_index.saturating_add(1)).last()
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
        let id = focus_after_removal(queue.waiting_jobs().map(|job| job.id()), previous_index)?;
        return Some((id, WaitingAction::Remove));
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
    fraction
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.min(0.99))
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
enum ActiveFeedback {
    Determinate(f32),
    Finalizing(Option<f32>),
    Busy(&'static str),
}

#[cfg(any(windows, test))]
impl ActiveFeedback {
    fn new(fraction: Option<f32>, cancelling: bool, state: &QueueJobState) -> Self {
        if cancelling {
            Self::Busy("Cancelling job")
        } else if matches!(state, QueueJobState::Preparing) {
            Self::Busy("Preparing")
        } else if matches!(state, QueueJobState::Starting { .. }) {
            Self::Busy("Starting")
        } else if matches!(state, QueueJobState::Finalizing { .. }) {
            Self::Finalizing(unsettled_fraction(fraction))
        } else if let Some(fraction) = unsettled_fraction(fraction) {
            Self::Determinate(fraction)
        } else {
            Self::Busy("Processing")
        }
    }

    fn fraction(self) -> Option<f32> {
        match self {
            Self::Determinate(fraction) => Some(fraction),
            Self::Finalizing(fraction) => fraction,
            Self::Busy(_) => None,
        }
    }

    fn busy_label(self) -> Option<&'static str> {
        match self {
            Self::Busy(label) => Some(label),
            Self::Determinate(_) => None,
            Self::Finalizing(_) => Some("Finalizing output"),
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
    Some(failure_error_for(failure, job.operation().output()))
}

#[cfg(any(windows, test))]
fn failure_error_for(failure: &QueueJobFailure, output: &Path) -> MediaError {
    match failure {
        QueueJobFailure::SourceUnavailable(error) => MediaError::from_intake_error(error),
        QueueJobFailure::SourceChanged => MediaError::source_changed(failure.to_string()),
        QueueJobFailure::Preparation(error) => error.user_error(),
        QueueJobFailure::PreparationWorkerLaunch(_) | QueueJobFailure::PreparationWorkerStopped => {
            MediaError::preparation_failed(failure.to_string())
        }
        QueueJobFailure::ProcessStart(error) => MediaError::from_process_start_error(error),
        QueueJobFailure::Execution(error) => {
            let container = match output.extension().and_then(|ext| ext.to_str()) {
                Some(ext) if ext.eq_ignore_ascii_case("mp4") => MediaOutputContainer::Mp4,
                Some(ext) if ext.eq_ignore_ascii_case("mkv") => MediaOutputContainer::Mkv,
                _ => MediaOutputContainer::Other,
            };
            MediaError::from_execution_failure(error, container)
        }
    }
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
    #[cfg(windows)]
    const ROW: [Self; 4] = [Self::Reveal, Self::Open, Self::Details, Self::Retry];

    pub(crate) const ALL: [Self; 5] = [
        Self::Open,
        Self::Reveal,
        Self::Retry,
        Self::Details,
        Self::CopyDetails,
    ];

    pub(crate) fn allows(self, job: &QueuedJob) -> bool {
        self.allows_state(job.state())
    }

    fn allows_state(self, state: &QueueJobState) -> bool {
        match state {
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
    failure_error(job).as_ref().map(error_details)
}

#[cfg(any(windows, test))]
fn error_details(error: &MediaError) -> String {
    let mut details = error.message().to_owned();
    if let Some(guidance) = error.guidance() {
        details.push_str("\n\n");
        details.push_str(guidance);
    }
    if let Some(diagnostic) = error.diagnostic() {
        details.push_str("\n\n");
        details.push_str(diagnostic);
    }
    details
}

#[cfg(windows)]
mod view {
    use super::*;
    use crate::shell;
    use ::ui::{
        components::{self, ActionState, Button, IconRole, StatusIcon, Tone},
        design::{METRICS as M, Palette, TextRole, density_metrics, ui_px},
    };
    use app_core::app::queue::{
        WaitingTarget,
        entries::{PendingEntryRow, QueueEntryId},
    };
    use gpui::{Div, FocusHandle, Pixels, Role, Stateful, Window, div, prelude::*, px, rgba};

    #[derive(Clone)]
    pub(super) struct RowIdentity {
        pub(super) name: String,
        detail: String,
        destination_path: Option<String>,
    }

    impl RowIdentity {
        fn for_job(job: &QueuedJob) -> Self {
            let output = destination(job);
            let output_name = file_name(output);
            let destination_label = if matches!(
                job.state(),
                QueueJobState::Failed(_) | QueueJobState::Cancelled
            ) {
                format!("Requested: {output_name}")
            } else {
                format!("→ {output_name}")
            };
            Self {
                name: file_name(job.operation().input()),
                detail: format!("{} · {destination_label}", job.operation().display_name()),
                destination_path: Some(output.to_string_lossy().into_owned()),
            }
        }

        fn for_pending(entry: &PendingEntryRow, can_edit: bool) -> Self {
            Self {
                name: entry.name.clone(),
                detail: format!(
                    "{} · {}{}",
                    entry.operation.label(),
                    entry.status,
                    if can_edit { "" } else { " · Next start" }
                ),
                destination_path: None,
            }
        }

        pub(super) fn padding(&self) -> Pixels {
            if self.destination_path.is_some() {
                ui_px(density_metrics().extra_row_padding)
            } else {
                px(0.)
            }
        }

        pub(super) fn render(&self, palette: Palette, tooltips: bool) -> Div {
            let admitted = self.destination_path.is_some();
            let name = TextRole::Body
                .apply(div())
                .min_w_0()
                .truncate()
                .child(self.name.clone());
            let detail = if admitted {
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .text_ellipsis_middle()
                    .whitespace_nowrap()
                    .overflow_hidden()
            } else {
                TextRole::Status.apply(div()).min_w_0().truncate()
            }
            .child(self.detail.clone());
            let identity = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .when(admitted, |identity| identity.justify_center())
                .gap(ui_px(if admitted {
                    density_metrics().detail_gap
                } else {
                    M.tight
                }));
            if let Some(path) = self.destination_path.as_ref().filter(|_| tooltips) {
                identity
                    .child(components::with_tooltip(
                        name.id("source-name"),
                        self.name.clone(),
                        palette,
                    ))
                    .child(components::with_tooltip(
                        detail.id("destination"),
                        path.clone(),
                        palette,
                    ))
            } else {
                identity.child(name).child(detail)
            }
        }
    }

    pub(crate) struct HeaderState<'a> {
        pub pending_entries: usize,
        pub cancelled_entries: usize,
        pub projection: &'a QueueProjection,
        pub back: Stateful<Div>,
        pub add: Stateful<Div>,
        pub scheduler_actions: Div,
        pub explanation: Div,
        pub controls: Controls,
    }

    pub(crate) fn header(state: HeaderState<'_>, palette: Palette, window: &Window) -> Div {
        let HeaderState {
            pending_entries,
            cancelled_entries,
            projection,
            back,
            add,
            scheduler_actions,
            explanation,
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
                Some(summary(
                    &projection.sections,
                    pending_entries,
                    cancelled_entries,
                )),
                Some(status),
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(ui_px(M.action_gap))
                    .child(add)
                    .when(
                        projection.admitted_count() > 0
                            || pending_entries > 0
                            || controls.status == SchedulerStatus::CheckingAdmission
                            || controls.status == SchedulerStatus::Cancelling,
                        |actions| actions.child(scheduler_actions),
                    ),
                palette,
            ),
            Some(explanation),
            palette,
        )
    }

    pub(crate) struct BodyState<'a> {
        pub projection: &'a QueueProjection,
        pub active_cancel: Option<Stateful<Div>>,
        pub clear_finished: Option<Stateful<Div>>,
        pub action_error: Option<&'a str>,
        pub expanded: Option<JobId>,
        pub row_errors: &'a std::collections::HashMap<(JobId, FinishedAction), String>,
        pub drag: &'a QueueDrag,
        pub viewport: &'a RowViewport,
        pub reorder_enabled: bool,
        /// Present only for rows whose failed or changed source can be inspected again.
        pub retry_inspection: &'a mut dyn FnMut(QueueEntryId) -> (ActionState, Option<FocusHandle>),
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
            projection,
            active_cancel,
            clear_finished,
            action_error,
            expanded,
            row_errors,
            drag,
            viewport,
            reorder_enabled,
            retry_inspection,
        } = state;
        let jobs = queue.jobs();
        let pending_entries = &projection.pending;
        let cancelled_entries = &projection.cancelled;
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
        let retry_width = measure_actions(&["Retry"]);
        let active_width = measure_actions(&["Cancel job"])
            + ["Processing", "Cancelling job"]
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
                "Checking",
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
                        projection.sections.count(*section) > 0
                            || (*section == Section::Waiting && !pending_entries.is_empty())
                            || (*section == Section::Finished && !cancelled_entries.is_empty())
                    })
                    .enumerate()
                    .map(|(section_index, section)| {
                        let count = projection.sections.count(section);
                        div()
                            .flex()
                            .flex_col()
                            .gap(ui_px(density_metrics().queue_gap))
                            .when(section_index > 0, |group| {
                                group.child(components::separator(palette))
                            })
                            .child(div().flex().flex_col().min_w_0().gap(ui_px(M.rule)).child({
                                let actions = match section {
                                    Section::Finished => {
                                        clear_finished.take().into_iter().collect::<Vec<_>>()
                                    }
                                    Section::Waiting | Section::Processing => Vec::new(),
                                };
                                components::section_header(section.title(), actions)
                            }))
                            .children(projection.sections.jobs(section, jobs).enumerate().map(
                                |(index, job)| {
                                    let key = WaitingTarget::Admitted(job.id());
                                    let variable = section == Section::Processing
                                        || expanded == Some(job.id())
                                        || FinishedAction::ALL.iter().any(|action| {
                                            row_errors.contains_key(&(job.id(), *action))
                                        });
                                    if !variable
                                        && let Some(height) = viewport.offscreen(key, window)
                                    {
                                        let handles = match section {
                                            Section::Waiting => WaitingAction::ALL
                                                .into_iter()
                                                .filter(|action| {
                                                    WaitingControls { index, count }.allows(*action)
                                                })
                                                .filter_map(|action| {
                                                    waiting_action(job.id(), action).1
                                                })
                                                .collect(),
                                            Section::Finished => FinishedAction::ROW
                                                .into_iter()
                                                .filter(|action| action.allows(job))
                                                .filter_map(|action| {
                                                    finished_action(job.id(), action).1
                                                })
                                                .collect(),
                                            Section::Processing => Vec::new(),
                                        };
                                        if let Some(slot) =
                                            viewport.placeholder(key, height, handles, window)
                                        {
                                            return if section == Section::Waiting {
                                                drag.measure(key, slot)
                                            } else {
                                                slot
                                            };
                                        }
                                    }
                                    let active = queue.active_job() == Some(job.id());
                                    let cancelling = active && queue.cancellation_pending();
                                    let progress = job_progress(queue, job.id());
                                    let feedback = ActiveFeedback::new(
                                        progress.and_then(|progress| progress.fraction),
                                        cancelling,
                                        job.state(),
                                    );
                                    let actions = match section {
                                        Section::Processing => div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_end()
                                            .gap(ui_px(M.related))
                                            .children(feedback.busy_label().map(|label| {
                                                if feedback.fraction().is_some() {
                                                    TextRole::Status
                                                        .apply(div())
                                                        .id("active-job-status")
                                                        .flex_shrink_0()
                                                        .child(label)
                                                } else {
                                                    components::spinner(
                                                        "active-job-status",
                                                        label,
                                                        palette,
                                                    )
                                                    .flex_shrink_0()
                                                }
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
                                            let buttons = FinishedAction::ROW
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
                                                QueueJobState::Failed(_) => {
                                                    Some(StatusIcon::Failed)
                                                }
                                                QueueJobState::Cancelled => {
                                                    Some(StatusIcon::Cancelled)
                                                }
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
                                    let identity = RowIdentity::for_job(job);
                                    let mut content = div()
                                        .flex()
                                        .flex_col()
                                        .gap(ui_px(density_metrics().row_gap))
                                        .child(row(
                                            job,
                                            cancelling,
                                            palette,
                                            stacked(section),
                                            actions,
                                            &identity,
                                            if section == Section::Waiting {
                                                drag.grip(
                                                    WaitingTarget::Admitted(job.id()),
                                                    identity.clone(),
                                                    palette,
                                                    reorder_enabled,
                                                    stacked(section),
                                                )
                                            } else {
                                                None
                                            },
                                        ));
                                    if active {
                                        content = content.children(active_progress(
                                            job, progress, feedback, palette, window,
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
                                        for error in
                                            FinishedAction::ALL.into_iter().filter_map(|action| {
                                                row_errors.get(&(job.id(), action))
                                            })
                                        {
                                            content = content.child(components::inline_message(
                                                error.to_owned(),
                                                palette,
                                            ));
                                        }
                                    }
                                    let content = viewport.measure(key, content, variable);
                                    if section == Section::Waiting {
                                        drag.wrap(
                                            WaitingTarget::Admitted(job.id()),
                                            content,
                                            palette,
                                            index,
                                            false,
                                        )
                                    } else {
                                        with_row_separator(content, palette, index > 0)
                                    }
                                },
                            ))
                            .children(if section == Section::Waiting {
                                pending_entries
                                    .iter()
                                    .enumerate()
                                    .map(|(index, entry)| {
                                        let allowed = |action| match action {
                                            WaitingAction::Earlier => index > 0,
                                            WaitingAction::Later => {
                                                index + 1 < pending_entries.len()
                                            }
                                            WaitingAction::Edit => entry.editable,
                                            WaitingAction::Duplicate => entry.duplicable,
                                            WaitingAction::Remove => true,
                                        };
                                        let stacked_row = stacked(section)
                                            || (entry.retry_inspection
                                                && shell::content_width(window)
                                                    < waiting_width
                                                        + retry_width
                                                        + ui_px(M.related + 140.));
                                        let key = WaitingTarget::Pending(entry.id);
                                        if let Some(height) =
                                            viewport.offscreen(key, window).or_else(|| {
                                                (!stacked_row)
                                                    .then(|| {
                                                        viewport
                                                            .initial_pending_height(index, window)
                                                    })
                                                    .flatten()
                                            })
                                        {
                                            let handles = entry
                                                .retry_inspection
                                                .then(|| retry_inspection(entry.id).1)
                                                .flatten()
                                                .into_iter()
                                                .chain(
                                                    WaitingAction::ALL
                                                        .into_iter()
                                                        .filter(|action| allowed(*action))
                                                        .filter_map(|action| {
                                                            pending_action(entry.id, action).1
                                                        }),
                                                )
                                                .collect();
                                            if let Some(slot) =
                                                viewport.placeholder(key, height, handles, window)
                                            {
                                                return drag.measure(key, slot);
                                            }
                                        }
                                        let actions = WaitingAction::ALL.map(|action| {
                                            let mut button = Button::new(
                                                (action.pending_label_id(), entry.id.get()),
                                                action.label(),
                                                Tone::Standard,
                                            );
                                            let focus = if allowed(action) {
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
                                                element.aria_description(action.unavailable())
                                            }
                                        });
                                        let retry = entry.retry_inspection.then(|| {
                                            let mut button = Button::new(
                                                ("pending-retry-inspection", entry.id.get()),
                                                "Retry",
                                                Tone::Standard,
                                            );
                                            let (state, focus) = retry_inspection(entry.id);
                                            button.state = state;
                                            let element =
                                                button.render(palette, window).aria_label(format!(
                                                    "Retry inspection for {}",
                                                    entry.name
                                                ));
                                            match focus {
                                                Some(focus) => element.track_focus(&focus),
                                                None => element,
                                            }
                                        });
                                        // Only a recoverable row gains the text action; other
                                        // rows keep their icon-only geometry.
                                        let actions = div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_end()
                                            .gap(ui_px(M.compact))
                                            .children(retry)
                                            .child(components::selector(actions).justify_end());
                                        let identity =
                                            RowIdentity::for_pending(entry, queue.can_edit());
                                        let content = div().flex().flex_col().child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .when(stacked_row, |row| {
                                                    row.flex_col().items_start()
                                                })
                                                .gap(ui_px(M.related))
                                                .child(
                                                    div()
                                                        .when(stacked_row, |identity| {
                                                            identity.w_full()
                                                        })
                                                        .when(!stacked_row, |identity| {
                                                            identity.flex_1()
                                                        })
                                                        .min_w_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap(ui_px(M.tight))
                                                        .children(drag.grip(
                                                            WaitingTarget::Pending(entry.id),
                                                            identity.clone(),
                                                            palette,
                                                            reorder_enabled,
                                                            stacked_row,
                                                        ))
                                                        .child(identity.render(palette, true)),
                                                )
                                                .child(
                                                    actions
                                                        .when(stacked_row, |actions| {
                                                            actions.w_full()
                                                        })
                                                        .when(!stacked_row, |actions| {
                                                            actions.flex_shrink_0()
                                                        }),
                                                ),
                                        );
                                        drag.wrap(
                                            key,
                                            viewport.measure(key, content, false),
                                            palette,
                                            index,
                                            count > 0,
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            } else if section == Section::Finished {
                                cancelled_entries
                                    .iter()
                                    .enumerate()
                                    .map(|(index, entry)| {
                                        let key = WaitingTarget::Pending(entry.id);
                                        if let Some(height) = viewport.offscreen(key, window)
                                            && let Some(slot) = viewport.placeholder(
                                                key,
                                                height,
                                                Vec::new(),
                                                window,
                                            )
                                        {
                                            return slot;
                                        }
                                        let content = div().flex().flex_col().child(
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
                                                        .gap(ui_px(density_metrics().detail_gap))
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
                                                            group.w(finished_width).flex_shrink_0()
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
                                        );
                                        with_row_separator(
                                            viewport.measure(key, content, false),
                                            palette,
                                            index > 0 || count > 0,
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            } else {
                                Vec::new()
                            })
                    }),
            )
    }
    // The section's existing gap owns all inter-row spacing. Paint the rule
    // halfway through it, outside the row's measured bounds, so every drag
    // slot measures only its content (including the first row).
    pub(super) fn with_row_separator(row: Div, palette: Palette, visible: bool) -> Div {
        row.relative().when(visible, |row| {
            row.child(
                components::separator(palette)
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(-ui_px((density_metrics().queue_gap + M.rule) / 2.)),
            )
        })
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
            let description = if !controls.allows(action) {
                format!("{} Destination: {output}", action.unavailable())
            } else if action == WaitingAction::Edit {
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
        let checking = matches!(state, ActionState::Busy);
        let mut button = Button::new(
            (action.label(), job.id().get()),
            if checking && action == FinishedAction::Retry {
                "Checking"
            } else if action == FinishedAction::Open {
                "Open"
            } else {
                action.label()
            },
            Tone::Standard,
        );
        if action == FinishedAction::Retry {
            button.alternate_labels = &["Checking", "Retry"];
        }
        button.state = match state {
            ActionState::Busy if action == FinishedAction::Retry => ActionState::Disabled,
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
        if checking {
            element = element.aria_description("Unavailable while checking");
        }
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
                    .max_h(ui_px(crate::layout::DIAGNOSTIC_MAX_HEIGHT))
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
        window: &Window,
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
        if let Some(fraction) = feedback.fraction() {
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
                                    .w(components::text_width(
                                        window.text_system(),
                                        TextRole::Status,
                                        "99%",
                                    ))
                                    .flex_shrink_0()
                                    .text_right()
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
        identity: &RowIdentity,
        grip: Option<Stateful<Div>>,
    ) -> Stateful<Div> {
        let source_name = &identity.name;
        let operation = job.operation().display_name();
        let state = status(job, cancelling);
        let output_path = destination(job).to_string_lossy();
        let requested = matches!(
            job.state(),
            QueueJobState::Failed(_) | QueueJobState::Cancelled
        );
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
            .py(identity.padding())
            .min_h(
                px(TextRole::Body.resolve().line_height
                    + TextRole::Secondary.resolve().line_height)
                    + ui_px(density_metrics().detail_gap),
            )
            .when(stacked, |row| row.flex_col().items_start())
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(ui_px(M.tight))
                    .when(stacked, |identity| identity.w_full())
                    .when(!stacked, |identity| identity.flex_1())
                    .children(grip)
                    .child(identity.render(palette, true)),
            )
            .child(
                actions
                    .when(stacked, |actions| actions.w_full())
                    .when(!stacked, |actions| actions.flex_shrink_0().items_center()),
            )
    }
}
#[cfg(windows)]
pub(crate) use view::{BodyState, HeaderState, body, header};

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ::media::{
        media::{
            container::MediaContainer,
            intake::SourceIdentity,
            model::{MediaFile, MediaStream, StreamKind},
        },
        remux::model::RemuxRequest,
    };
    use app_core::queue::{QueuedOperation, WaitingJobMove};

    pub(crate) fn enqueue(queue: &mut MediaQueue, directory: &Path, name: &str) -> JobId {
        let path = directory.join("source.mkv");
        if !path.exists() {
            std::fs::write(&path, b"source").unwrap();
        }
        let identity = SourceIdentity::read(&path).unwrap();
        let media = MediaFile {
            path: path.clone(),
            duration: None,
            streams: vec![MediaStream {
                stream_index: 0,
                kind: StreamKind::Video,
                codec: Some("h264".into()),
            }],
            video_streams: vec![],
            audio_streams: vec![],
        };
        queue
            .enqueue(
                &identity,
                &media,
                QueuedOperation::Remux(RemuxRequest {
                    input: path,
                    output: directory.join(name),
                    container: MediaContainer::Matroska,
                }),
            )
            .unwrap()
    }

    fn inspecting_queue(count: usize) -> Application {
        use app_core::app::dialogs::{
            DialogOutcome, DialogTarget, FileDialogCompletion, InputDialogOrigin,
        };
        let mut app = Application::default();
        // Base discovery remains pending until the foreground polls it. No probe is launched.
        assert!(app.start_discovery(|| {}));
        assert!(app.enter_queue());
        let origin = InputDialogOrigin::capture(&app);
        let paths = (0..count)
            .map(|index| std::env::temp_dir().join(format!("apollo-projection-source-{index}.mkv")))
            .collect();
        app.settle_native_dialog(
            origin,
            FileDialogCompletion {
                target: DialogTarget::SourceInput,
                outcome: DialogOutcome::SelectedMany(paths),
            },
            || {},
        );
        app
    }

    #[test]
    fn projection_reuses_unchanged_rows_and_updates_order_and_membership() {
        use app_core::app::queue::QueueRemoval;
        let mut app = inspecting_queue(3);
        let mut projection = QueueProjection::default();
        assert_eq!(projection.refresh(app.queue(), None), Some(true));
        let ids: Vec<_> = projection.pending.iter().map(|row| row.id).collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(projection.refresh(app.queue(), None), None);
        assert_eq!(
            projection.waiting_groups[1],
            ids.iter()
                .copied()
                .map(WaitingTarget::Pending)
                .collect::<Vec<_>>()
        );
        assert!(app.move_pending_entry(ids[2], true));
        assert_eq!(projection.refresh(app.queue(), None), Some(true));
        assert_eq!(
            projection.waiting_groups[1],
            [ids[0], ids[2], ids[1]].map(WaitingTarget::Pending)
        );
        assert!(app.confirm_queue_removal(QueueRemoval::One(WaitingTarget::Pending(ids[2]))));
        assert_eq!(projection.refresh(app.queue(), None), Some(true));
        assert_eq!(
            projection.waiting_groups[1],
            [ids[0], ids[1]].map(WaitingTarget::Pending)
        );
        assert_eq!(projection.refresh(app.queue(), None), None);
        assert_eq!(projection.waiting_jobs(app.queue().scheduler()).count(), 0);
        assert_eq!(projection.finished_jobs(app.queue().scheduler()).count(), 0);
        assert!(!projection.has_finished());
        assert_eq!(
            Controls::for_projection(&app, &projection),
            Controls::for_app(&app)
        );
        let targets = app.queue().cancellation_targets();
        assert!(app.confirm_queue_action(targets));
        assert_eq!(projection.refresh(app.queue(), None), Some(true));
        assert!(projection.pending.is_empty());
        assert_eq!(projection.cancelled.len(), 2);
        assert!(projection.has_finished());
    }

    #[test]
    fn waiting_controls_follow_order_and_restore_focus_after_removal() {
        use WaitingAction as Action;
        let directory = tempfile::tempdir().unwrap();
        let mut queue = MediaQueue::new();
        let terminal = enqueue(&mut queue, directory.path(), "terminal.mkv");
        assert!(queue.cancel_queue());
        let first = enqueue(&mut queue, directory.path(), "first.mkv");
        let second = enqueue(&mut queue, directory.path(), "second.mkv");
        let third = enqueue(&mut queue, directory.path(), "third.mkv");
        assert!(WaitingControls::for_job(&queue, terminal).is_none());
        assert_eq!(
            Action::ALL.map(|a| WaitingControls::for_job(&queue, first).unwrap().allows(a)),
            [false, true, true, true, true]
        );
        assert_eq!(
            Action::ALL.map(|a| WaitingControls::for_job(&queue, third).unwrap().allows(a)),
            [true, false, true, true, true]
        );
        assert!(queue.move_waiting(third, WaitingJobMove::Earlier).unwrap());
        assert_eq!(
            waiting_focus_after(&queue, third, 2, Action::Earlier),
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
        assert!(queue.remove_waiting(third));
        assert_eq!(
            waiting_focus_after(&queue, third, 0, Action::Remove),
            Some((second, Action::Remove))
        );
        assert_eq!(
            Action::ALL.map(|a| WaitingControls::for_job(&queue, second).unwrap().allows(a)),
            [false, false, true, true, true]
        );
    }

    #[test]
    fn removing_last_waiting_row_restores_previous_row_or_back() {
        let directory = tempfile::tempdir().unwrap();
        let mut queue = MediaQueue::new();
        let first = enqueue(&mut queue, directory.path(), "first.mkv");
        let last = enqueue(&mut queue, directory.path(), "last.mkv");
        assert!(queue.remove_waiting(last));
        assert_eq!(
            waiting_focus_after(&queue, last, 1, WaitingAction::Remove),
            Some((first, WaitingAction::Remove))
        );
        assert!(queue.remove_waiting(first));
        assert_eq!(
            waiting_focus_after(&queue, first, 0, WaitingAction::Remove),
            None
        );
    }

    #[test]
    fn scheduler_controls_project_running_stopping_and_cancelling_facts() {
        let directory = tempfile::tempdir().unwrap();
        let mut queue = MediaQueue::new();
        let first = enqueue(&mut queue, directory.path(), "first.mkv");
        let second = enqueue(&mut queue, directory.path(), "second.mkv");
        let controls = Controls::new(&queue, 0, None);
        assert_eq!(controls.status, SchedulerStatus::Idle);
        assert!(controls.allows(QueueAction::Start, None));
        let running = Controls::project(
            QueueRunState::Running,
            Some(first),
            false,
            false,
            2,
            0,
            None,
        );
        assert_eq!(running.status, SchedulerStatus::Running);
        assert!(running.allows(QueueAction::CancelQueue, None));
        assert!(running.allows(QueueAction::StopAfterCurrent, None));
        assert!(running.allows(QueueAction::CancelCurrent, Some(first)));
        assert!(!running.allows(QueueAction::CancelCurrent, Some(second)));
        let finishing = Controls::project(
            QueueRunState::StoppingAfterCurrent,
            Some(first),
            false,
            false,
            2,
            0,
            None,
        );
        assert_eq!(finishing.status, SchedulerStatus::Finishing);
        assert!(!finishing.allows(QueueAction::Start, None));
        let cancelling =
            Controls::project(QueueRunState::Stopped, Some(first), true, false, 1, 0, None);
        assert_eq!(cancelling.status, SchedulerStatus::Cancelling);
        assert!(!cancelling.allows(QueueAction::CancelQueue, None));
        assert!(!cancelling.allows(QueueAction::CancelCurrent, Some(first)));
        assert!(!cancelling.allows(QueueAction::Start, None));
        let checking = Controls::project(QueueRunState::Running, None, false, false, 1, 0, None);
        assert_eq!(checking.status, SchedulerStatus::CheckingEncoders);
        assert_eq!(checking.primary_label, "Stop queue");
        assert!(checking.allows(QueueAction::StopAfterCurrent, None));
        assert!(job_progress(&queue, first).is_none());
    }

    #[test]
    fn start_controls_project_entire_pending_set_and_readiness() {
        let queue = MediaQueue::new();
        let single = Controls::new(&queue, 1, None);
        assert_eq!(single.primary_label, "Start processing");
        assert_eq!(single.primary, Some(QueueAction::Start));
        let multiple = Controls::new(&queue, 2, None);
        assert_eq!(multiple.primary_label, "Start queue");
        assert_eq!(multiple.primary, Some(QueueAction::Start));
        let checking = Controls::new(
            &queue,
            2,
            Some(StartBlocker {
                checking: 2,
                attention: 0,
                first_fix: None,
                reason: "Checking 2 files".into(),
            }),
        );
        assert_eq!(checking.status, SchedulerStatus::Checking);
        assert!(!checking.allows(QueueAction::Start, None));
        let blocked = Controls::new(
            &queue,
            2,
            Some(StartBlocker {
                checking: 1,
                attention: 1,
                first_fix: None,
                reason: "two.mkv: invalid output".into(),
            }),
        );
        assert_eq!(blocked.primary, None);
        assert_eq!(blocked.status, SchedulerStatus::Attention);
        assert!(blocked.explanation().contains("two.mkv"));
    }

    #[test]
    fn empty_application_disables_scheduler_actions() {
        let controls = Controls::for_app(&Application::default());
        assert_eq!(controls.primary_label, "Start queue");
        assert_eq!(controls.status, SchedulerStatus::Idle);
        assert!(!controls.allows(QueueAction::Start, None));
        assert!(!controls.allows(QueueAction::CancelQueue, None));
        assert!(!controls.allows(QueueAction::CancelCurrent, None));
    }

    #[test]
    fn active_feedback_distinguishes_processing_and_cancellation() {
        let running = QueueJobState::Running {
            output: std::path::PathBuf::new(),
        };
        let starting = QueueJobState::Starting {
            output: std::path::PathBuf::new(),
        };
        let preparing = QueueJobState::Preparing;
        assert_eq!(Section::of_state(&preparing), Section::Processing);
        assert_eq!(status_for(&preparing, false), "Preparing");
        assert_eq!(
            ActiveFeedback::new(None, false, &preparing).busy_label(),
            Some("Preparing")
        );
        assert_eq!(
            ActiveFeedback::new(None, false, &running).busy_label(),
            Some("Processing")
        );
        assert_eq!(
            ActiveFeedback::new(Some(0.5), false, &starting).busy_label(),
            Some("Starting")
        );
        let determinate = ActiveFeedback::new(Some(0.5), false, &running);
        assert_eq!(determinate, ActiveFeedback::Determinate(0.5));
        assert_eq!(determinate.busy_label(), None);
        assert_eq!(
            ActiveFeedback::new(Some(1.), false, &running),
            ActiveFeedback::Determinate(0.99)
        );
        let finalizing = QueueJobState::Finalizing {
            output: std::path::PathBuf::from("result.mkv"),
        };
        assert_eq!(status_for(&finalizing, false), "Finalizing");
        for (reported, displayed) in [
            (None, None),
            (Some(0.5), Some(0.5)),
            (Some(1.0), Some(0.99)),
        ] {
            let feedback = ActiveFeedback::new(reported, false, &finalizing);
            assert_eq!(feedback.busy_label(), Some("Finalizing output"));
            assert_eq!(feedback.fraction(), displayed);
        }
        for state in [&preparing, &starting, &running, &finalizing] {
            assert_eq!(
                ActiveFeedback::new(Some(1.), true, state).busy_label(),
                Some("Cancelling job")
            );
        }
    }

    #[test]
    fn progress_never_claims_completion_before_settlement() {
        for fraction in [None, Some(f32::NAN), Some(-0.1), Some(f32::INFINITY)] {
            assert_eq!(unsettled_fraction(fraction), None);
        }
        assert_eq!(unsettled_fraction(Some(0.)), Some(0.));
        for fraction in [0.999, 1., 1.1] {
            assert_eq!(unsettled_fraction(Some(fraction)), Some(0.99));
        }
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
        let failure = QueueJobFailure::Execution(MediaExecutionFailure::Process {
            reason: MediaProcessFailure::Exit(Some(1)),
            diagnostic,
        });
        let error = failure_error_for(&failure, &output);
        let retained = error.diagnostic().unwrap();
        assert!(retained.len() <= DEFAULT_DIAGNOSTIC_STDERR_LIMIT_BYTES);
        let details = error_details(&error);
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
        // The grouping and row projection consume immutable scheduler state.
        let states = [
            QueueJobState::Completed {
                output: actual.clone(),
            },
            QueueJobState::Waiting,
            QueueJobState::Running {
                output: actual.clone(),
            },
            QueueJobState::Waiting,
            QueueJobState::Failed(QueueJobFailure::SourceChanged),
            QueueJobState::Cancelled,
        ];
        let ids = [1, 4, 2, 3, 5, 6];
        let group = |section| {
            states
                .iter()
                .zip(ids)
                .filter_map(|(state, id)| (Section::of_state(state) == section).then_some(id))
                .collect::<Vec<_>>()
        };
        assert_eq!(group(Section::Processing), [2]);
        assert_eq!(group(Section::Waiting), [4, 3]);
        assert_eq!(group(Section::Finished), [1, 5, 6]);
        let allowed = |state| {
            FinishedAction::ALL
                .into_iter()
                .filter(|a| a.allows_state(state))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            allowed(&states[0]),
            [FinishedAction::Open, FinishedAction::Reveal]
        );
        assert_eq!(
            allowed(&states[4]),
            [
                FinishedAction::Retry,
                FinishedAction::Details,
                FinishedAction::CopyDetails
            ]
        );
        assert_eq!(allowed(&states[5]), [FinishedAction::Retry]);
        assert!(allowed(&states[1]).is_empty());
        assert!(allowed(&states[2]).is_empty());
        assert_eq!(destination_for(&states[0], &requested), actual);
        assert_eq!(destination_for(&states[2], &requested), actual);
        assert_eq!(destination_for(&states[1], &requested), requested);
        assert_eq!(status_for(&states[2], true), "Cancelling");
        assert_eq!(status_for(&states[2], false), "Processing");
        assert_eq!(status_for(&states[0], true), "Completed");
        assert_eq!(status_for(&states[4], false), "Failed");
        assert_eq!(status_for(&states[5], false), "Cancelled");
        let mut queue = MediaQueue::new();
        let first = enqueue(&mut queue, dir.path(), "first.mkv");
        assert!(queue.cancel_queue());
        let second = enqueue(&mut queue, dir.path(), "second.mkv");
        assert_eq!(
            JobSections::new(queue.jobs())
                .jobs(Section::Finished, queue.jobs())
                .map(QueuedJob::id)
                .collect::<Vec<_>>(),
            [first]
        );
        assert_eq!(
            JobSections::new(queue.jobs())
                .jobs(Section::Waiting, queue.jobs())
                .map(QueuedJob::id)
                .collect::<Vec<_>>(),
            [second]
        );
        assert_eq!(
            summary(&JobSections::new(queue.jobs()), 1, 2),
            "0 processing · 2 waiting · 3 finished"
        );
        assert_eq!(
            summary(&JobSections::default(), 0, 0),
            "0 processing · 0 waiting · 0 finished"
        );
        assert_eq!(Section::Waiting.title(), "Waiting");
        assert_eq!(destination(&queue.jobs()[1]), dir.path().join("second.mkv"));
        assert_eq!(status(&queue.jobs()[0], false), "Cancelled");
        assert!(FinishedAction::Retry.allows(&queue.jobs()[0]));
        assert!(failure_details(&queue.jobs()[0]).is_none());
        assert_eq!(file_name(&source), "a long source filename with spaces.mkv");
    }
}

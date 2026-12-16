//! Application integration with the existing queue scheduler.

pub mod entries;
use super::{Application, Operation, editor::OperationEditorState};
use ::media::media::batch::{
    BatchInspectionResult, InspectionCache, InspectionOutcome, InspectionPool,
    MAX_BATCH_INSPECTIONS,
};

#[cfg(test)]
use crate::queue::QueuedOperation;
use crate::queue::{
    JobId, MediaQueue, QueueJobState, QueueMutationError, QueueRunState, QueuedJob, WaitingJobMove,
};
#[cfg(test)]
use ::media::media::{intake::SourceIdentity, model::MediaFile};
use ::media::media::{process::MediaProcessWake, tools::MediaTools};
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaitingTarget {
    Pending(entries::QueueEntryId),
    Admitted(JobId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixOrigin {
    Queue,
    Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartBlocker {
    pub reason: String,
    pub first_fix: Option<WaitingTarget>,
    pub checking: usize,
    pub attention: usize,
}

impl StartBlocker {
    pub fn message(&self) -> String {
        match (self.attention, self.checking) {
            (0, _) => self.reason.clone(),
            (1, 0) => format!("1 needs attention \u{b7} {}", self.reason),
            (n, 0) => format!("{n} need attention \u{b7} {}", self.reason),
            (n, checking) => {
                let verb = if n == 1 { "needs" } else { "need" };
                format!(
                    "{n} {verb} attention \u{b7} {checking} checking \u{b7} {}",
                    self.reason
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueRemoval {
    One(WaitingTarget),
    All(Vec<WaitingTarget>),
}

/// Stable destructive targets, captured before opening a confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueConfirmation {
    CancelJob(JobId),
    CancelQueue {
        jobs: Vec<JobId>,
        pending: Vec<entries::QueueEntryId>,
    },
    ClearFinished {
        jobs: Vec<JobId>,
        pending: Vec<entries::QueueEntryId>,
    },
}

impl QueueWorkflow {
    pub(crate) fn waiting_targets(&self) -> impl Iterator<Item = WaitingTarget> + '_ {
        self.entries
            .pending_ids()
            .map(WaitingTarget::Pending)
            .chain(
                self.scheduler
                    .waiting_jobs()
                    .map(|job| WaitingTarget::Admitted(job.id())),
            )
    }

    pub fn can_remove(&self, target: WaitingTarget) -> bool {
        match target {
            WaitingTarget::Pending(id) => self.entries.pending_ids().any(|pending| pending == id),
            WaitingTarget::Admitted(id) => self.scheduler.waiting_jobs().any(|job| job.id() == id),
        }
    }

    pub fn waiting_name(&self, target: WaitingTarget) -> Option<String> {
        let (path, operation) = match target {
            WaitingTarget::Pending(id) => {
                (self.entries.path(id)?, self.entries.operation(id)?.label())
            }
            WaitingTarget::Admitted(id) => {
                let job = self.scheduler.waiting_jobs().find(|job| job.id() == id)?;
                (job.media().path.as_path(), job.operation().display_name())
            }
        };
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        Some(format!("{name} ({operation})"))
    }

    pub fn can_remove_all(&self) -> bool {
        self.scheduler.can_edit() && self.waiting_targets().next().is_some()
    }

    pub fn removal_all(&self) -> Option<QueueRemoval> {
        self.can_remove_all()
            .then(|| QueueRemoval::All(self.waiting_targets().collect()))
    }

    pub(crate) fn confirm_removal(&mut self, removal: QueueRemoval) -> bool {
        let targets = match removal {
            QueueRemoval::One(target) => vec![target],
            QueueRemoval::All(targets) if self.scheduler.can_edit() => targets,
            QueueRemoval::All(_) => return false,
        };
        let mut changed = false;
        for target in targets {
            changed |= match target {
                WaitingTarget::Pending(id) => {
                    let removed = self.entries.remove_pending(id);
                    if removed && let Some(session) = &mut self.inspection {
                        session.retire_entry(id);
                    }
                    removed
                }
                WaitingTarget::Admitted(id) => self.scheduler.remove_waiting(id),
            };
        }
        self.entries.reconcile_scheduler(&self.scheduler);
        changed
    }

    pub(crate) fn move_pending(&mut self, id: entries::QueueEntryId, earlier: bool) -> bool {
        self.entries.move_pending(id, earlier)
    }

    /// The foreground owner performs withdrawal and draft publication in one action.
    fn withdraw_waiting(
        &mut self,
        id: JobId,
        session_id: u64,
    ) -> Result<entries::QueueEntryId, String> {
        let job = self
            .scheduler
            .waiting_jobs()
            .find(|job| job.id() == id)
            .ok_or("This job is no longer waiting.")?;
        if self.entries.entry_for_job(id).is_some() {
            return self
                .entries
                .withdraw_waiting(&mut self.scheduler, id)
                .ok_or_else(|| "This job is no longer waiting.".into());
        }
        // Batch and retry requests may not have a pre-admission entry. Reconstruct
        // their draft before removing the scheduler record, so allocation failure
        // cannot discard an admitted job.
        let identity = job.source_identity().clone();
        let mut editor = OperationEditorState::new(
            session_id,
            Some(identity.clone()),
            job.media().clone(),
            Operation::from(job.operation()),
        );
        editor.hydrate(job.operation());
        let entry = self.entries.insert_ready(identity, editor)?;
        if !self.scheduler.remove_waiting(id) {
            self.entries.remove_pending(entry);
            return Err("This job is no longer waiting.".into());
        }
        Ok(entry)
    }

    pub(crate) fn duplicate_waiting(
        &mut self,
        target: WaitingTarget,
        session_id: u64,
    ) -> Result<entries::QueueEntryId, String> {
        if !self.can_remove(target) {
            return Err("This job is no longer waiting.".into());
        }
        match target {
            WaitingTarget::Pending(id) => self.entries.duplicate(id, session_id),
            WaitingTarget::Admitted(id) => {
                let job = self
                    .scheduler
                    .waiting_jobs()
                    .find(|job| job.id() == id)
                    .ok_or("This job is no longer waiting.")?;
                let identity = job.source_identity().clone();
                let operation = job.operation().clone();
                if let Some(entry) = self.entries.entry_for_job(id) {
                    let copy = self.entries.duplicate(entry, session_id)?;
                    if let Some(editor) = self.entries.editor_mut(copy) {
                        editor.active_operation = Operation::from(&operation);
                        editor.hydrate(&operation);
                    }
                    Ok(copy)
                } else {
                    let mut editor = OperationEditorState::new(
                        session_id,
                        Some(identity.clone()),
                        job.media().clone(),
                        Operation::from(&operation),
                    );
                    editor.hydrate(&operation);
                    self.entries.insert_ready(identity, editor)
                }
            }
        }
    }
}

impl Application {
    pub fn queue(&self) -> &QueueWorkflow {
        &self.queue
    }

    pub fn move_pending_entry(&mut self, id: entries::QueueEntryId, earlier: bool) -> bool {
        !self.is_closing() && self.queue_origin().is_some() && self.queue.move_pending(id, earlier)
    }

    pub fn confirm_queue_removal(&mut self, removal: QueueRemoval) -> bool {
        !self.is_closing() && self.queue_origin().is_some() && self.queue.confirm_removal(removal)
    }

    pub fn fix_origin(&self) -> Option<FixOrigin> {
        self.source_entry_return?;
        self.source_entry_stack.last()?.fix_origin
    }

    /// Recheck the displayed target before withdrawing a waiting job or changing routes.
    pub fn open_start_fix(&mut self, target: WaitingTarget) -> bool {
        if self.start_status().and_then(|status| status.first_fix) != Some(target) {
            return false;
        }
        let origin = if self.queue_origin().is_some() {
            FixOrigin::Queue
        } else if self.active_operation().is_some() && self.enter_queue() {
            FixOrigin::Source
        } else {
            return false;
        };
        let opened = match target {
            WaitingTarget::Pending(id) => {
                self.queue.entries.error(id).is_none() && self.open_queue_entry(id)
            }
            WaitingTarget::Admitted(id) => self.open_waiting_job(id),
        };
        if opened && let Some(selection) = self.source_entry_stack.last_mut() {
            selection.fix_origin = Some(origin);
        }
        opened
    }

    pub fn open_waiting_job(&mut self, id: JobId) -> bool {
        if self.is_closing() || self.queue_origin().is_none() {
            return false;
        }
        let session = self.session_ids.allocate();
        match self.queue.withdraw_waiting(id, session) {
            Ok(entry) => self.open_queue_entry(entry),
            Err(error) => {
                self.queue_action_error = Some(error);
                false
            }
        }
    }

    /// Same eligibility for the source workspace and the waiting row.
    pub fn can_retry_inspection(&self, id: entries::QueueEntryId) -> bool {
        !self.is_closing()
            && (self.queue_origin().is_some()
                || (self.source_entry == Some(id)
                    && matches!(
                        self.navigation(),
                        super::NavigationState::SourceWorkspace { .. }
                    )))
            && self.queue.entries.can_retry_inspection(id)
    }

    /// Retry inspection in place. Missing tools leave the attempt waiting for
    /// discovery; the queue is never started and admitted requests are untouched.
    pub fn retry_inspection(
        &mut self,
        id: entries::QueueEntryId,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> bool {
        if !self.can_retry_inspection(id) {
            return false;
        }
        let tools = self.discovery.ready().cloned();
        if !self.queue.retry_inspection(id, tools, wake) {
            return false;
        }
        self.queue_action_error = None;
        let selected = self.inspection_priority();
        self.queue.poll_inspection(self.discovery.ready(), selected);
        self.reconcile_source_merges();
        true
    }

    pub fn duplicate_waiting(&mut self, target: WaitingTarget) -> bool {
        if self.is_closing() || self.queue_origin().is_none() {
            return false;
        }
        let session = self.session_ids.allocate();
        match self.queue.duplicate_waiting(target, session) {
            Ok(_) => {
                self.queue_action_error = None;
                true
            }
            Err(error) => {
                self.queue_action_error = Some(error);
                false
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QueueAction {
    AddFiles,
    Start,
    CancelCurrent,
    CancelAdmission,
    StopAfterCurrent,
    CancelQueue,
    MoveEarlier(JobId),
    MoveLater(JobId),
    Remove(JobId),
    Retry(JobId),
    OpenOutput(JobId),
    ShowInFolder(JobId),
    ClearFinished,
    Back,
    #[default]
    None,
}

/// A request for the recorded, successfully published output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputAction {
    Open,
    Reveal,
}

#[derive(PartialEq, Eq)]
pub struct RetryCheck {
    id: JobId,
    entries: u64,
    snapshot: crate::queue::execution::RetrySnapshot,
}

pub struct CheckedRetry {
    check: Box<RetryCheck>,
    result: Result<(), QueueMutationError>,
}

impl RetryCheck {
    /// Filesystem work only. The foreground must settle both success and failure.
    pub fn validate(self: Box<Self>) -> CheckedRetry {
        let result = self.snapshot.validate();
        CheckedRetry {
            check: self,
            result,
        }
    }
}

/// Native and presentation work stays in the adapter.
pub enum QueueEffect {
    Handled(bool),
    AddFiles,
    Output(OutputAction, PathBuf),
    CheckRetry(Box<RetryCheck>),
    Returned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QueueExecutionEvent {
    job_id: JobId,
}

/// Opaque key for derived queue rows. Progress and preview pixels are not inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueProjectionRevision {
    scheduler: u64,
    entries: u64,
    readiness: u64,
    capabilities: Option<Option<::media::media::tools::VideoEncoderCapabilities>>,
    waiting_for_tools: bool,
}

impl QueueProjectionRevision {
    pub fn scheduler_revision(&self) -> u64 {
        self.scheduler
    }
}

struct ReadinessProjection {
    revision: QueueProjectionRevision,
    readiness: Vec<(entries::QueueEntryId, entries::EntryReadiness)>,
    blocker: Option<StartBlocker>,
}

pub struct QueueWorkflow {
    scheduler: MediaQueue,
    pub(crate) entries: entries::QueueEntries,
    sender: mpsc::Sender<QueueExecutionEvent>,
    receiver: mpsc::Receiver<QueueExecutionEvent>,
    inspection: Option<QueueInspectionSession>,
    inspection_cache: InspectionCache,
    admission: entries::admission::AdmissionWorker,
    readiness_projection: RefCell<Option<ReadinessProjection>>,
}

struct ActiveInspection {
    id: entries::QueueEntryId,
    attempt: u64,
    cancellation: Arc<AtomicBool>,
}

struct QueueInspectionSession {
    pool: Option<InspectionPool>,
    active: [Option<ActiveInspection>; MAX_BATCH_INSPECTIONS],
    pending: VecDeque<(PathBuf, entries::QueueEntryId)>,
    tools: Option<MediaTools>,
    wake: Arc<dyn Fn() + Send + Sync>,
    // At most one priority bypass between FIFO dispatches, even if selection
    // changes repeatedly while a long inspection occupies the other slot.
    owe_fifo: bool,
}

impl QueueInspectionSession {
    fn new(tools: Option<MediaTools>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            pool: None,
            active: Default::default(),
            pending: VecDeque::new(),
            tools,
            wake,
            owe_fifo: false,
        }
    }

    fn retire_entry(&mut self, id: entries::QueueEntryId) {
        self.pending.retain(|(_, pending)| *pending != id);
        for active in self
            .active
            .iter()
            .flatten()
            .filter(|active| active.id == id)
        {
            active.cancellation.store(true, Ordering::Release);
        }
    }

    fn cancel(&mut self) {
        self.pending.clear();
        for active in self.active.iter().flatten() {
            active.cancellation.store(true, Ordering::Release);
        }
        if let Some(pool) = &mut self.pool {
            pool.finish();
        }
    }

    fn start_next(
        &mut self,
        entries: &mut entries::QueueEntries,
        selected: Option<entries::QueueEntryId>,
        cache: &InspectionCache,
    ) -> bool {
        let Some(tools) = &self.tools else {
            return false;
        };
        if self.pending.is_empty() {
            return false;
        }
        if self.pool.is_none() {
            let wake = self.wake.clone();
            match InspectionPool::spawn(tools.clone(), cache.clone(), move || wake()) {
                Ok(pool) => self.pool = Some(pool),
                Err(error) => return self.fail_pending(entries, &error.to_string()),
            }
        }
        let pool = self.pool.as_ref().expect("inspection pool initialized");
        if pool.is_finishing() {
            return false;
        }
        let mut changed = false;
        for (index, slot) in self.active.iter_mut().enumerate() {
            if slot.is_some() {
                continue;
            }
            while !self.pending.is_empty() {
                let priority = if self.owe_fifo {
                    0
                } else {
                    selected
                        .and_then(|id| self.pending.iter().position(|(_, pending)| *pending == id))
                        .unwrap_or(0)
                };
                let (path, id) = self.pending.remove(priority).expect("pending entry exists");
                let Some(attempt) = entries.inspection_attempt(id) else {
                    continue;
                };
                self.owe_fifo = priority != 0;
                // A re-inspected draft keeps its own editor; never merge it into another.
                let candidates = if entries.is_reinspecting(id) {
                    Vec::new()
                } else {
                    entries.reusable_candidates()
                };
                match pool.submit(index, path, candidates, entries.output_seed(id)) {
                    Ok(cancellation) => {
                        *slot = Some(ActiveInspection {
                            id,
                            attempt,
                            cancellation,
                        });
                        break;
                    }
                    Err(error) => {
                        changed |= entries.settle(
                            id,
                            Err(format!("Media inspection worker could not start: {error}")),
                        );
                    }
                }
            }
        }
        changed
    }

    fn fail_pending(&mut self, entries: &mut entries::QueueEntries, reason: &str) -> bool {
        let mut changed = false;
        for (_, id) in self.pending.drain(..) {
            changed |= entries.settle(
                id,
                Err(format!("Media inspection worker could not start: {reason}")),
            );
        }
        changed
    }

    fn poll(
        &mut self,
        entries: &mut entries::QueueEntries,
        selected: Option<entries::QueueEntryId>,
        cache: &InspectionCache,
    ) -> bool {
        let mut changed = false;
        if let Some(pool) = &mut self.pool {
            for BatchInspectionResult {
                index,
                result,
                output_directory,
                checked_candidates,
            } in pool.poll()
            {
                if let Some(active) = self.active[index].take()
                    && !active.cancellation.load(Ordering::Acquire)
                    // A result belongs only to the attempt that dispatched it.
                    && entries.inspection_attempt(active.id) == Some(active.attempt)
                {
                    match result {
                        Ok(InspectionOutcome::Reused {
                            entry,
                            source_identity,
                        }) => {
                            if entries.merge_inspection(
                                active.id,
                                entry,
                                &source_identity,
                                output_directory,
                            ) {
                                changed = true;
                            } else if let Some(path) = entries.path(active.id) {
                                // The retained draft was removed or admitted while the worker checked it.
                                self.pending.push_front((path.to_path_buf(), active.id));
                            }
                        }
                        Ok(InspectionOutcome::Inspected {
                            inspected,
                            probe_identity,
                        }) => {
                            if entries.has_new_reuse_candidate(
                                &inspected.source_identity,
                                &checked_candidates,
                                probe_identity.as_ref(),
                            ) && entries.is_inspecting(active.id)
                                && let Some(path) = entries.path(active.id)
                            {
                                // A sibling established an alias after dispatch. Recheck its path;
                                // the shared cache avoids launching another probe.
                                self.pending.push_front((path.to_path_buf(), active.id));
                            } else {
                                changed |= entries.settle_with_output(
                                    active.id,
                                    Ok(*inspected),
                                    output_directory,
                                    probe_identity,
                                );
                            }
                        }
                        Err(error) => changed |= entries.settle(active.id, Err(error)),
                    }
                }
            }
            if pool.is_complete() {
                let unexpected = !pool.is_finishing();
                self.pool = None;
                for active in self.active.iter_mut().filter_map(Option::take) {
                    if !active.cancellation.load(Ordering::Acquire)
                        && entries.inspection_attempt(active.id) == Some(active.attempt)
                    {
                        changed |= entries.settle(
                            active.id,
                            Err("Media inspection worker stopped unexpectedly.".into()),
                        );
                    }
                }
                if unexpected {
                    changed |= self.fail_pending(entries, "worker stopped unexpectedly");
                }
            }
        }
        changed |= self.start_next(entries, selected, cache);
        if self.pending.is_empty()
            && self.active.iter().all(Option::is_none)
            && let Some(pool) = &mut self.pool
        {
            pool.finish();
        }
        changed
    }
}

impl Drop for QueueInspectionSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) struct QueueImportSeed {
    pub(crate) session_ids: Vec<u64>,
    pub operation: Operation,
    pub(crate) defaults: crate::settings::operations::OperationDefaults,
    pub(crate) output_directory: Option<PathBuf>,
}

impl Default for QueueWorkflow {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            scheduler: MediaQueue::new(),
            entries: entries::QueueEntries::default(),
            sender,
            receiver,
            inspection: None,
            inspection_cache: InspectionCache::default(),
            admission: Default::default(),
            readiness_projection: Default::default(),
        }
    }
}

impl QueueWorkflow {
    pub fn cancellation_targets(&self) -> QueueConfirmation {
        QueueConfirmation::CancelQueue {
            jobs: self
                .scheduler
                .jobs()
                .iter()
                .filter(|job| job.state().is_pending())
                .map(QueuedJob::id)
                .collect(),
            pending: self.entries.pending_ids().collect(),
        }
    }

    pub fn finished_targets(&self) -> QueueConfirmation {
        QueueConfirmation::ClearFinished {
            jobs: self
                .scheduler
                .jobs()
                .iter()
                .filter(|job| job.state().is_terminal())
                .map(QueuedJob::id)
                .collect(),
            pending: self.entries.cancelled_ids().collect(),
        }
    }

    fn confirm_destructive(&mut self, targets: QueueConfirmation) -> bool {
        let changed = match targets {
            QueueConfirmation::CancelJob(id) => self.scheduler.cancel_job(id),
            QueueConfirmation::CancelQueue { jobs, pending } => {
                if self
                    .scheduler
                    .active_job()
                    .is_some_and(|id| !jobs.contains(&id))
                {
                    return false;
                }
                let mut changed = self.admission.retire();
                changed |= self.scheduler.cancel_jobs(&jobs);
                for id in pending {
                    if self.entries.cancel_pending(id) {
                        changed = true;
                        if let Some(session) = &mut self.inspection {
                            session.retire_entry(id);
                        }
                    }
                }
                changed
            }
            QueueConfirmation::ClearFinished { jobs, pending } => {
                self.scheduler.clear_finished_jobs(&jobs) + self.entries.clear_cancelled(&pending)
                    > 0
            }
        };
        self.entries.reconcile_scheduler(&self.scheduler);
        changed
    }

    pub fn cancelled_entry_rows(&self) -> Vec<entries::PendingEntryRow> {
        self.entries
            .cancelled_ids()
            .filter_map(|id| {
                let path = self.entries.path(id)?;
                Some(entries::PendingEntryRow {
                    id,
                    name: path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                    operation: self.entries.operation(id)?,
                    status: "Cancelled".into(),
                    editable: false,
                    duplicable: false,
                    retry_inspection: false,
                })
            })
            .collect()
    }

    pub fn scheduler(&self) -> &MediaQueue {
        &self.scheduler
    }

    #[cfg(test)]
    pub(crate) fn scheduler_mut(&mut self) -> &mut MediaQueue {
        &mut self.scheduler
    }

    pub fn pending_entry_ids(&self) -> impl Iterator<Item = entries::QueueEntryId> + '_ {
        self.entries.pending_ids()
    }

    pub fn pending_entry_count(&self) -> usize {
        self.entries.pending_count()
    }

    pub fn projection_revision(
        &self,
        capabilities: Option<::media::upscale::draft::UpscaleEncoderCapabilities<'_>>,
    ) -> QueueProjectionRevision {
        use ::media::upscale::draft::UpscaleEncoderCapabilities;
        QueueProjectionRevision {
            scheduler: self.scheduler.projection_revision(),
            entries: self.entries.admission_revision,
            readiness: self.entries.readiness_revision,
            capabilities: capabilities.map(|caps| match caps {
                UpscaleEncoderCapabilities::Checking => None,
                UpscaleEncoderCapabilities::Ready(caps) => Some(caps.clone()),
            }),
            waiting_for_tools: self
                .inspection
                .as_ref()
                .is_some_and(|session| session.tools.is_none()),
        }
    }

    pub fn pending_entry_rows(
        &self,
        capabilities: Option<::media::upscale::draft::UpscaleEncoderCapabilities<'_>>,
    ) -> Vec<entries::PendingEntryRow> {
        let projection = self.readiness_projection(capabilities);
        self.pending_rows_from_readiness(&projection.readiness)
    }

    fn pending_rows_from_readiness(
        &self,
        readiness: &[(entries::QueueEntryId, entries::EntryReadiness)],
    ) -> Vec<entries::PendingEntryRow> {
        readiness
            .iter()
            .filter_map(|(id, readiness)| {
                let path = self.entries.path(*id)?;
                let status = match readiness {
                    entries::EntryReadiness::Inspecting
                        if self
                            .inspection
                            .as_ref()
                            .is_some_and(|session| session.tools.is_none()) =>
                    {
                        "Waiting for media tools".to_owned()
                    }
                    entries::EntryReadiness::Inspecting => "Inspecting".to_owned(),
                    entries::EntryReadiness::Checking => "Checking".to_owned(),
                    entries::EntryReadiness::Ready => "Ready".to_owned(),
                    entries::EntryReadiness::NotReady(reason) => format!("Not ready · {reason}"),
                    entries::EntryReadiness::Admitted(_) | entries::EntryReadiness::Cancelled => {
                        return None;
                    }
                };
                Some(entries::PendingEntryRow {
                    id: *id,
                    name: path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                    operation: self.entries.operation(*id)?,
                    status,
                    editable: self.entries.can_edit(*id),
                    duplicable: self.entries.is_editable(*id),
                    retry_inspection: self.entries.can_retry_inspection(*id),
                })
            })
            .collect()
    }

    #[allow(
        dead_code,
        reason = "Used by the Windows-only native intake and queue UI."
    )]
    pub(crate) fn import_paths(
        &mut self,
        paths: Vec<PathBuf>,
        seed: QueueImportSeed,
        tools: Option<MediaTools>,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) -> Result<Vec<entries::QueueEntryId>, String> {
        if paths.is_empty() || paths.len() != seed.session_ids.len() {
            return Err("File inspection is already being initialized.".to_owned());
        }
        let mut accepted = Vec::new();
        let mut ids = Vec::new();
        let mut created_ids = Vec::new();
        for (path, session_id) in paths.into_iter().zip(seed.session_ids) {
            let seed = entries::EntrySeed {
                session_id,
                operation: seed.operation,
                defaults: seed.defaults,
                output_directory: seed.output_directory.clone(),
            };
            match self.entries.import_or_reuse(path.clone(), seed) {
                Ok((id, created)) => {
                    ids.push(id);
                    if created {
                        accepted.push((path, id));
                        created_ids.push(id);
                    }
                }
                Err(error) => {
                    for id in created_ids {
                        self.entries.remove_pending(id);
                    }
                    return Err(error);
                }
            }
        }
        if ids.is_empty() {
            return Err("No files could be added to the queue.".to_owned());
        }
        if accepted.is_empty() {
            return Ok(ids);
        }
        if self.inspection.is_none() {
            self.inspection = Some(QueueInspectionSession::new(tools, Arc::new(wake)));
        }
        let session = self
            .inspection
            .as_mut()
            .expect("inspection session was initialized");
        session.pending.extend(accepted);
        Ok(ids)
    }

    /// Queue a fresh attempt for the same entry through the shared inspection
    /// owner. Obsolete owners are retired first; processing is never started.
    pub(crate) fn retry_inspection(
        &mut self,
        id: entries::QueueEntryId,
        tools: Option<MediaTools>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> bool {
        let Some(path) = self.entries.begin_inspection(id) else {
            return false;
        };
        let session = self
            .inspection
            .get_or_insert_with(|| QueueInspectionSession::new(tools, Arc::new(wake)));
        session.retire_entry(id);
        session.pending.push_back((path, id));
        true
    }

    pub(crate) fn poll_inspection(
        &mut self,
        tools: Option<&MediaTools>,
        selected: Option<entries::QueueEntryId>,
    ) -> bool {
        let Some(session) = self.inspection.as_mut() else {
            return false;
        };
        if session.tools.is_none() {
            session.tools = tools.cloned();
        }
        let changed = session.poll(&mut self.entries, selected, &self.inspection_cache);
        if session.pool.is_none() && session.pending.is_empty() {
            self.inspection = None;
        }
        changed
    }

    pub(crate) fn cancel_inspection(&mut self) {
        if let Some(session) = self.inspection.as_mut() {
            session.cancel();
        }
    }

    #[allow(
        dead_code,
        reason = "Used by the Windows-only native intake and queue UI."
    )]
    pub(crate) fn is_inspecting(&self) -> bool {
        self.inspection.is_some()
    }

    pub(crate) fn entry_editor(&self, id: entries::QueueEntryId) -> Option<&OperationEditorState> {
        self.entries.editor(id)
    }

    #[cfg(test)]
    pub(crate) fn entry_editor_mut(
        &mut self,
        id: entries::QueueEntryId,
    ) -> Option<&mut OperationEditorState> {
        self.entries.editor_mut(id)
    }

    pub(crate) fn entry_editor_any_mut(
        &mut self,
        id: entries::QueueEntryId,
    ) -> Option<&mut OperationEditorState> {
        self.entries.editor_any_mut(id)
    }

    pub(crate) fn entry_path(&self, id: entries::QueueEntryId) -> Option<&Path> {
        self.entries.path(id)
    }

    pub(crate) fn entry_error(&self, id: entries::QueueEntryId) -> Option<&str> {
        self.entries.error(id)
    }

    pub(crate) fn entry_is_inspecting(&self, id: entries::QueueEntryId) -> bool {
        self.entries.is_inspecting(id)
    }

    #[cfg(test)]
    pub(crate) fn entry_is_editable(&self, id: entries::QueueEntryId) -> bool {
        self.entries.is_editable(id)
    }

    pub(crate) fn entry_exists(&self, id: entries::QueueEntryId) -> bool {
        self.entries.contains(id)
            && !self
                .entries
                .cancelled_ids()
                .any(|cancelled| cancelled == id)
    }

    #[cfg(test)]
    pub(crate) fn enqueue(
        &mut self,
        source_identity: &SourceIdentity,
        media: &MediaFile,
        operation: QueuedOperation,
    ) -> Result<JobId, crate::queue::QueueEnqueueError> {
        self.scheduler.enqueue(source_identity, media, operation)
    }

    pub(crate) fn cancel(&mut self) -> bool {
        self.confirm_destructive(self.cancellation_targets())
    }

    fn start(
        &mut self,
        tools: &MediaTools,
        capabilities_ready: bool,
        mut wake: impl FnMut() -> MediaProcessWake,
    ) -> bool {
        let sender = self.sender.clone();
        self.scheduler.start(tools, capabilities_ready, |job_id| {
            queue_execution_wake(job_id, sender.clone(), wake())
        })
    }

    #[cfg(test)]
    pub(crate) fn execution_wake_for_test(
        &self,
        id: JobId,
        wake: MediaProcessWake,
    ) -> MediaProcessWake {
        queue_execution_wake(id, self.sender.clone(), wake)
    }

    fn drain_current_events(&self, active: Option<JobId>) -> bool {
        // Drain all notifications, including retired job notifications, before advancing.
        let mut received = false;
        while let Ok(event) = self.receiver.try_recv() {
            received |= active == Some(event.job_id);
        }
        received
    }

    fn poll(
        &mut self,
        tools: Option<&MediaTools>,
        capabilities_ready: bool,
        mut wake: impl FnMut() -> MediaProcessWake,
    ) {
        let received = self.drain_current_events(self.scheduler.active_job());
        // Readiness loss stops advancement even if the active process has not notified us yet.
        let readiness_lost =
            tools.is_none() && self.scheduler.run_state() == QueueRunState::Running;
        let awaiting_launch = self.scheduler.run_state() == QueueRunState::Running
            && self.scheduler.active_job().is_none();
        if !received && !readiness_lost && !awaiting_launch {
            return;
        }
        let revision = self.scheduler.projection_revision();
        let sender = self.sender.clone();
        self.scheduler.poll(tools, capabilities_ready, |job_id| {
            queue_execution_wake(job_id, sender.clone(), wake())
        });
        if revision != self.scheduler.projection_revision() {
            self.entries.reconcile_scheduler(&self.scheduler);
        }
    }
}

fn queue_execution_wake(
    job_id: JobId,
    sender: mpsc::Sender<QueueExecutionEvent>,
    wake: MediaProcessWake,
) -> MediaProcessWake {
    MediaProcessWake::new(move |event| {
        // Make the event observable before asking the adapter to wake up.
        let _ = sender.send(QueueExecutionEvent { job_id });
        wake.notify(event);
    })
}

pub fn start_label(unfinished: usize) -> &'static str {
    if unfinished == 1 {
        "Start processing"
    } else {
        "Start queue"
    }
}

impl Application {
    /// Label the entire intended start set, not only the current workspace.
    pub fn admission_active(&self) -> bool {
        self.queue.admission.active()
    }

    pub fn admission_retired(&self) -> bool {
        self.queue.admission.retired()
    }

    pub fn start_label(&self) -> &'static str {
        if self.admission_retired() {
            "Cancelling"
        } else if self.admission_active() {
            "Checking queue"
        } else {
            start_label(self.unfinished_work_count())
        }
    }

    fn start_gate(&self) -> Result<(), &'static str> {
        if self.is_closing() {
            return Err("Starting is not available in the current view.");
        }
        if self.admission_active() {
            return Err("Queue validation is still settling.");
        }
        if !self.queue.scheduler().can_edit() {
            return Err("Wait for the current run to finish before starting again.");
        }
        // Clipboard work and execution are exclusive; playback is paused by Start.
        if self.frame_work.copy_active() {
            return Err("Copying frame.");
        }
        if self.discovery.ready().is_none() {
            return Err(
                if matches!(
                    self.discovery.state(),
                    super::discovery::MediaToolsState::Discovering
                ) {
                    "Discovering media tools."
                } else {
                    "Media tools are unavailable."
                },
            );
        }
        if self.queue.scheduler().pending_count() == 0 && self.queue.pending_entry_count() == 0 {
            return Err("Add files before starting processing.");
        }
        Ok(())
    }

    pub fn start_blocker(&self) -> Option<String> {
        self.start_status().map(|blocker| blocker.message())
    }

    pub fn start_status(&self) -> Option<StartBlocker> {
        if let Err(reason) = self.start_gate() {
            return Some(StartBlocker {
                reason: reason.to_owned(),
                first_fix: None,
                checking: 0,
                attention: 0,
            });
        }
        self.queue
            .pending_start_blocker(self.discovery.upscale_capabilities())
    }

    fn poll_admission(&mut self, mut wake: impl FnMut() -> MediaProcessWake) -> bool {
        use entries::admission::Settlement;
        // Validate concurrently with decoder cancellation, but leave the result
        // in its worker until the decoder's final wake. Then compare revisions.
        if self.admission_active() && !self.frame_work.playback_settled() {
            return false;
        }
        let Some(settlement) = self.queue.admission.poll() else {
            return false;
        };
        let Settlement::Validated(snapshot, result) = settlement else {
            return true;
        };
        if self.is_closing() {
            return true;
        }
        // Compare before reporting errors too: obsolete failures must not replace current feedback.
        if self.start_gate().is_err()
            || !snapshot.matches_current(&self.queue, self.discovery.upscale_capabilities())
        {
            self.queue_action_error = Some(
                "The queue changed during validation. Check the current entries and start again."
                    .into(),
            );
            return true;
        }
        if let Err(error) = result.and_then(|()| snapshot.commit(&mut self.queue)) {
            // A source missing or changed after inspection is a fact about one
            // entry: recheck its evidence so its row and the Start explanation
            // carry the failure and Retry, instead of repeating it as feedback.
            if let entries::EntryAdmissionError::Batch {
                entry: Some(id),
                error: batch,
            } = &error
                && let crate::queue::BatchEnqueueError::Item {
                    error:
                        crate::queue::QueueEnqueueError::Source(_)
                        | crate::queue::QueueEnqueueError::SourceChanged,
                    ..
                } = batch.as_ref()
            {
                self.queue.entries.retry_readiness(*id);
            } else {
                self.queue_action_error = Some(self.queue.admission_error_message(&error));
            }
            return true;
        }
        self.queue_action_error = None;
        let tools = self.discovery.ready().expect("start gate checked tools");
        self.queue.start(
            tools,
            self.discovery.settled_capabilities().is_some(),
            &mut wake,
        );
        true
    }

    pub(crate) fn poll_media_queue(&mut self, mut wake: impl FnMut() -> MediaProcessWake) -> bool {
        let admission_changed = self.poll_admission(&mut wake);
        let before = self.queue.scheduler();
        let revision = before.projection_revision();
        let active = before.active_job();
        let starting = before.is_starting();
        let preparing = before.is_preparing();
        let finalizing = before.is_finalizing();
        let run_state = before.run_state();
        let progress = before.active_progress().cloned();
        self.queue.poll(
            self.discovery.ready(),
            self.discovery.settled_capabilities().is_some(),
            wake,
        );
        let after = self.queue.scheduler();
        let jobs_changed = revision != after.projection_revision() || active != after.active_job();
        admission_changed
            || jobs_changed
            || starting != after.is_starting()
            || preparing != after.is_preparing()
            || finalizing != after.is_finalizing()
            || run_state != after.run_state()
            || progress.as_ref() != after.active_progress()
    }

    /// The GPUI confirmation boundary supplies the original snapshot, not the current selection.
    pub fn confirm_queue_action(&mut self, targets: QueueConfirmation) -> bool {
        if self.is_closing() {
            return false;
        }
        self.queue.confirm_destructive(targets)
    }

    pub fn queue_action(
        &mut self,
        action: QueueAction,
        mut wake: impl FnMut() -> MediaProcessWake,
    ) -> QueueEffect {
        use QueueEffect::*;
        if self.is_closing() {
            return Handled(false);
        }
        if action == QueueAction::Start && self.admission_active() {
            return Handled(false);
        }
        if action != QueueAction::None {
            self.queue_action_error = None;
        }
        let effect = match action {
            QueueAction::AddFiles if self.queue_origin().is_some() => AddFiles,
            QueueAction::AddFiles => Handled(false),
            QueueAction::Start => {
                if let Some(reason) = self.start_blocker() {
                    self.queue_action_error = Some(reason);
                    return Handled(false);
                }
                // The paused frame is the displayed one. The snapshot below
                // captures it, and admission rejects any later draft change.
                self.pause_frame_playback(std::time::Instant::now());
                let snapshot = match entries::admission::Snapshot::capture(
                    &self.queue,
                    self.discovery.upscale_capabilities(),
                ) {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        self.queue_action_error = Some(self.queue.admission_error_message(&error));
                        return Handled(false);
                    }
                };
                match self.queue.admission.start(snapshot, wake()) {
                    Ok(()) => Handled(true),
                    Err(error) => {
                        self.queue_action_error = Some(format!(
                            "Queue validation could not start: {error}. Try again."
                        ));
                        Handled(false)
                    }
                }
            }
            QueueAction::CancelCurrent => Handled(
                self.queue
                    .scheduler()
                    .active_job()
                    .is_some_and(|id| self.confirm_queue_action(QueueConfirmation::CancelJob(id))),
            ),
            QueueAction::CancelAdmission => Handled(self.queue.admission.retire()),
            QueueAction::StopAfterCurrent => Handled(self.queue.scheduler.stop_after_current()),
            QueueAction::CancelQueue => {
                Handled(self.confirm_queue_action(self.queue.cancellation_targets()))
            }
            QueueAction::MoveEarlier(id) | QueueAction::MoveLater(id) => {
                let direction = if matches!(action, QueueAction::MoveEarlier(_)) {
                    WaitingJobMove::Earlier
                } else {
                    WaitingJobMove::Later
                };
                let result = self.queue.scheduler.move_waiting(id, direction);
                Handled(self.record_queue_mutation(result))
            }
            QueueAction::Remove(id) => {
                let removed = self.queue.scheduler.remove_waiting(id);
                if !removed {
                    self.queue_action_error =
                        Some("This job is no longer waiting and cannot be removed.".into());
                }
                Handled(removed)
            }
            QueueAction::Retry(id) => {
                if self.queue_origin().is_none() {
                    return Handled(false);
                }
                match self.retry_check(id) {
                    Ok(check) => CheckRetry(Box::new(check)),
                    Err(error) => {
                        self.queue_action_error = Some(error);
                        Handled(false)
                    }
                }
            }
            QueueAction::ClearFinished => {
                Handled(self.confirm_queue_action(self.queue.finished_targets()))
            }
            QueueAction::OpenOutput(id) | QueueAction::ShowInFolder(id) => {
                if self.queue_origin().is_none() {
                    return Handled(false);
                }
                let Some(output) = self.published_output(id) else {
                    self.queue_action_error = Some("This job has no completed output.".into());
                    return Handled(false);
                };
                let action = if matches!(action, QueueAction::OpenOutput(_)) {
                    OutputAction::Open
                } else {
                    OutputAction::Reveal
                };
                Output(action, output.to_path_buf())
            }
            QueueAction::Back => {
                if self.queue_origin().is_none() {
                    return Handled(false);
                }
                self.return_from_queue();
                Returned
            }
            QueueAction::None => Handled(false),
        };
        self.queue
            .entries
            .reconcile_scheduler(&self.queue.scheduler);
        effect
    }

    pub fn published_output(&self, id: JobId) -> Option<&Path> {
        self.queue
            .scheduler
            .jobs()
            .iter()
            .find(|job| job.id() == id)
            .and_then(|job| completed_output(job.state()))
    }

    fn retry_check(&self, id: JobId) -> Result<RetryCheck, String> {
        if self.discovery.ready().is_none() {
            return Err("Media tools are unavailable. Restore them before retrying.".into());
        }
        Ok(RetryCheck {
            id,
            entries: self.queue.entries.admission_revision,
            snapshot: self
                .queue
                .scheduler
                .retry_snapshot(id, self.discovery.settled_capabilities())
                .map_err(|error| error.to_string())?,
        })
    }

    pub fn settle_retry(&mut self, checked: CheckedRetry) -> Result<(), String> {
        let CheckedRetry { check, result } = checked;
        if self.is_closing()
            || !self
                .queue
                .scheduler
                .jobs()
                .iter()
                .any(|job| job.id() == check.id)
        {
            return Ok(());
        }
        // Compare only in-memory facts, including the active publication name.
        if self.retry_check(check.id).as_ref().ok() != Some(&*check) {
            return Err(
                "The queue changed during validation. Check the queue and retry this job.".into(),
            );
        }
        result.map_err(|error| error.to_string())?;
        check
            .snapshot
            .append(&mut self.queue.scheduler)
            .map_err(|error| error.to_string())?;
        self.queue
            .entries
            .reconcile_scheduler(&self.queue.scheduler);
        Ok(())
    }

    fn record_queue_mutation(&mut self, result: Result<bool, QueueMutationError>) -> bool {
        match result {
            Ok(changed) => changed,
            Err(error) => {
                self.queue_action_error = Some(error.to_string());
                false
            }
        }
    }
}

impl OutputAction {
    pub fn failure(self, output: &Path, error: std::io::Error) -> String {
        format!(
            "{} failed for {}: {error}. Check that the output still exists and can be opened.",
            match self {
                Self::Open => "Open output",
                Self::Reveal => "Show in folder",
            },
            output.display()
        )
    }
}

fn completed_output(state: &QueueJobState) -> Option<&Path> {
    match state {
        QueueJobState::Completed { output } => Some(output),
        _ => None,
    }
}

#[cfg(test)]
mod tests;

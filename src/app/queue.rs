//! Application integration with the existing queue scheduler.

#[allow(
    dead_code,
    reason = "Queue entry lifecycle is consumed by the Windows GPUI intake and queue UI; shared tests run on other targets."
)]
pub(crate) mod entries;
#[cfg(any(windows, test))]
use super::batch::BatchDefaults;
use super::{
    Application, NavigationState, Operation, QueueEditOrigin, editor::OperationEditorState,
};
#[cfg(any(windows, test))]
use crate::media::batch::{BatchInspectionOwner, BatchInspectionResult};

use crate::{
    media::{
        error::MediaError, intake::SourceIdentity, model::MediaFile, process::MediaProcessWake,
        tools::MediaTools,
    },
    queue::{
        JobId, MediaQueue, QueueEnqueueError, QueueJobState, QueueMutationError, QueueRunState,
        QueuedJob, QueuedOperation, WaitingJobMove,
    },
};
#[cfg(any(windows, test))]
use std::{collections::VecDeque, sync::Arc};
use std::{
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::mpsc,
};

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum WaitingTarget {
    Pending(entries::QueueEntryId),
    Admitted(JobId),
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BulkEditGroup {
    pub(crate) operation: Operation,
    pub(crate) count: usize,
    pub(crate) overridden: usize,
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QueueRemoval {
    One(WaitingTarget),
    All(Vec<WaitingTarget>),
}

/// Stable destructive targets, captured before opening a confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QueueConfirmation {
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

#[cfg(any(windows, test))]
impl QueueWorkflow {
    pub(crate) fn bulk_edit_groups(&self) -> Vec<BulkEditGroup> {
        Operation::ALL
            .into_iter()
            .filter_map(|operation| {
                let targets = self.bulk_edit_targets(operation);
                (targets.len() > 1).then(|| BulkEditGroup {
                    operation,
                    count: targets.len(),
                    overridden: self.bulk_override_count(&targets, operation),
                })
            })
            .collect()
    }

    fn bulk_edit_targets(&self, operation: Operation) -> Vec<WaitingTarget> {
        let mut targets = Vec::new();
        for job in self.scheduler.waiting_jobs() {
            if Operation::from(job.operation()) != operation
                || !super::batch::media_supports_operation(job.media(), operation)
            {
                continue;
            }
            if let Some(entry) = self.entries.entry_for_job(job.id())
                && !self
                    .entries
                    .bulk_edit_info(entry)
                    .is_some_and(|(entry_operation, media, _)| {
                        entry_operation == operation
                            && super::batch::media_supports_operation(media, operation)
                    })
            {
                continue;
            }
            targets.push(WaitingTarget::Admitted(job.id()));
        }
        for id in self.entries.pending_ids() {
            if self.entries.is_editable(id)
                && self
                    .entries
                    .bulk_edit_info(id)
                    .is_some_and(|(entry_operation, media, _)| {
                        entry_operation == operation
                            && super::batch::media_supports_operation(media, operation)
                    })
            {
                targets.push(WaitingTarget::Pending(id));
            }
        }
        targets
    }

    fn can_bulk_edit_target(&self, target: WaitingTarget, operation: Operation) -> bool {
        match target {
            WaitingTarget::Pending(id) => {
                self.entries.is_editable(id)
                    && self
                        .entries
                        .bulk_edit_info(id)
                        .is_some_and(|(entry_operation, media, _)| {
                            entry_operation == operation
                                && super::batch::media_supports_operation(media, operation)
                        })
            }
            WaitingTarget::Admitted(id) => self
                .scheduler
                .waiting_jobs()
                .find(|job| job.id() == id)
                .is_some_and(|job| {
                    Operation::from(job.operation()) == operation
                        && super::batch::media_supports_operation(job.media(), operation)
                        && self.entries.entry_for_job(id).is_none_or(|entry| {
                            self.entries.bulk_edit_info(entry).is_some_and(
                                |(entry_operation, media, _)| {
                                    entry_operation == operation
                                        && super::batch::media_supports_operation(media, operation)
                                },
                            )
                        })
                }),
        }
    }

    fn bulk_override_count(&self, targets: &[WaitingTarget], operation: Operation) -> usize {
        targets
            .iter()
            .filter(|target| match target {
                WaitingTarget::Pending(id) => {
                    self.entries.is_overridden(*id, operation).unwrap_or(true)
                }
                WaitingTarget::Admitted(id) => self
                    .entries
                    .entry_for_job(*id)
                    .and_then(|entry| self.entries.is_overridden(entry, operation))
                    .unwrap_or(true),
            })
            .count()
    }

    pub(crate) fn begin_bulk_edit(
        &mut self,
        operation: Operation,
        mut allocate_session: impl FnMut() -> u64,
    ) -> Result<(Vec<entries::QueueEntryId>, usize, usize), String> {
        let targets = self.bulk_edit_targets(operation);
        if targets.len() < 2 {
            return Err("At least two compatible waiting entries are required.".into());
        }
        if targets
            .iter()
            .any(|target| !self.can_bulk_edit_target(*target, operation))
        {
            return Err("A selected entry is no longer eligible for bulk editing.".into());
        }
        let untracked_waiting = targets
            .iter()
            .filter(|target| {
                matches!(target, WaitingTarget::Admitted(id) if self.entries.entry_for_job(*id).is_none())
            })
            .count();
        if !self.entries.can_allocate(untracked_waiting) {
            return Err("Queue entry identifiers are exhausted.".into());
        }
        let withdrawn = targets
            .iter()
            .filter(|target| matches!(target, WaitingTarget::Admitted(_)))
            .count();

        // Validate the complete snapshot before withdrawing any admitted jobs. The scheduler
        // and entry owner are mutated synchronously, so every validated waiting job remains
        // withdrawable until this transaction finishes.
        let mut entry_ids = Vec::with_capacity(targets.len());
        for target in targets {
            match target {
                WaitingTarget::Pending(id) => entry_ids.push(id),
                WaitingTarget::Admitted(id) => {
                    let session = if self.entries.entry_for_job(id).is_none() {
                        allocate_session()
                    } else {
                        0
                    };
                    entry_ids.push(self.withdraw_waiting(id, session)?);
                }
            }
        }
        let overridden = self
            .entries
            .bulk_override_count(&entry_ids, operation)
            .ok_or("A selected entry changed while bulk editing began.")?;
        Ok((entry_ids, overridden, withdrawn))
    }

    pub(crate) fn apply_bulk_defaults(
        &mut self,
        targets: &[entries::QueueEntryId],
        defaults: &BatchDefaults,
        replace_overrides: bool,
    ) -> Result<usize, String> {
        self.entries
            .apply_shared_defaults(targets, defaults, replace_overrides)
    }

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

    pub(crate) fn can_remove(&self, target: WaitingTarget) -> bool {
        match target {
            WaitingTarget::Pending(id) => self.entries.pending_ids().any(|pending| pending == id),
            WaitingTarget::Admitted(id) => self.scheduler.waiting_jobs().any(|job| job.id() == id),
        }
    }

    #[cfg(windows)]
    pub(crate) fn waiting_name(&self, target: WaitingTarget) -> Option<String> {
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

    pub(crate) fn can_remove_all(&self) -> bool {
        self.scheduler.can_edit() && self.waiting_targets().next().is_some()
    }

    pub(crate) fn removal_all(&self) -> Option<QueueRemoval> {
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
                        session.pending.retain(|(_, pending)| *pending != id);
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
        let entry = self.entries.insert_ready_from_request(
            identity,
            editor,
            Operation::from(job.operation()),
        )?;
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
                    self.entries.insert_ready_from_request(
                        identity,
                        editor,
                        Operation::from(&operation),
                    )
                }
            }
        }
    }
}

#[cfg(any(windows, test))]
impl Application {
    pub(crate) fn open_waiting_job(&mut self, id: JobId) -> bool {
        if self.is_closing() || self.queue_origin().is_none() {
            return false;
        }
        let session = self.source.allocate_session_id();
        match self.queue.withdraw_waiting(id, session) {
            Ok(entry) => self.open_queue_entry(entry),
            Err(error) => {
                self.queue_action_error = Some(error);
                false
            }
        }
    }

    pub(crate) fn duplicate_waiting(&mut self, target: WaitingTarget) -> bool {
        if self.is_closing() || self.queue_origin().is_none() {
            return false;
        }
        let session = self.source.allocate_session_id();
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
    StopAfterCurrent,
    CancelQueue,
    Edit(JobId),
    MoveEarlier(JobId),
    MoveLater(JobId),
    Remove(JobId),
    Retry(JobId),
    OpenOutput(JobId),
    ShowInFolder(JobId),
    PreviewFrame(JobId),
    ClearFinished,
    Back,
    #[default]
    None,
}

/// A normal form can append work or admit and start a job immediately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueueSubmission {
    ProcessNow,
    AddToQueue,
}

/// Native and presentation work stays in the adapter.
pub(crate) enum QueueEffect {
    Handled(bool),
    AddFiles,
    Edit(JobId, QueueEditOrigin),
    Output(crate::native::OutputAction, PathBuf),
    PreviewFrame(JobId, PathBuf),
    Returned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QueueExecutionEvent {
    job_id: JobId,
}

pub(crate) struct QueueWorkflow {
    scheduler: MediaQueue,
    pub(crate) entries: entries::QueueEntries,
    sender: mpsc::Sender<QueueExecutionEvent>,
    receiver: mpsc::Receiver<QueueExecutionEvent>,
    #[cfg(any(windows, test))]
    inspection: Option<QueueInspectionSession>,
}

#[cfg(any(windows, test))]
struct QueueInspectionSession {
    owner: Option<BatchInspectionOwner>,
    active_entries: Vec<entries::QueueEntryId>,
    pending: VecDeque<(PathBuf, entries::QueueEntryId)>,
    tools: MediaTools,
    wake: Arc<dyn Fn() + Send + Sync>,
}

#[cfg(any(windows, test))]
impl QueueInspectionSession {
    fn start_next(&mut self, entries: &mut entries::QueueEntries) -> bool {
        let mut changed = false;
        while self.owner.is_none() && !self.pending.is_empty() {
            let count = self
                .pending
                .len()
                .min(crate::media::batch::MAX_BATCH_INSPECTIONS);
            let batch: Vec<_> = self.pending.drain(..count).collect();
            let paths = batch.iter().map(|(path, _)| path.clone()).collect();
            self.active_entries = batch.iter().map(|(_, id)| *id).collect();
            let wake = self.wake.clone();
            match BatchInspectionOwner::spawn(self.tools.clone(), paths, move || wake()) {
                Ok(owner) => self.owner = Some(owner),
                Err(error) => {
                    for id in self.active_entries.drain(..) {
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
}

#[cfg(any(windows, test))]
pub(crate) struct QueueImportSeed {
    pub(crate) session_ids: Vec<u64>,
    pub(crate) operation: Operation,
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
            #[cfg(any(windows, test))]
            inspection: None,
        }
    }
}

impl QueueWorkflow {
    pub(crate) fn cancellation_targets(&self) -> QueueConfirmation {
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

    pub(crate) fn finished_targets(&self) -> QueueConfirmation {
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
                let mut changed = self.scheduler.cancel_jobs(&jobs);
                for id in pending {
                    if self.entries.cancel_pending(id) {
                        changed = true;
                        #[cfg(any(windows, test))]
                        if let Some(session) = &mut self.inspection {
                            session.pending.retain(|(_, pending)| *pending != id);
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

    #[cfg(windows)]
    pub(crate) fn cancelled_entry_rows(&self) -> Vec<entries::PendingEntryRow> {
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
                })
            })
            .collect()
    }

    pub(crate) fn scheduler(&self) -> &MediaQueue {
        &self.scheduler
    }

    #[cfg(test)]
    pub(crate) fn scheduler_mut(&mut self) -> &mut MediaQueue {
        &mut self.scheduler
    }

    pub(crate) fn pending_entry_count(&self) -> usize {
        self.entries.pending_count()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn pending_entry_rows(
        &self,
        capabilities: Option<crate::upscale::draft::UpscaleEncoderCapabilities<'_>>,
    ) -> Vec<entries::PendingEntryRow> {
        let readiness = self.entries.readiness(&self.scheduler, capabilities);
        self.pending_rows_from_readiness(&readiness)
    }

    #[cfg(any(windows, test))]
    fn pending_rows_from_readiness(
        &self,
        readiness: &[(entries::QueueEntryId, entries::EntryReadiness)],
    ) -> Vec<entries::PendingEntryRow> {
        readiness
            .iter()
            .filter_map(|(id, readiness)| {
                let path = self.entries.path(*id)?;
                let status = match readiness {
                    entries::EntryReadiness::Inspecting => "Inspecting".to_owned(),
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
                    editable: self.entries.is_editable(*id),
                })
            })
            .collect()
    }

    #[cfg(any(windows, test))]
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
            let Some(tools) = tools else {
                for id in &created_ids {
                    self.entries.settle(
                        *id,
                        Err("Media tools are unavailable. Retry tool discovery, then add the file again.".to_owned()),
                    );
                }
                return Ok(ids);
            };
            self.inspection = Some(QueueInspectionSession {
                owner: None,
                active_entries: Vec::new(),
                pending: VecDeque::new(),
                tools,
                wake: Arc::new(wake),
            });
        }
        let session = self
            .inspection
            .as_mut()
            .expect("inspection session was initialized");
        session.pending.extend(accepted);
        session.start_next(&mut self.entries);
        Ok(ids)
    }

    #[cfg(any(windows, test))]
    #[allow(
        dead_code,
        reason = "Used by the Windows-only native intake and queue UI."
    )]
    #[allow(
        dead_code,
        reason = "Polled by the Windows application background loop."
    )]
    pub(crate) fn poll_inspection(&mut self) -> bool {
        let Some(session) = self.inspection.as_mut() else {
            return false;
        };
        let mut changed = false;
        if let Some(owner) = session.owner.as_mut() {
            for BatchInspectionResult { index, result } in owner.poll() {
                if let Some(id) = session.active_entries.get(index) {
                    changed |= self.entries.settle(*id, result);
                }
            }
            if owner.is_complete() {
                session.owner = None;
                session.active_entries.clear();
            }
        }
        changed |= session.start_next(&mut self.entries);
        if session.owner.is_none() && session.pending.is_empty() {
            self.inspection = None;
        }
        changed
    }

    #[cfg(not(any(windows, test)))]
    pub(crate) fn poll_inspection(&mut self) -> bool {
        false
    }

    #[cfg(any(windows, test))]
    pub(crate) fn cancel_inspection(&mut self) {
        if let Some(session) = self.inspection.take()
            && let Some(owner) = session.owner.as_ref()
        {
            owner.request_cancel();
        }
    }

    #[cfg(any(windows, test))]
    #[allow(
        dead_code,
        reason = "Used by the Windows-only native intake and queue UI."
    )]
    pub(crate) fn is_inspecting(&self) -> bool {
        self.inspection.is_some()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn entry_editor(&self, id: entries::QueueEntryId) -> Option<&OperationEditorState> {
        self.entries.editor(id)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn entry_editor_mut(
        &mut self,
        id: entries::QueueEntryId,
    ) -> Option<&mut OperationEditorState> {
        self.entries.editor_mut(id)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn entry_editor_user_edit_mut(
        &mut self,
        id: entries::QueueEntryId,
    ) -> Option<&mut OperationEditorState> {
        self.entries.editor_user_edit_mut(id)
    }

    pub(crate) fn entry_editor_any_mut(
        &mut self,
        id: entries::QueueEntryId,
    ) -> Option<&mut OperationEditorState> {
        self.entries.editor_any_mut(id)
    }

    #[cfg(windows)]
    pub(crate) fn entry_path(&self, id: entries::QueueEntryId) -> Option<&Path> {
        self.entries.path(id)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn entry_error(&self, id: entries::QueueEntryId) -> Option<&str> {
        self.entries.error(id)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn entry_is_inspecting(&self, id: entries::QueueEntryId) -> bool {
        self.entries.is_inspecting(id)
    }

    #[cfg(any(windows, test))]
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

    pub(crate) fn enqueue(
        &mut self,
        source_identity: &SourceIdentity,
        media: &MediaFile,
        operation: QueuedOperation,
    ) -> Result<JobId, QueueEnqueueError> {
        self.scheduler.enqueue(source_identity, media, operation)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn enqueue_batch(
        &mut self,
        requests: &[(&SourceIdentity, &MediaFile, &QueuedOperation)],
    ) -> Result<Vec<JobId>, crate::queue::BatchEnqueueError> {
        self.scheduler.enqueue_batch(requests)
    }

    pub(crate) fn cancel(&mut self) -> bool {
        let changed = self.scheduler.cancel_queue();
        self.entries.reconcile_scheduler(&self.scheduler);
        changed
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
        let sender = self.sender.clone();
        self.scheduler.poll(tools, capabilities_ready, |job_id| {
            queue_execution_wake(job_id, sender.clone(), wake())
        });
        self.entries.reconcile_scheduler(&self.scheduler);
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueueEditState {
    pub(crate) job_id: JobId,
    pub(crate) editor: OperationEditorState,
}
impl Deref for QueueEditState {
    type Target = OperationEditorState;
    fn deref(&self) -> &Self::Target {
        &self.editor
    }
}
impl DerefMut for QueueEditState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.editor
    }
}
impl QueueEditState {
    fn new(session_id: u64, job: &QueuedJob) -> Self {
        let mut editor = OperationEditorState::new(
            session_id,
            Some(job.source_identity().clone()),
            job.media().clone(),
            Operation::from(job.operation()),
        );
        editor.hydrate(job.operation());
        Self {
            job_id: job.id(),
            editor,
        }
    }
}

pub(crate) enum QueueEditReturn {
    Queue,
    Source(Box<QueuedOperation>),
}

/// Use the same label for every surface that starts the whole unfinished set.
#[cfg(any(windows, test))]
pub(crate) fn start_label(unfinished: usize) -> &'static str {
    if unfinished == 1 {
        "Start processing"
    } else {
        "Start queue"
    }
}

impl Application {
    /// Exercise legacy source-draft submission in the retained application tests.
    #[cfg(test)]
    pub(crate) fn submit_operation(
        &mut self,
        operation: Operation,
        session: u64,
        submission: QueueSubmission,
        wake: impl FnMut() -> MediaProcessWake,
    ) -> bool {
        if self.is_closing()
            || self.navigation()
                != (NavigationState::SourceWorkspace {
                    active_operation: operation,
                })
            || self.source.is_inspecting()
            || self.discovery.ready().is_none()
            || self.source.session_id() != Some(session)
            || (submission == QueueSubmission::ProcessNow && !self.process_now_allowed())
        {
            return false;
        }
        let Some((identity, media)) = self.source.current_with_identity() else {
            return false;
        };
        let request = match operation {
            Operation::Remux => self
                .source
                .remux
                .as_ref()
                .map(|draft| QueuedOperation::Remux(draft.request(media))),
            Operation::AudioMix => self
                .source
                .audio_mix
                .as_ref()
                .map(|draft| QueuedOperation::AudioMix(draft.request(media))),
            Operation::AudioExtract => self
                .source
                .audio_extract
                .as_ref()
                .and_then(|draft| draft.request(media))
                .map(QueuedOperation::AudioExtract),
            Operation::VideoUpscale => self
                .source
                .upscale
                .as_ref()
                .and_then(|draft| {
                    draft.request_for_capabilities(media, self.discovery.upscale_capabilities()?)
                })
                .map(QueuedOperation::Upscale),
            Operation::FrameCapture => self
                .source
                .frame_capture
                .as_ref()
                .filter(|editor| {
                    editor.pending_step.is_none() && !self.frame_work.playback_active()
                })
                .and_then(|editor| editor.validated_request(media).ok())
                .map(QueuedOperation::FrameCapture),
        };
        let Some(request) = request else {
            return false;
        };
        let result = self.queue.enqueue(identity, media, request).map(Some);
        let admitted = result.is_ok();
        self.record_queue_submission(operation, result);
        if admitted && submission == QueueSubmission::ProcessNow {
            self.enter_queue();
            self.queue_action(QueueAction::Start, wake);
        }
        admitted
    }

    /// Label the entire intended start set, not only the current workspace.
    #[cfg(any(windows, test))]
    pub(crate) fn start_label(&self) -> &'static str {
        start_label(self.unfinished_work_count())
    }

    fn start_gate(&self) -> Result<(), &'static str> {
        if self.is_closing() || matches!(self.navigation(), NavigationState::QueueEdit { .. }) {
            return Err("Starting is not available in the current view.");
        }
        if !self.queue.scheduler().can_edit() {
            return Err("Wait for the current run to finish before starting again.");
        }
        if self.frame_work.copy_active() || self.frame_work.playback_active() {
            return Err("Finish the current frame operation before starting.");
        }
        if self.discovery.ready().is_none() {
            return Err("Media tools are unavailable.");
        }
        if self.queue.scheduler().pending_count() == 0 && self.queue.pending_entry_count() == 0 {
            return Err("Add files before starting processing.");
        }
        Ok(())
    }

    #[cfg(any(windows, test))]
    pub(crate) fn start_blocker(&self) -> Option<String> {
        self.start_gate().err().map(str::to_owned).or_else(|| {
            self.queue
                .pending_start_blocker(self.discovery.upscale_capabilities())
        })
    }

    pub(crate) fn process_now_allowed(&self) -> bool {
        self.queue.scheduler().pending_count() == 0
            && self.queue.pending_entry_count() == 0
            && !self.queue.scheduler().is_started()
            && self.queue_start_allowed()
    }

    pub(crate) fn poll_media_queue(&mut self, wake: impl FnMut() -> MediaProcessWake) -> bool {
        let before = self.queue.scheduler();
        let pending = before.pending_count();
        let active = before.active_job();
        let run_state = before.run_state();
        let progress = before.active_progress().cloned();
        self.queue.poll(
            self.discovery.ready(),
            self.discovery.settled_capabilities().is_some(),
            wake,
        );
        let after = self.queue.scheduler();
        let jobs_changed = pending != after.pending_count() || active != after.active_job();
        let changed = jobs_changed
            || run_state != after.run_state()
            || progress.as_ref() != after.active_progress();
        if jobs_changed && !self.is_closing() && self.batch_setup.is_some() {
            self.refresh_batch_admission();
        }
        changed
    }

    /// The GPUI confirmation boundary supplies the original snapshot, not the current selection.
    pub(crate) fn confirm_queue_action(&mut self, targets: QueueConfirmation) -> bool {
        if self.is_closing() {
            return false;
        }
        let changed = self.queue.confirm_destructive(targets);
        if changed && self.batch_setup.is_some() {
            self.refresh_batch_admission();
        }
        changed
    }

    pub(crate) fn queue_action(
        &mut self,
        action: QueueAction,
        wake: impl FnMut() -> MediaProcessWake,
    ) -> QueueEffect {
        use QueueEffect::*;
        if self.is_closing() {
            return Handled(false);
        }
        if action != QueueAction::None {
            self.queue_action_error = None;
        }
        let effect = match action {
            QueueAction::AddFiles
                if self.queue_origin().is_some() && self.batch_origin().is_some() =>
            {
                AddFiles
            }
            QueueAction::AddFiles => Handled(false),
            QueueAction::Start => {
                if let Err(reason) = self.start_gate() {
                    self.queue_action_error = Some(reason.to_owned());
                    return Handled(false);
                }
                let Some(tools) = self.discovery.ready() else {
                    return Handled(false);
                };
                if let Err(error) = self
                    .queue
                    .admit_pending(self.discovery.upscale_capabilities())
                {
                    self.queue_action_error = Some(self.queue.admission_error_message(&error));
                    return Handled(false);
                }
                Handled(self.queue.start(
                    tools,
                    self.discovery.settled_capabilities().is_some(),
                    wake,
                ))
            }
            QueueAction::CancelCurrent => Handled(
                self.queue
                    .scheduler()
                    .active_job()
                    .is_some_and(|id| self.confirm_queue_action(QueueConfirmation::CancelJob(id))),
            ),
            QueueAction::StopAfterCurrent => Handled(self.queue.scheduler.stop_after_current()),
            QueueAction::CancelQueue => {
                Handled(self.confirm_queue_action(self.queue.cancellation_targets()))
            }
            QueueAction::Edit(id) => {
                let Some(origin) = self.queue_origin() else {
                    return Handled(false);
                };
                if !self.queue.scheduler.can_edit() {
                    self.queue_action_error =
                        Some(QueueMutationError::AutomaticAdvancementActive.to_string());
                    return Handled(false);
                }
                if !self
                    .queue
                    .scheduler
                    .waiting_jobs()
                    .any(|job| job.id() == id)
                {
                    self.queue_action_error =
                        Some("This job is no longer waiting. Choose a waiting job to edit.".into());
                    return Handled(false);
                }
                Edit(id, QueueEditOrigin::Queue(origin))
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
                if self.discovery.ready().is_none() {
                    self.queue_action_error =
                        Some("Media tools are unavailable. Restore them before retrying.".into());
                    return Handled(false);
                }
                let result = self
                    .queue
                    .scheduler
                    .retry(id, self.discovery.settled_capabilities())
                    .map(|_| true);
                Handled(self.record_queue_mutation(result))
            }
            QueueAction::ClearFinished => {
                Handled(self.confirm_queue_action(self.queue.finished_targets()))
            }
            QueueAction::OpenOutput(id) | QueueAction::ShowInFolder(id) => {
                if self.queue_origin().is_none() {
                    return Handled(false);
                }
                let Some(output) = self
                    .queue
                    .scheduler
                    .jobs()
                    .iter()
                    .find(|job| job.id() == id)
                    .and_then(|job| completed_output(job.state()))
                else {
                    self.queue_action_error = Some("This job has no completed output.".into());
                    return Handled(false);
                };
                let action = if matches!(action, QueueAction::OpenOutput(_)) {
                    crate::native::OutputAction::Open
                } else {
                    crate::native::OutputAction::Reveal
                };
                Output(action, output.to_path_buf())
            }
            QueueAction::PreviewFrame(id) => {
                if self.queue_origin().is_none() {
                    return Handled(false);
                }
                self.queue
                    .scheduler
                    .jobs()
                    .iter()
                    .find(|job| job.id() == id)
                    .and_then(|job| match (job.operation(), job.state()) {
                        (QueuedOperation::FrameCapture(_), QueueJobState::Completed { output }) => {
                            Some(output.clone())
                        }
                        _ => None,
                    })
                    .map_or(Handled(false), |output| PreviewFrame(id, output))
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

    fn record_queue_mutation(&mut self, result: Result<bool, QueueMutationError>) -> bool {
        match result {
            Ok(changed) => changed,
            Err(error) => {
                self.queue_action_error = Some(error.to_string());
                false
            }
        }
    }

    pub(crate) fn settle_output_action(
        &mut self,
        action: crate::native::OutputAction,
        output: &Path,
        result: std::io::Result<()>,
    ) -> bool {
        match result {
            Ok(()) => true,
            Err(error) => {
                self.queue_action_error = Some(format!(
                    "{} failed for {}: {error}. Check that the output still exists and can be opened.",
                    action.label(),
                    output.display()
                ));
                false
            }
        }
    }

    pub(crate) fn queue_edit(&self) -> Option<&QueueEditState> {
        self.queue_edit.as_ref()
    }
    pub(crate) fn queue_edit_with_capabilities(
        &mut self,
    ) -> Option<(
        &mut QueueEditState,
        crate::upscale::draft::UpscaleEncoderCapabilities<'_>,
    )> {
        let capabilities = self.discovery.settled_capabilities().map_or(
            crate::upscale::draft::UpscaleEncoderCapabilities::Checking,
            crate::upscale::draft::UpscaleEncoderCapabilities::Ready,
        );
        Some((self.queue_edit.as_mut()?, capabilities))
    }

    pub(crate) fn queue_edit_mut(&mut self) -> Option<&mut QueueEditState> {
        self.queue_edit.as_mut()
    }

    // Prepare before retiring the old editor, so rejected requests leave it intact.
    pub(crate) fn prepare_queue_edit(
        &mut self,
        id: JobId,
        origin: QueueEditOrigin,
    ) -> Option<QueueEditState> {
        if self.is_closing()
            || !self.queue.scheduler.can_edit()
            || !self.can_enter_queue_edit(origin)
        {
            return None;
        }
        let job = self
            .queue
            .scheduler
            .jobs()
            .iter()
            .find(|job| job.id() == id && matches!(job.state(), QueueJobState::Waiting))?;
        Some(QueueEditState::new(self.source.allocate_session_id(), job))
    }

    pub(crate) fn activate_queue_edit(&mut self, edit: QueueEditState, origin: QueueEditOrigin) {
        self.queue_edit = Some(edit);
        self.enter_queue_edit(origin);
    }

    pub(crate) fn finish_queue_edit(&mut self) -> Option<QueueEditReturn> {
        let NavigationState::QueueEdit { origin } = self.navigation() else {
            return None;
        };
        if self
            .queue_edit
            .as_ref()
            .is_some_and(|edit| edit.active_operation == Operation::FrameCapture)
        {
            self.frame_work.cancel_playback();
            self.frame_work.cancel_preview();
            self.frame_work.cancel_index();
        }
        match origin {
            QueueEditOrigin::Queue(origin) => {
                self.queue_edit = None;
                self.show_queue(origin);
                Some(QueueEditReturn::Queue)
            }
            QueueEditOrigin::SourceWorkspace => {
                let id = self.queue_edit.as_ref()?.job_id;
                let job = self
                    .queue
                    .scheduler
                    .jobs()
                    .iter()
                    .find(|job| job.id() == id)?;
                let operation = Box::new(job.operation().clone());
                self.source
                    .restore(job.source_identity().clone(), job.media().clone());
                self.queue_edit = None;
                Some(QueueEditReturn::Source(operation))
            }
        }
    }

    pub(crate) fn select_queue_edit_tool(&mut self, operation: Operation) -> bool {
        if self.is_closing() || !matches!(self.navigation(), NavigationState::QueueEdit { .. }) {
            return false;
        }
        let fixed_operation = matches!(
            self.navigation(),
            NavigationState::QueueEdit {
                origin: QueueEditOrigin::Queue(_)
            }
        );
        let Some(edit) = self.queue_edit.as_mut() else {
            return false;
        };
        if fixed_operation && edit.active_operation != operation {
            return false;
        }
        if edit.active_operation != operation {
            edit.active_operation = operation;
            edit.error = None;
            edit.error_details_open = false;
        }
        true
    }

    pub(crate) fn save_queue_edit(&mut self) -> bool {
        let NavigationState::QueueEdit { origin } = self.navigation() else {
            return false;
        };
        if self.is_closing() {
            return false;
        }
        let capabilities = self.discovery.upscale_capabilities();
        let Some(edit) = self.queue_edit.as_mut() else {
            return false;
        };
        if !self.queue.scheduler.can_edit() {
            edit.error = Some(MediaError::invalid_request(
                QueueMutationError::AutomaticAdvancementActive.to_string(),
            ));
            edit.error_details_open = true;
            return false;
        }
        // Queue entry edits settings for the retained operation, not a different tool.
        // The legacy source-workspace origin remains only for its retained adapter.
        if matches!(origin, QueueEditOrigin::Queue(_))
            && let Some(job) = self
                .queue
                .scheduler
                .waiting_jobs()
                .find(|job| job.id() == edit.job_id)
            && Operation::from(job.operation()) != edit.active_operation
        {
            edit.error = Some(MediaError::invalid_request(
                "Queue edits cannot change the retained operation.",
            ));
            edit.error_details_open = true;
            return false;
        }
        if edit.active_operation == Operation::FrameCapture
            && (edit.frame_capture.pending_step.is_some() || self.frame_work.playback_active())
        {
            return false;
        }
        let Some(operation) = edit.validated_request(capabilities) else {
            return false;
        };
        match self
            .queue
            .scheduler
            .replace_waiting_operation(edit.job_id, operation)
        {
            Ok(()) => true,
            Err(error) => {
                edit.error = Some(match &error {
                    QueueMutationError::SourceUnavailable(error) => {
                        MediaError::from_intake_error(error)
                    }
                    QueueMutationError::SourceChanged => {
                        MediaError::source_changed(error.to_string())
                    }
                    QueueMutationError::InvalidRequest(error) => error.user_error(),
                    QueueMutationError::Output(error) => MediaError::from_output_error(error),
                    _ => MediaError::invalid_request(format!(
                        "Could not save queue changes: {error}"
                    )),
                });
                edit.error_details_open = true;
                false
            }
        }
    }

    pub(crate) fn record_queue_submission(
        &mut self,
        operation: Operation,
        result: Result<Option<JobId>, QueueEnqueueError>,
    ) {
        self.queue_confirmation = None;
        self.operation_action_error = None;
        match result {
            Ok(Some(_)) => self.queue_confirmation = Some(operation),
            Ok(None) => {}
            Err(error) => {
                self.operation_action_error =
                    Some((operation, media_error_from_queue_enqueue(&error)))
            }
        }
    }
}

fn media_error_from_queue_enqueue(error: &QueueEnqueueError) -> MediaError {
    match error {
        QueueEnqueueError::Source(error) => MediaError::from_intake_error(error),
        QueueEnqueueError::SourceDoesNotMatchMedia => {
            MediaError::source_unavailable(error.to_string())
        }
        QueueEnqueueError::Output(error) => MediaError::from_output_error(error),
        QueueEnqueueError::SourceChanged => MediaError::source_changed(error.to_string()),
        QueueEnqueueError::InvalidRequest(error) => error.user_error(),
        QueueEnqueueError::JobIdExhausted | QueueEnqueueError::DestinationReserved(_) => {
            MediaError::invalid_request(error.to_string())
        }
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

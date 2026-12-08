//! Pre-admission entries, separate from executable scheduler requests.
use super::{Operation, OperationEditorState, QueueWorkflow};
use crate::{
    media::{
        batch::BatchInspectedMedia, intake::SourceIdentity, model::MediaFile,
        output::require_vacant_destination,
    },
    queue::{BatchEnqueueError, JobId, MediaQueue, QueuedOperation},
    settings::operations::OperationDefaults,
    upscale::draft::UpscaleEncoderCapabilities,
};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct QueueEntryId(u64);

/// Seed captured at import, not at navigation or capability settlement.
pub(crate) struct EntrySeed {
    pub(crate) session_id: u64,
    pub(crate) operation: Operation,
    pub(crate) defaults: OperationDefaults,
    pub(crate) output_directory: Option<PathBuf>,
}

struct QueueEntry {
    id: QueueEntryId,
    path: PathBuf,
    identity: SourceIdentity,
    state: EntryState,
}

enum EntryState {
    Inspecting(EntrySeed),
    Failed(String),
    History(JobId),
    Draft {
        editor: Box<OperationEditorState>,
        admitted: Option<JobId>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EntryReadiness {
    Inspecting,
    NotReady(String),
    Ready,
    Admitted(JobId),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EntryAdmissionError {
    QueueBusy,
    Entry(QueueEntryId, EntryReadiness),
    Waiting(JobId, String),
    Batch {
        entry: Option<QueueEntryId>,
        error: Box<BatchEnqueueError>,
    },
}

#[derive(Default)]
pub(crate) struct QueueEntries {
    entries: Vec<QueueEntry>,
    next_id: u64,
}

impl QueueEntries {
    pub(crate) fn import(
        &mut self,
        path: PathBuf,
        seed: EntrySeed,
    ) -> Result<QueueEntryId, String> {
        let identity = SourceIdentity::read(&path).map_err(|error| error.to_string())?;
        let id = QueueEntryId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or("Queue entry identifiers are exhausted.")?;
        self.entries.push(QueueEntry {
            id,
            path,
            identity,
            state: EntryState::Inspecting(seed),
        });
        Ok(id)
    }

    /// Only unscheduled entries are projected here; admitted rows come from the scheduler.
    #[cfg(any(windows, test))]
    pub(crate) fn pending_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.is_pending())
            .count()
    }

    pub(crate) fn pending_ids(&self) -> impl Iterator<Item = QueueEntryId> + '_ {
        self.entries
            .iter()
            .filter(|entry| entry.is_pending())
            .map(|entry| entry.id)
    }

    pub(crate) fn path(&self, id: QueueEntryId) -> Option<&std::path::Path> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.path.as_path())
    }

    /// The batch inspection worker's index must be resolved to the stable entry ID
    /// by its caller. A retired or already-settled entry cannot accept another result.
    pub(crate) fn settle(
        &mut self,
        id: QueueEntryId,
        result: Result<BatchInspectedMedia, String>,
    ) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        let EntryState::Inspecting(seed) = &entry.state else {
            return false;
        };
        entry.state = match result.and_then(|inspected| {
            let current = SourceIdentity::read(&entry.path).map_err(|error| error.to_string())?;
            let inspected_path =
                SourceIdentity::read(&inspected.media.path).map_err(|error| error.to_string())?;
            if !entry.identity.is_reliably_same(&current)
                || !entry.identity.is_reliably_same(&inspected.source_identity)
                || !entry.identity.is_reliably_same(&inspected_path)
            {
                return Err("Source changed during inspection.".to_owned());
            }
            Ok(inspected.media)
        }) {
            Ok(media) => {
                let mut editor = OperationEditorState::seeded(
                    seed.session_id,
                    Some(entry.identity.clone()),
                    media,
                    seed.operation,
                    seed.defaults,
                );
                if let Some(directory) = &seed.output_directory {
                    editor.seed_output_directory(directory);
                }
                EntryState::Draft {
                    editor: Box::new(editor),
                    admitted: None,
                }
            }
            Err(reason) => EntryState::Failed(reason),
        };
        true
    }

    pub(crate) fn editor(&self, id: QueueEntryId) -> Option<&OperationEditorState> {
        match &self.entries.iter().find(|entry| entry.id == id)?.state {
            EntryState::Draft { editor, .. } => Some(editor),
            _ => None,
        }
    }

    pub(crate) fn editor_mut(&mut self, id: QueueEntryId) -> Option<&mut OperationEditorState> {
        match &mut self.entries.iter_mut().find(|entry| entry.id == id)?.state {
            EntryState::Draft {
                editor,
                admitted: None,
            } => Some(editor),
            _ => None,
        }
    }

    pub(crate) fn entry_for_job(&self, job: JobId) -> Option<QueueEntryId> {
        self.entries
            .iter()
            .find(|entry| entry.admitted_job() == Some(job))
            .map(|entry| entry.id)
    }

    /// Scheduler records own execution and history. Keep the stable row mapping
    /// until its record is removed, but release editable state once it is terminal.
    pub(super) fn reconcile_scheduler(&mut self, scheduler: &MediaQueue) {
        if self.entries.is_empty() {
            return;
        }
        let jobs: std::collections::HashMap<_, _> = scheduler
            .jobs()
            .iter()
            .map(|job| (job.id(), job.state().is_terminal()))
            .collect();
        self.entries.retain_mut(|entry| {
            let Some(id) = entry.admitted_job() else {
                return true;
            };
            let Some(terminal) = jobs.get(&id) else {
                return false;
            };
            if *terminal {
                entry.state = EntryState::History(id);
            }
            true
        });
    }

    pub(crate) fn remove_pending(&mut self, id: QueueEntryId) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.id == id && entry.is_pending())
        else {
            return false;
        };
        self.entries.remove(index);
        true
    }

    /// Preserve pending order without changing admitted scheduler order.
    pub(crate) fn move_pending(&mut self, id: QueueEntryId, earlier: bool) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.id == id && entry.is_pending())
        else {
            return false;
        };
        let target = if earlier {
            self.entries[..index]
                .iter()
                .rposition(QueueEntry::is_pending)
        } else {
            self.entries
                .iter()
                .enumerate()
                .skip(index + 1)
                .find(|(_, entry)| entry.is_pending())
                .map(|(index, _)| index)
        };
        let Some(target) = target else {
            return false;
        };
        self.entries.swap(index, target);
        true
    }

    /// Compute readiness as one refresh, including conflicts between pending
    /// drafts. This is application work, not a per-row rendering operation.
    pub(crate) fn readiness(
        &self,
        scheduler: &MediaQueue,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Vec<(QueueEntryId, EntryReadiness)> {
        let mut readiness = Vec::with_capacity(self.entries.len());
        let mut candidates = Vec::new();
        for entry in &self.entries {
            let state = match entry.request(capabilities) {
                Ok((media, request)) => {
                    candidates.push((readiness.len(), &entry.identity, media, request));
                    EntryReadiness::Ready
                }
                Err(state) => state,
            };
            readiness.push((entry.id, state));
        }
        let requests = candidates
            .iter()
            .map(|(_, identity, media, request)| (*identity, *media, request))
            .collect::<Vec<_>>();
        for error in scheduler.batch_admission_errors(&requests) {
            if let Some(index) = batch_error_index(&error) {
                readiness[candidates[index].0].1 =
                    EntryReadiness::NotReady(batch_error_reason(&error));
            }
        }
        readiness
    }

    fn admit(
        &mut self,
        scheduler: &mut MediaQueue,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<Vec<(QueueEntryId, JobId)>, EntryAdmissionError> {
        if !scheduler.can_edit() {
            return Err(EntryAdmissionError::QueueBusy);
        }
        // Retained waiting requests are part of the next Start. Check them without
        // reserving their destinations again or changing their execution snapshots.
        for job in scheduler.waiting_jobs() {
            let validate = || -> Result<(), String> {
                let caps = capabilities.ok_or("Media tools are unavailable.")?;
                let mut operation = job.operation().clone();
                operation
                    .refresh_encoder_capabilities(match caps {
                        UpscaleEncoderCapabilities::Checking => None,
                        UpscaleEncoderCapabilities::Ready(caps) => Some(caps),
                    })
                    .map_err(|error| error.to_string())?;
                MediaQueue::validate_admission(job.source_identity(), job.media(), &operation)
                    .map_err(|error| error.to_string())?;
                if job.collision_policy() == crate::media::output::OutputCollisionPolicy::Exact {
                    require_vacant_destination(operation.output())
                        .map_err(|error| error.to_string())?;
                }
                Ok(())
            };
            validate().map_err(|reason| EntryAdmissionError::Waiting(job.id(), reason))?;
        }
        let candidates = self
            .entries
            .iter()
            .filter(|entry| entry.is_pending())
            .map(|entry| {
                let (media, operation) = entry
                    .request(capabilities)
                    .map_err(|reason| EntryAdmissionError::Entry(entry.id, reason))?;
                Ok((entry.id, &entry.identity, media, operation))
            })
            .collect::<Result<Vec<_>, EntryAdmissionError>>()?;
        let requests = candidates
            .iter()
            .map(|(_, identity, media, operation)| (*identity, *media, operation))
            .collect::<Vec<_>>();
        let jobs =
            scheduler
                .enqueue_batch(&requests)
                .map_err(|error| EntryAdmissionError::Batch {
                    entry: batch_error_index(&error).map(|index| candidates[index].0),
                    error: Box::new(error),
                })?;
        let admitted = candidates
            .iter()
            .map(|(id, ..)| *id)
            .zip(jobs)
            .collect::<Vec<_>>();
        // IDs are assigned only after the scheduler commits the entire set. No
        // fallible operation follows admission and drafts can no longer be edited.
        for (entry, (_, job)) in self
            .entries
            .iter_mut()
            .filter(|entry| entry.is_pending())
            .zip(&admitted)
        {
            let EntryState::Draft { admitted, .. } = &mut entry.state else {
                unreachable!("admitted entries have validated drafts");
            };
            *admitted = Some(*job);
        }
        Ok(admitted)
    }
}

impl QueueEntry {
    fn admitted_job(&self) -> Option<JobId> {
        match self.state {
            EntryState::Draft { admitted, .. } => admitted,
            EntryState::History(id) => Some(id),
            _ => None,
        }
    }

    fn is_pending(&self) -> bool {
        self.admitted_job().is_none()
    }

    fn request(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<(&MediaFile, QueuedOperation), EntryReadiness> {
        match &self.state {
            EntryState::Inspecting(_) => Err(EntryReadiness::Inspecting),
            EntryState::Failed(reason) => Err(EntryReadiness::NotReady(reason.clone())),
            EntryState::Draft {
                admitted: Some(job),
                ..
            }
            | EntryState::History(job) => Err(EntryReadiness::Admitted(*job)),
            EntryState::Draft {
                editor,
                admitted: None,
            } => {
                if capabilities.is_none() {
                    return Err(EntryReadiness::NotReady(
                        "Media tools are unavailable.".to_owned(),
                    ));
                }
                if editor.active_operation == Operation::FrameCapture
                    && editor.frame_capture.pending_step.is_some()
                {
                    return Err(EntryReadiness::NotReady(
                        "Frame selection is still settling.".to_owned(),
                    ));
                }
                editor
                    .validated_request_with_reason(capabilities)
                    .map(|request| (&editor.media, request))
                    .map_err(EntryReadiness::NotReady)
            }
        }
    }
}

fn batch_error_index(error: &BatchEnqueueError) -> Option<usize> {
    match error {
        BatchEnqueueError::Item { index, .. }
        | BatchEnqueueError::DuplicateDestination { index } => Some(*index),
        BatchEnqueueError::JobIdExhausted => None,
    }
}

fn batch_error_reason(error: &BatchEnqueueError) -> String {
    match error {
        BatchEnqueueError::Item { error, .. } => error.to_string(),
        BatchEnqueueError::DuplicateDestination { .. } => {
            "Another pending entry uses this output. Choose a different destination.".to_owned()
        }
        BatchEnqueueError::JobIdExhausted => error.to_string(),
    }
}

impl QueueWorkflow {
    /// U09.3 will call this immediately before the existing scheduler Start.
    /// Admission by itself never launches a process or changes the run state.
    pub(crate) fn admit_pending(
        &mut self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<Vec<(QueueEntryId, JobId)>, EntryAdmissionError> {
        self.entries.admit(&mut self.scheduler, capabilities)
    }
}

#[cfg(test)]
mod tests;

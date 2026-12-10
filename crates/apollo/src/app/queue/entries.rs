//! Pre-admission entries, separate from executable scheduler requests.
use super::{Operation, OperationEditorState, QueueWorkflow};
use crate::{
    queue::{BatchEnqueueError, JobId, MediaQueue, QueuedOperation},
    settings::operations::OperationDefaults,
};
use ::media::{
    media::{
        batch::BatchInspectedMedia, intake::SourceIdentity, model::MediaFile,
        output::require_vacant_destination,
    },
    upscale::draft::UpscaleEncoderCapabilities,
};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct QueueEntryId(u64);

impl QueueEntryId {
    #[cfg(windows)]
    pub(crate) const fn get(self) -> u64 {
        self.0
    }
}

/// Seed captured at import, not at navigation or capability settlement.
pub(crate) struct EntrySeed {
    pub(crate) session_id: u64,
    pub(crate) operation: Operation,
    pub(crate) defaults: OperationDefaults,
    pub(crate) output_directory: Option<PathBuf>,
}

#[allow(
    dead_code,
    reason = "The Windows queue view consumes the complete pending-row projection."
)]
pub(crate) struct PendingEntryRow {
    pub(crate) id: QueueEntryId,
    pub(crate) name: String,
    pub(crate) operation: Operation,
    pub(crate) status: String,
    pub(crate) editable: bool,
}

struct QueueEntry {
    id: QueueEntryId,
    path: PathBuf,
    identity: SourceIdentity,
    state: EntryState,
}

enum EntryState {
    Inspecting(EntrySeed),
    Cancelled {
        operation: Operation,
    },
    Failed {
        reason: String,
        operation: Operation,
    },
    Draft {
        editor: Box<OperationEditorState>,
        admitted: Option<JobId>,
        overrides: OperationOverrides,
    },
}

#[derive(Clone, Copy, Default)]
struct OperationOverrides {
    audio_mix: bool,
    upscale: bool,
    remux: bool,
    audio_extract: bool,
    frame_capture: bool,
}

impl OperationOverrides {
    fn for_operation(operation: Operation) -> Self {
        let mut overrides = Self::default();
        overrides.set(operation, true);
        overrides
    }

    fn is_set(self, operation: Operation) -> bool {
        match operation {
            Operation::AudioMix => self.audio_mix,
            Operation::VideoUpscale => self.upscale,
            Operation::Remux => self.remux,
            Operation::AudioExtract => self.audio_extract,
            Operation::FrameCapture => self.frame_capture,
        }
    }

    fn set(&mut self, operation: Operation, value: bool) {
        match operation {
            Operation::AudioMix => self.audio_mix = value,
            Operation::VideoUpscale => self.upscale = value,
            Operation::Remux => self.remux = value,
            Operation::AudioExtract => self.audio_extract = value,
            Operation::FrameCapture => self.frame_capture = value,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EntryReadiness {
    Inspecting,
    NotReady(String),
    Ready,
    Admitted(JobId),
    Cancelled,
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

    /// Reuse an equivalent editable or currently inspecting entry. A failed inspection is not
    /// reused, allowing a subsequent import to retry the source.
    #[cfg(any(windows, test))]
    pub(crate) fn import_or_reuse(
        &mut self,
        path: PathBuf,
        seed: EntrySeed,
    ) -> Result<(QueueEntryId, bool), String> {
        let identity = SourceIdentity::read(&path).map_err(|error| error.to_string())?;
        if let Some(entry) = self.entries.iter().rev().find(|entry| {
            entry.identity.is_reliably_same(&identity)
                && matches!(
                    &entry.state,
                    EntryState::Inspecting(_) | EntryState::Draft { admitted: None, .. }
                )
        }) {
            return Ok((entry.id, false));
        }
        self.import(path, seed).map(|id| (id, true))
    }

    #[cfg(any(windows, test))]
    pub(crate) fn insert_ready(
        &mut self,
        identity: SourceIdentity,
        editor: OperationEditorState,
    ) -> Result<QueueEntryId, String> {
        self.insert_ready_with_overrides(identity, editor, OperationOverrides::default())
    }

    #[cfg(any(windows, test))]
    pub(crate) fn insert_ready_from_request(
        &mut self,
        identity: SourceIdentity,
        editor: OperationEditorState,
        operation: Operation,
    ) -> Result<QueueEntryId, String> {
        self.insert_ready_with_overrides(
            identity,
            editor,
            OperationOverrides::for_operation(operation),
        )
    }

    fn insert_ready_with_overrides(
        &mut self,
        identity: SourceIdentity,
        editor: OperationEditorState,
        overrides: OperationOverrides,
    ) -> Result<QueueEntryId, String> {
        let id = QueueEntryId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or("Queue entry identifiers are exhausted.")?;
        self.entries.push(QueueEntry {
            id,
            path: editor.media.path.clone(),
            identity,
            state: EntryState::Draft {
                editor: Box::new(editor),
                admitted: None,
                overrides,
            },
        });
        Ok(id)
    }

    pub(super) fn can_allocate(&self, count: usize) -> bool {
        u64::try_from(count)
            .ok()
            .is_some_and(|count| self.next_id.checked_add(count).is_some())
    }

    /// Only unscheduled entries are projected here; admitted rows come from the scheduler.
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

    #[cfg(any(windows, test))]
    pub(crate) fn path(&self, id: QueueEntryId) -> Option<&std::path::Path> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.path.as_path())
    }

    #[cfg(any(windows, test))]
    pub(crate) fn operation(&self, id: QueueEntryId) -> Option<Operation> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| match &entry.state {
                EntryState::Inspecting(seed) => seed.operation,
                EntryState::Failed { operation, .. } | EntryState::Cancelled { operation } => {
                    *operation
                }
                EntryState::Draft { editor, .. } => editor.active_operation,
            })
    }

    pub(crate) fn error(&self, id: QueueEntryId) -> Option<&str> {
        match &self.entry(id)?.state {
            EntryState::Failed { reason, .. } => Some(reason),
            _ => None,
        }
    }

    pub(crate) fn is_inspecting(&self, id: QueueEntryId) -> bool {
        self.entry(id)
            .is_some_and(|entry| matches!(&entry.state, EntryState::Inspecting(_)))
    }

    #[cfg(any(windows, test))]
    pub(crate) fn is_editable(&self, id: QueueEntryId) -> bool {
        self.entry(id)
            .is_some_and(|entry| matches!(&entry.state, EntryState::Draft { admitted: None, .. }))
    }

    pub(crate) fn contains(&self, id: QueueEntryId) -> bool {
        self.entry(id).is_some()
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
                    overrides: OperationOverrides::default(),
                }
            }
            Err(reason) => EntryState::Failed {
                reason,
                operation: seed.operation,
            },
        };
        true
    }

    pub(crate) fn editor(&self, id: QueueEntryId) -> Option<&OperationEditorState> {
        match &self.entry(id)?.state {
            EntryState::Draft { editor, .. } => Some(editor),
            _ => None,
        }
    }

    /// Transient preview/playback state may still be updated for an admitted source. The
    /// execution request remains owned by the scheduler and is never changed through this path.
    pub(crate) fn editor_any_mut(&mut self, id: QueueEntryId) -> Option<&mut OperationEditorState> {
        match &mut self.entry_mut(id)?.state {
            EntryState::Draft { editor, .. } => Some(editor),
            _ => None,
        }
    }

    pub(crate) fn editor_mut(&mut self, id: QueueEntryId) -> Option<&mut OperationEditorState> {
        match &mut self.entries.iter_mut().find(|entry| entry.id == id)?.state {
            EntryState::Draft {
                editor,
                admitted: None,
                ..
            } => Some(editor),
            _ => None,
        }
    }

    pub(crate) fn editor_user_edit_mut(
        &mut self,
        id: QueueEntryId,
    ) -> Option<&mut OperationEditorState> {
        match &mut self.entry_mut(id)?.state {
            EntryState::Draft {
                editor,
                admitted: None,
                overrides,
            } => {
                overrides.set(editor.active_operation, true);
                Some(editor)
            }
            _ => None,
        }
    }

    pub(crate) fn bulk_edit_info(&self, id: QueueEntryId) -> Option<(Operation, &MediaFile, bool)> {
        match &self.entry(id)?.state {
            EntryState::Draft {
                editor, overrides, ..
            } => Some((
                editor.active_operation,
                &editor.media,
                overrides.is_set(editor.active_operation),
            )),
            _ => None,
        }
    }

    pub(crate) fn is_overridden(&self, id: QueueEntryId, operation: Operation) -> Option<bool> {
        match &self.entry(id)?.state {
            EntryState::Draft { overrides, .. } => Some(overrides.is_set(operation)),
            _ => None,
        }
    }

    pub(crate) fn bulk_override_count(
        &self,
        ids: &[QueueEntryId],
        operation: Operation,
    ) -> Option<usize> {
        ids.iter().try_fold(0, |count, id| {
            let entry = self.entry(*id)?;
            let EntryState::Draft {
                editor,
                admitted: None,
                overrides,
            } = &entry.state
            else {
                return None;
            };
            (editor.active_operation == operation)
                .then_some(count + usize::from(overrides.is_set(operation)))
        })
    }

    pub(crate) fn apply_shared_defaults(
        &mut self,
        ids: &[QueueEntryId],
        defaults: &super::super::batch::BatchDefaults,
        replace_overrides: bool,
    ) -> Result<usize, String> {
        use super::super::batch::{apply_batch_defaults, media_supports_operation};

        let operation = defaults.operation();
        let mut unique = std::collections::HashSet::with_capacity(ids.len());
        for id in ids {
            if !unique.insert(*id) {
                return Err("The bulk edit contains a duplicate queue entry.".into());
            }
            let entry = self
                .entry(*id)
                .ok_or("A selected queue entry is no longer available.")?;
            let EntryState::Draft {
                editor,
                admitted: None,
                ..
            } = &entry.state
            else {
                return Err("A selected queue entry is no longer editable.".into());
            };
            if editor.active_operation != operation
                || !media_supports_operation(&editor.media, operation)
            {
                return Err(
                    "A selected queue entry is no longer compatible with these settings.".into(),
                );
            }
        }

        let mut applied = 0;
        for id in ids {
            let entry = self
                .entry_mut(*id)
                .expect("bulk targets were validated before applying");
            let EntryState::Draft {
                editor, overrides, ..
            } = &mut entry.state
            else {
                unreachable!("bulk targets were validated before applying");
            };
            if !replace_overrides && overrides.is_set(operation) {
                continue;
            }
            let output_directory = output_directory(editor, operation);
            apply_batch_defaults(editor, defaults);
            seed_output_directory(editor, operation, &output_directory);
            if replace_overrides {
                overrides.set(operation, false);
            }
            applied += 1;
        }
        Ok(applied)
    }

    pub(crate) fn entry_for_job(&self, job: JobId) -> Option<QueueEntryId> {
        self.entries
            .iter()
            .find(|entry| entry.admitted_job() == Some(job))
            .map(|entry| entry.id)
    }

    /// Withdraw a mapped waiting request before releasing its original draft.
    #[cfg(any(windows, test))]
    pub(super) fn withdraw_waiting(
        &mut self,
        scheduler: &mut MediaQueue,
        job: JobId,
    ) -> Option<QueueEntryId> {
        let id = self.entry_for_job(job)?;
        let EntryState::Draft { admitted, .. } = &mut self.entry_mut(id)?.state else {
            return None;
        };
        if !scheduler.remove_waiting(job) {
            return None;
        }
        *admitted = None;
        Some(id)
    }

    /// Scheduler records own execution and history. Keep the source editor read-only until
    /// its scheduler record is cleared so the workspace can continue showing the source.
    pub(super) fn reconcile_scheduler(&mut self, scheduler: &MediaQueue) {
        if self.entries.is_empty() {
            return;
        }
        let jobs: std::collections::HashSet<_> =
            scheduler.jobs().iter().map(|job| job.id()).collect();
        self.entries.retain_mut(|entry| {
            let Some(id) = entry.admitted_job() else {
                return true;
            };
            jobs.contains(&id)
        });
    }

    pub(crate) fn cancelled_ids(&self) -> impl Iterator<Item = QueueEntryId> + '_ {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.state, EntryState::Cancelled { .. }))
            .map(|entry| entry.id)
    }

    pub(crate) fn cancel_pending(&mut self, id: QueueEntryId) -> bool {
        let Some(entry) = self.entry_mut(id).filter(|entry| entry.is_pending()) else {
            return false;
        };
        let operation = match &entry.state {
            EntryState::Inspecting(seed) => seed.operation,
            EntryState::Failed { operation, .. } => *operation,
            EntryState::Draft { editor, .. } => editor.active_operation,
            EntryState::Cancelled { .. } => return false,
        };
        entry.state = EntryState::Cancelled { operation };
        true
    }

    pub(crate) fn clear_cancelled(&mut self, targets: &[QueueEntryId]) -> usize {
        let before = self.entries.len();
        self.entries.retain(|entry| {
            !matches!(entry.state, EntryState::Cancelled { .. }) || !targets.contains(&entry.id)
        });
        before - self.entries.len()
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

    #[cfg(any(windows, test))]
    pub(crate) fn duplicate(
        &mut self,
        id: QueueEntryId,
        session_id: u64,
    ) -> Result<QueueEntryId, String> {
        let entry = self.entry(id).ok_or("This job no longer exists.")?;
        let EntryState::Draft {
            editor, overrides, ..
        } = &entry.state
        else {
            return Err("Inspect the source before duplicating this job.".into());
        };
        let identity = entry.identity.clone();
        let overrides = *overrides;
        // Retain typed drafts, not preview caches, in-flight actions or editor identity.
        let mut frame_capture = crate::app::frame_capture::FrameCaptureEditorState::new(
            session_id,
            Some(identity.clone()),
            &editor.media,
        );
        frame_capture.selection = editor.frame_capture.selection.clone();
        let copy = OperationEditorState {
            session_id,
            media: editor.media.clone(),
            active_operation: editor.active_operation,
            audio_mix: editor.audio_mix.clone(),
            mix_track_policy: editor.mix_track_policy,
            mix_gain: editor.mix_gain,
            upscale: editor.upscale.clone(),
            remux: editor.remux.clone(),
            audio_extract: editor.audio_extract.clone(),
            extract_batch_track_policy: editor.extract_batch_track_policy,
            frame_capture,
            error: None,
            error_details_open: false,
        };
        self.insert_ready_with_overrides(identity, copy, overrides)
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
    #[cfg(any(windows, test))]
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

    fn entry(&self, id: QueueEntryId) -> Option<&QueueEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    fn entry_mut(&mut self, id: QueueEntryId) -> Option<&mut QueueEntry> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    fn validate_admission<'a>(
        &'a self,
        scheduler: &MediaQueue,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<Vec<AdmissionCandidate<'a>>, EntryAdmissionError> {
        validate_waiting_jobs(scheduler, capabilities)?;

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
        if let Some(error) = scheduler
            .batch_admission_errors(&requests)
            .into_iter()
            .next()
        {
            return Err(EntryAdmissionError::Batch {
                entry: batch_error_index(&error).map(|index| candidates[index].0),
                error: Box::new(error),
            });
        }
        Ok(candidates)
    }

    fn admit(
        &mut self,
        scheduler: &mut MediaQueue,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<Vec<(QueueEntryId, JobId)>, EntryAdmissionError> {
        let candidates = self.validate_admission(scheduler, capabilities)?;
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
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

pub(super) fn validate_waiting_jobs(
    scheduler: &MediaQueue,
    capabilities: Option<UpscaleEncoderCapabilities<'_>>,
) -> Result<(), EntryAdmissionError> {
    if !scheduler.can_edit() {
        return Err(EntryAdmissionError::QueueBusy);
    }
    // Retained waiting requests are part of the next Start. Validate them without
    // changing their immutable execution snapshots.
    for job in scheduler.waiting_jobs() {
        let validate = || -> Result<(), String> {
            let mut operation = job.operation().clone();
            // Every intended waiting request must be ready at explicit Start.
            // Refresh a copy; launch still resolves the encoder policy independently.
            if operation.requires_encoder_capabilities() {
                let Some(UpscaleEncoderCapabilities::Ready(caps)) = capabilities else {
                    return Err(
                        "Waiting for encoder capabilities before starting this job.".to_owned()
                    );
                };
                operation
                    .refresh_encoder_capabilities(Some(caps))
                    .map_err(|error| error.to_string())?;
            }
            MediaQueue::validate_admission(job.source_identity(), job.media(), &operation)
                .map_err(|error| error.to_string())?;
            if job.collision_policy() == ::media::media::output::OutputCollisionPolicy::Exact {
                require_vacant_destination(operation.output())
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        };
        validate().map_err(|reason| EntryAdmissionError::Waiting(job.id(), reason))?;
    }
    Ok(())
}

type AdmissionCandidate<'a> = (
    QueueEntryId,
    &'a SourceIdentity,
    &'a MediaFile,
    QueuedOperation,
);

fn output_directory(editor: &OperationEditorState, operation: Operation) -> PathBuf {
    match operation {
        Operation::AudioMix => editor.audio_mix.output_directory().to_path_buf(),
        Operation::VideoUpscale => editor.upscale.output_directory().to_path_buf(),
        Operation::Remux => editor.remux.output_directory().to_path_buf(),
        Operation::AudioExtract => editor.audio_extract.output_directory().to_path_buf(),
        Operation::FrameCapture => editor
            .frame_capture
            .selection
            .output_directory()
            .to_path_buf(),
    }
}

fn seed_output_directory(
    editor: &mut OperationEditorState,
    operation: Operation,
    directory: &std::path::Path,
) {
    match operation {
        Operation::AudioMix => editor.audio_mix.seed_output_directory(directory),
        Operation::VideoUpscale => editor.upscale.seed_output_directory(directory),
        Operation::Remux => editor.remux.seed_output_directory(directory),
        Operation::AudioExtract => editor.audio_extract.seed_output_directory(directory),
        Operation::FrameCapture => editor
            .frame_capture
            .selection
            .seed_output_directory(directory),
    }
}

impl QueueEntry {
    fn admitted_job(&self) -> Option<JobId> {
        match self.state {
            EntryState::Draft { admitted, .. } => admitted,
            _ => None,
        }
    }

    fn is_pending(&self) -> bool {
        !matches!(self.state, EntryState::Cancelled { .. }) && self.admitted_job().is_none()
    }

    fn request(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<(&MediaFile, QueuedOperation), EntryReadiness> {
        match &self.state {
            EntryState::Inspecting(_) => Err(EntryReadiness::Inspecting),
            EntryState::Cancelled { .. } => Err(EntryReadiness::Cancelled),
            EntryState::Failed { reason, .. } => Err(EntryReadiness::NotReady(reason.clone())),
            EntryState::Draft {
                admitted: Some(job),
                ..
            } => Err(EntryReadiness::Admitted(*job)),
            EntryState::Draft {
                editor,
                admitted: None,
                ..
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
    /// Read-only validation of the same set that Start admits.
    #[cfg(any(windows, test))]
    pub(crate) fn pending_start_blocker(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Option<String> {
        self.entries
            .validate_admission(&self.scheduler, capabilities)
            .err()
            .map(|error| self.admission_error_message(&error))
    }

    pub(super) fn admission_error_message(&self, error: &EntryAdmissionError) -> String {
        let pending_name = |id| {
            self.entries
                .entry(id)
                .map(|entry| {
                    entry
                        .path
                        .file_name()
                        .unwrap_or(entry.path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_else(|| "Queue entry".to_owned())
        };
        match error {
            EntryAdmissionError::QueueBusy => {
                "Wait for the current run to finish before starting again.".to_owned()
            }
            EntryAdmissionError::Entry(id, state) => {
                let reason = match state {
                    EntryReadiness::Inspecting => "File inspection is still in progress.",
                    EntryReadiness::NotReady(reason) => reason,
                    _ => "This entry is not ready to process.",
                };
                format!("{}: {reason}", pending_name(*id))
            }
            EntryAdmissionError::Waiting(id, reason) => {
                let name = self
                    .scheduler
                    .jobs()
                    .iter()
                    .find(|job| job.id() == *id)
                    .map(|job| {
                        job.media()
                            .path
                            .file_name()
                            .unwrap_or(job.media().path.as_os_str())
                            .to_string_lossy()
                            .into_owned()
                    })
                    .unwrap_or_else(|| "Waiting job".to_owned());
                format!("{name}: {reason}")
            }
            EntryAdmissionError::Batch { entry, error } => {
                let reason = batch_error_reason(error);
                entry.map_or_else(
                    || reason.clone(),
                    |id| format!("{}: {reason}", pending_name(id)),
                )
            }
        }
    }

    /// The unified Start path calls this immediately before the scheduler Start.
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

//! Pre-admission entries, separate from executable scheduler requests.
use super::{Operation, OperationEditorState, QueueWorkflow, StartBlocker, WaitingTarget};
use crate::app::editor::ProvisionalDrafts;
use crate::{
    queue::{BatchEnqueueError, JobId, MediaQueue, QueuedOperation},
    settings::operations::OperationDefaults,
};
use ::media::{
    media::{
        batch::{BatchInspectedMedia, CandidateLookup, InspectionCandidate},
        intake::SourceIdentity,
        model::MediaFile,
    },
    upscale::draft::UpscaleEncoderCapabilities,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub(super) mod admission;
mod readiness;
use readiness::{ReadinessCheck, ReadinessWorker};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QueueEntryId(u64);

impl QueueEntryId {
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Seed captured at import, not at navigation or capability settlement.
#[derive(Clone)]
pub(crate) struct EntrySeed {
    pub(crate) session_id: u64,
    pub(crate) operation: Operation,
    pub(crate) defaults: OperationDefaults,
    pub(crate) output_directory: Option<PathBuf>,
}

pub struct PendingEntryRow {
    pub id: QueueEntryId,
    pub name: String,
    pub operation: Operation,
    pub status: String,
    pub editable: bool,
    pub duplicable: bool,
    /// Shared with execution: `Application::retry_inspection` applies the same rule.
    pub retry_inspection: bool,
}

struct QueueEntry {
    id: QueueEntryId,
    path: PathBuf,
    identity: Option<SourceIdentity>,
    probe_identity: Option<SourceIdentity>,
    readiness_check: Option<ReadinessCheck>,
    state: EntryState,
    provisional: Option<Box<ProvisionalDrafts>>,
    /// The only inspection attempt allowed to settle this entry. Every retry
    /// allocates a new value, so an obsolete worker result can never apply.
    /// A draft holds an attempt only while its changed source is re-inspected.
    attempt: Option<u64>,
    /// Failure of the latest re-inspection of an established draft. It is shown
    /// only while the source still cannot be confirmed.
    inspection_error: Option<String>,
}

enum EntryState {
    Inspecting(EntrySeed),
    Cancelled {
        operation: Operation,
    },
    Failed {
        reason: String,
        seed: EntrySeed,
    },
    Draft {
        editor: Box<OperationEditorState>,
        admitted: Option<JobId>,
    },
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum EntryReadiness {
    Inspecting,
    Checking,
    NotReady(String),
    Ready,
    Admitted(JobId),
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EntryAdmissionError {
    QueueBusy,
    WorkerStopped,
    Retired,
    Entry(QueueEntryId, EntryReadiness),
    Waiting(JobId, String),
    Batch {
        entry: Option<QueueEntryId>,
        error: Box<BatchEnqueueError>,
    },
}

type CandidateIndex = HashMap<SourceIdentity, Vec<(usize, InspectionCandidate)>>;

#[derive(Default)]
pub(crate) struct QueueEntries {
    entries: Vec<QueueEntry>,
    candidates: Option<Arc<Mutex<CandidateIndex>>>,
    next_id: u64,
    readiness_worker: ReadinessWorker,
    next_attempt: u64,
    pub(super) admission_revision: u64,
    pub(super) readiness_revision: u64,
    merged: Vec<(QueueEntryId, QueueEntryId)>,
}

impl QueueEntries {
    fn revise_admission(&mut self) {
        self.candidates = None;
        self.bump_revision();
    }

    fn bump_revision(&mut self) {
        self.admission_revision = self
            .admission_revision
            .checked_add(1)
            .expect("entry revision exhausted");
    }

    fn allocate_attempt(&mut self) -> u64 {
        let attempt = self.next_attempt;
        self.next_attempt = attempt
            .checked_add(1)
            .expect("inspection attempt identifiers exhausted");
        attempt
    }

    pub(crate) fn import(
        &mut self,
        path: PathBuf,
        seed: EntrySeed,
    ) -> Result<QueueEntryId, String> {
        let id = QueueEntryId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or("Queue entry identifiers are exhausted.")?;
        let attempt = self.allocate_attempt();
        self.revise_admission();
        self.entries.push(QueueEntry {
            id,
            provisional: Some(Box::new(ProvisionalDrafts::new(&path, seed.defaults))),
            path,
            identity: None,
            probe_identity: None,
            readiness_check: None,
            state: EntryState::Inspecting(seed),
            attempt: Some(attempt),
            inspection_error: None,
        });
        Ok(id)
    }

    /// Lexical equality is safe for pending requests only. Ready entries must
    /// be checked by the inspection worker before they can be reused.
    pub(crate) fn import_or_reuse(
        &mut self,
        path: PathBuf,
        seed: EntrySeed,
    ) -> Result<(QueueEntryId, bool), String> {
        if let Some((id, failed)) = self.entries.iter().rev().find_map(|entry| {
            (entry.path == path).then_some(())?;
            match &entry.state {
                EntryState::Inspecting(_) => Some((entry.id, false)),
                EntryState::Failed { .. } => Some((entry.id, true)),
                _ => None,
            }
        }) {
            // Reopening a failed path is the same in-place retry as Retry inspection.
            return Ok((id, failed && self.begin_inspection(id).is_some()));
        }
        self.import(path, seed).map(|id| (id, true))
    }

    /// Recovery applies to a failed inspection, or to an unadmitted draft whose
    /// source could not be confirmed. Never to admitted work or finished jobs.
    pub(crate) fn can_retry_inspection(&self, id: QueueEntryId) -> bool {
        self.entry(id).is_some_and(QueueEntry::can_retry_inspection)
    }

    /// Start a fresh attempt on the same entry, session and drafts. Returns the
    /// path for the inspection owner; a second request while one is pending is
    /// not eligible and returns None.
    pub(crate) fn begin_inspection(&mut self, id: QueueEntryId) -> Option<PathBuf> {
        if !self.can_retry_inspection(id) {
            return None;
        }
        let attempt = self.allocate_attempt();
        let entry = self.entry_mut(id)?;
        if let EntryState::Failed { seed, .. } = &entry.state {
            entry.state = EntryState::Inspecting(seed.clone());
        }
        entry.attempt = Some(attempt);
        entry.inspection_error = None;
        entry.readiness_check = None;
        let path = entry.path.clone();
        self.revise_admission();
        Some(path)
    }

    /// The current attempt for an entry still waiting on inspection.
    pub(super) fn inspection_attempt(&self, id: QueueEntryId) -> Option<u64> {
        let entry = self.entry(id)?;
        match &entry.state {
            EntryState::Inspecting(_) | EntryState::Draft { admitted: None, .. } => entry.attempt,
            _ => None,
        }
    }

    pub(crate) fn is_reinspecting(&self, id: QueueEntryId) -> bool {
        self.entry(id).is_some_and(|entry| {
            entry.attempt.is_some() && matches!(&entry.state, EntryState::Draft { .. })
        })
    }

    fn candidate_index(&mut self) -> &Arc<Mutex<CandidateIndex>> {
        self.candidates.get_or_insert_with(|| {
            let mut index = HashMap::new();
            for (position, entry) in self.entries.iter().enumerate() {
                entry.index_candidate(position, &mut index);
            }
            Arc::new(Mutex::new(index))
        })
    }

    pub(super) fn reusable_candidates(&mut self) -> CandidateLookup {
        let index = self.candidate_index().clone();
        Box::new(move |identity| {
            let index = index.lock().unwrap_or_else(|error| error.into_inner());
            index
                .get(identity)
                .into_iter()
                .flatten()
                .map(|(_, candidate)| candidate.clone())
                .collect()
        })
    }

    pub(super) fn has_new_reuse_candidate(
        &mut self,
        identity: &SourceIdentity,
        checked: &[u64],
        probe_identity: Option<&SourceIdentity>,
    ) -> bool {
        let Some(probe_identity) = probe_identity else {
            return false;
        };
        let index = self
            .candidate_index()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        index
            .get(identity)
            .into_iter()
            .flatten()
            .any(|(_, candidate)| {
                !checked.contains(&candidate.entry)
                    && candidate.probe_identity.is_reliably_same(probe_identity)
                    && candidate.identity.is_reliably_same(identity)
            })
    }

    pub(super) fn output_seed(&self, id: QueueEntryId) -> Option<PathBuf> {
        match &self.entry(id)?.state {
            EntryState::Inspecting(seed) => seed.output_directory.clone(),
            _ => None,
        }
    }

    pub(in crate::app) fn record_probe_identity(
        &mut self,
        id: QueueEntryId,
        identity: Option<SourceIdentity>,
    ) {
        if let Some(entry) = self.entry_mut(id) {
            entry.probe_identity = identity;
            self.candidates = None;
        }
    }

    /// Only a worker-verified identity may merge a provisional entry. Never
    /// replace an established draft, its session, or an admitted request.
    pub(in crate::app) fn merge_inspection(
        &mut self,
        id: QueueEntryId,
        retained: u64,
        identity: &SourceIdentity,
        output_directory: Option<PathBuf>,
    ) -> bool {
        if !self.is_inspecting(id) {
            return false;
        }
        let Some(existing) = self
            .entries
            .iter()
            .rev()
            .find(|entry| {
                entry.id.get() == retained
                    && matches!(&entry.state, EntryState::Draft { admitted: None, .. })
                    && entry.attempt.is_none()
                    && entry
                        .identity
                        .as_ref()
                        .is_some_and(|other| other.is_reliably_same(identity))
            })
            .map(|entry| entry.id)
        else {
            return false;
        };
        // An explicitly edited provisional draft is a separate intent. Reuse
        // the verified media, not the other entry's settings or session.
        if self.entry(id).is_some_and(|entry| {
            let EntryState::Inspecting(seed) = &entry.state else {
                return false;
            };
            entry
                .provisional
                .as_deref()
                .is_some_and(|drafts| *drafts != ProvisionalDrafts::new(&entry.path, seed.defaults))
        }) {
            let mut media = self
                .editor(existing)
                .expect("retained draft exists")
                .media
                .clone();
            media.path = self.path(id).expect("provisional exists").to_path_buf();
            let probe_identity = self
                .entry(existing)
                .and_then(|entry| entry.probe_identity.clone());
            return self.settle_with_output(
                id,
                Ok(BatchInspectedMedia {
                    media,
                    source_identity: identity.clone(),
                }),
                output_directory,
                probe_identity,
            );
        }
        // If a later import established the draft first, retain that editor but
        // keep the earliest occurrence's queue position. An older established
        // draft is never reordered by a later reimport.
        let provisional_index = self
            .entries
            .iter()
            .position(|entry| entry.id == id)
            .expect("provisional exists");
        let retained_index = self
            .entries
            .iter()
            .position(|entry| entry.id == existing)
            .expect("retained draft exists");
        if existing.get() > id.get() && provisional_index < retained_index {
            let retained = self.entries.remove(retained_index);
            self.entries[provisional_index] = retained;
            self.revise_admission();
        } else {
            self.remove_pending(id);
        }
        self.retry_readiness(existing);
        self.merged.push((id, existing));
        true
    }

    pub(in crate::app) fn take_merges(&mut self) -> Vec<(QueueEntryId, QueueEntryId)> {
        std::mem::take(&mut self.merged)
    }

    pub(crate) fn insert_ready(
        &mut self,
        identity: SourceIdentity,
        editor: OperationEditorState,
    ) -> Result<QueueEntryId, String> {
        let id = QueueEntryId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or("Queue entry identifiers are exhausted.")?;
        let entry = QueueEntry {
            id,
            provisional: None,
            path: editor.media.path.clone(),
            identity: Some(identity),
            probe_identity: None,
            readiness_check: None,
            state: EntryState::Draft {
                editor: Box::new(editor),
                admitted: None,
            },
            attempt: None,
            inspection_error: None,
        };
        self.revise_admission();
        self.entries.push(entry);
        Ok(id)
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

    pub(crate) fn path(&self, id: QueueEntryId) -> Option<&std::path::Path> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.path.as_path())
    }

    pub(in crate::app) fn session_id(&self, id: QueueEntryId) -> Option<u64> {
        match &self.entry(id)?.state {
            EntryState::Inspecting(seed) | EntryState::Failed { seed, .. } => Some(seed.session_id),
            EntryState::Draft { editor, .. } => Some(editor.session_id),
            _ => None,
        }
    }

    pub fn operation(&self, id: QueueEntryId) -> Option<Operation> {
        self.entry(id).map(QueueEntry::operation)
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

    pub(crate) fn is_editable(&self, id: QueueEntryId) -> bool {
        self.entry(id).is_some_and(QueueEntry::is_editable)
    }

    pub(crate) fn can_edit(&self, id: QueueEntryId) -> bool {
        self.is_editable(id)
            || self
                .entry(id)
                .is_some_and(|entry| entry.provisional.is_some())
    }

    pub(crate) fn select_operation(&mut self, id: QueueEntryId, operation: Operation) -> bool {
        if let Some(editor) = self.editor_mut(id) {
            editor.active_operation = operation;
            return true;
        }
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        match &mut entry.state {
            EntryState::Inspecting(seed) | EntryState::Failed { seed, .. } => {
                seed.operation = operation;
                if let Some(drafts) = &mut entry.provisional {
                    drafts.operation_changed = true;
                }
                self.revise_admission();
                true
            }
            _ => false,
        }
    }
    /// The same session owns the typed draft before and after inspection.
    pub(crate) fn operation_draft<T>(
        &self,
        id: QueueEntryId,
        ready: impl FnOnce(&OperationEditorState) -> &T,
        pending: impl FnOnce(&ProvisionalDrafts) -> &T,
    ) -> Option<(u64, Option<&MediaFile>, &T)> {
        let entry = self.entry(id)?;
        match &entry.state {
            EntryState::Draft { editor, .. } => {
                Some((editor.session_id, Some(&editor.media), ready(editor)))
            }
            EntryState::Inspecting(seed) | EntryState::Failed { seed, .. } => {
                Some((seed.session_id, None, pending(entry.provisional.as_ref()?)))
            }
            _ => None,
        }
    }

    pub(crate) fn operation_draft_mut<T>(
        &mut self,
        id: QueueEntryId,
        ready: impl FnOnce(&mut OperationEditorState) -> (&MediaFile, &mut T),
        pending: impl FnOnce(&mut ProvisionalDrafts) -> &mut T,
    ) -> Option<(Option<&MediaFile>, &mut T)> {
        self.revise_pending_draft(id);
        let entry = self.entry_mut(id)?;
        match &mut entry.state {
            EntryState::Draft {
                editor,
                admitted: None,
            } => {
                editor.error = None;
                editor.error_details_open = false;
                // Destructure through a field projection without borrowing the entire editor.
                let (media, draft) = ready(editor);
                Some((Some(media), draft))
            }
            EntryState::Inspecting(_) | EntryState::Failed { .. } => {
                let drafts = entry.provisional.as_mut()?;
                Some((None, pending(drafts)))
            }
            _ => None,
        }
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
        let output = self.output_seed(id);
        self.settle_with_output(id, result, output, None)
    }

    pub(super) fn settle_with_output(
        &mut self,
        id: QueueEntryId,
        result: Result<BatchInspectedMedia, String>,
        output_directory: Option<PathBuf>,
        probe_identity: Option<SourceIdentity>,
    ) -> bool {
        let Some((position, entry)) = self
            .entries
            .iter_mut()
            .enumerate()
            .find(|(_, entry)| entry.id == id)
        else {
            return false;
        };
        if let EntryState::Draft {
            editor,
            admitted: None,
        } = &mut entry.state
        {
            if entry.attempt.take().is_none() {
                return false;
            }
            // Keep the draft, its session and edits. Only metadata-bound
            // selections are reconciled against the newly inspected streams.
            match result {
                Ok(inspected) => {
                    editor.reconcile_media(inspected.media, &inspected.source_identity);
                    entry.identity = Some(inspected.source_identity);
                    entry.probe_identity = probe_identity;
                }
                Err(reason) => entry.inspection_error = Some(reason),
            }
            entry.readiness_check = None;
            self.revise_admission();
            return true;
        }
        let EntryState::Inspecting(seed) = &entry.state else {
            return false;
        };
        entry.attempt = None;
        entry.state = match result {
            Ok(inspected) => {
                let identity = inspected.source_identity;
                let drafts = entry
                    .provisional
                    .take()
                    .expect("inspecting entry owns its drafts");
                let mut editor = OperationEditorState::from_provisional(
                    seed.session_id,
                    Some(identity.clone()),
                    inspected.media,
                    seed.operation,
                    seed.defaults,
                    *drafts,
                );
                entry.identity = Some(identity);
                entry.probe_identity = probe_identity;
                if let Some(directory) = &output_directory {
                    editor.seed_output_directory(directory);
                }
                EntryState::Draft {
                    editor: Box::new(editor),
                    admitted: None,
                }
            }
            Err(reason) => EntryState::Failed {
                reason,
                seed: seed.clone(),
            },
        };
        // First settlement only adds a candidate. Preserve queue order even
        // when the second inspection slot finishes ahead of the first.
        if let Some(index) = &self.candidates {
            entry.index_candidate(
                position,
                &mut index.lock().unwrap_or_else(|error| error.into_inner()),
            );
        }
        self.bump_revision();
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

    /// Explicit edits retire an in-flight snapshot even if a later edit restores
    /// identical settings. Transient preview/render mutations use editor_any_mut.
    pub(in crate::app) fn revise_pending_draft(&mut self, id: QueueEntryId) {
        if self.is_editable(id) {
            self.revise_admission();
        }
    }

    pub(crate) fn editor_mut(&mut self, id: QueueEntryId) -> Option<&mut OperationEditorState> {
        self.revise_pending_draft(id);
        match &mut self.entries.iter_mut().find(|entry| entry.id == id)?.state {
            EntryState::Draft {
                editor,
                admitted: None,
                ..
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

    /// Withdraw a mapped waiting request before releasing its original draft.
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
        self.entry_mut(id)?.readiness_check = None;
        self.revise_admission();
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
        let before = self.entries.len();
        self.entries.retain_mut(|entry| {
            let Some(id) = entry.admitted_job() else {
                return true;
            };
            jobs.contains(&id)
        });
        if before != self.entries.len() {
            self.revise_admission();
        }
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
            EntryState::Inspecting(seed) | EntryState::Failed { seed, .. } => seed.operation,
            EntryState::Draft { editor, .. } => editor.active_operation,
            EntryState::Cancelled { .. } => return false,
        };
        entry.state = EntryState::Cancelled { operation };
        entry.provisional = None;
        entry.readiness_check = None;
        self.revise_admission();
        true
    }

    pub(crate) fn clear_cancelled(&mut self, targets: &[QueueEntryId]) -> usize {
        let before = self.entries.len();
        self.entries.retain(|entry| {
            !matches!(entry.state, EntryState::Cancelled { .. }) || !targets.contains(&entry.id)
        });
        let removed = before - self.entries.len();
        if removed > 0 {
            self.revise_admission();
        }
        removed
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
        self.revise_admission();
        true
    }

    pub(crate) fn duplicate(
        &mut self,
        id: QueueEntryId,
        session_id: u64,
    ) -> Result<QueueEntryId, String> {
        let entry = self.entry(id).ok_or("This job no longer exists.")?;
        let EntryState::Draft { editor, .. } = &entry.state else {
            return Err("Inspect the source before duplicating this job.".into());
        };
        let identity = entry
            .identity
            .clone()
            .expect("draft has inspected identity");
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
            upscale: editor.upscale.clone(),
            remux: editor.remux.clone(),
            audio_extract: editor.audio_extract.clone(),
            frame_capture,
            error: None,
            error_details_open: false,
        };
        let probe_identity = entry.probe_identity.clone();
        let duplicate = self.insert_ready(identity, copy)?;
        self.record_probe_identity(duplicate, probe_identity);
        Ok(duplicate)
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
        self.revise_admission();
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
                    candidates.push((readiness.len(), media, request));
                    EntryReadiness::Ready
                }
                Err(state) => state,
            };
            readiness.push((entry.id, state));
        }
        let requests = candidates
            .iter()
            .map(|(row, media, request)| {
                let entry = &self.entries[*row];
                (
                    *media,
                    request,
                    entry.canonical_destination(request.output()),
                )
            })
            .collect::<Vec<_>>();
        let reservations = self
            .entries
            .iter()
            .filter_map(|entry| {
                let job = entry.admitted_job()?;
                let EntryState::Draft { editor, .. } = &entry.state else {
                    return None;
                };
                let output = editor.output_path();
                Some((job, output.clone(), entry.canonical_destination(&output)?))
            })
            .collect::<Vec<_>>();
        for error in scheduler.batch_readiness_errors(&requests, &reservations) {
            if let Some(index) = batch_error_index(&error) {
                readiness[candidates[index].0].1 =
                    EntryReadiness::NotReady(batch_error_reason(&error));
            }
        }
        for (row_index, _, request) in candidates {
            if readiness[row_index].1 == EntryReadiness::Ready {
                readiness[row_index].1 =
                    self.entries[row_index].filesystem_readiness(request.output());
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
}

impl QueueEntry {
    fn index_candidate(&self, position: usize, index: &mut CandidateIndex) {
        let (Some(identity), Some(probe_identity)) = (&self.identity, &self.probe_identity) else {
            return;
        };
        if !self.is_editable() || self.attempt.is_some() {
            return;
        }
        let bucket = index.entry(identity.clone()).or_default();
        let offset = bucket.partition_point(|(row, _)| *row < position);
        bucket.insert(
            offset,
            (
                position,
                InspectionCandidate {
                    entry: self.id.get(),
                    path: self.path.clone(),
                    identity: identity.clone(),
                    probe_identity: probe_identity.clone(),
                },
            ),
        );
    }
    fn can_retry_inspection(&self) -> bool {
        match &self.state {
            EntryState::Failed { .. } => true,
            EntryState::Draft { admitted: None, .. } => {
                self.attempt.is_none() && self.source_unconfirmed()
            }
            _ => false,
        }
    }
    fn operation(&self) -> Operation {
        match &self.state {
            EntryState::Inspecting(seed) | EntryState::Failed { seed, .. } => seed.operation,
            EntryState::Cancelled { operation } => *operation,
            EntryState::Draft { editor, .. } => editor.active_operation,
        }
    }
    fn is_editable(&self) -> bool {
        matches!(&self.state, EntryState::Draft { admitted: None, .. })
    }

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
            EntryState::Draft { admitted: None, .. } if self.attempt.is_some() => {
                Err(EntryReadiness::Inspecting)
            }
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
                    return Err(EntryReadiness::Checking);
                }
                editor
                    .validated_request_with_reason(capabilities)
                    .map_err(EntryReadiness::NotReady)?
                    .map(|request| (&editor.media, request))
                    .ok_or(EntryReadiness::Checking)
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
    pub(crate) fn pending_start_blocker(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Option<StartBlocker> {
        self.readiness_projection(capabilities).blocker.clone()
    }

    pub(super) fn readiness_projection(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> std::cell::Ref<'_, super::ReadinessProjection> {
        let revision = self.projection_revision(capabilities);
        let stale = self
            .readiness_projection
            .borrow()
            .as_ref()
            .is_none_or(|cached| cached.revision != revision);
        if stale {
            let readiness = self.entries.readiness(&self.scheduler, capabilities);
            let blocker = self.project_start_blocker(&readiness, capabilities);
            *self.readiness_projection.borrow_mut() = Some(super::ReadinessProjection {
                revision,
                readiness,
                blocker,
            });
        }
        std::cell::Ref::map(self.readiness_projection.borrow(), |cached| {
            cached.as_ref().expect("readiness projection populated")
        })
    }

    fn project_start_blocker(
        &self,
        readiness: &[(QueueEntryId, EntryReadiness)],
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Option<StartBlocker> {
        let mut checking = 0;
        let mut attention = 0;
        let mut first = None;
        for job in self.scheduler.waiting_jobs() {
            let mut operation = job.operation().clone();
            let encoder = if operation.requires_encoder_capabilities() {
                let Some(UpscaleEncoderCapabilities::Ready(caps)) = capabilities else {
                    checking += 1;
                    continue;
                };
                operation
                    .refresh_encoder_capabilities(Some(caps))
                    .map_err(|error| error.to_string())
            } else {
                Ok(())
            };
            if let Err(reason) = encoder
                .and_then(|_| {
                    operation
                        .validate(job.media())
                        .map_err(|error| error.to_string())
                })
                .and_then(|_| {
                    ::media::media::output::validate_output_path(operation.output())
                        .map_err(|error| error.to_string())
                })
            {
                attention += 1;
                first.get_or_insert_with(|| {
                    (
                        WaitingTarget::Admitted(job.id()),
                        EntryAdmissionError::Waiting(job.id(), reason),
                    )
                });
            }
        }
        for (id, state) in readiness {
            match state {
                EntryReadiness::Inspecting | EntryReadiness::Checking => checking += 1,
                EntryReadiness::NotReady(_) => {
                    attention += 1;
                    first.get_or_insert_with(|| {
                        (
                            WaitingTarget::Pending(*id),
                            EntryAdmissionError::Entry(*id, state.clone()),
                        )
                    });
                }
                EntryReadiness::Ready | EntryReadiness::Admitted(_) | EntryReadiness::Cancelled => {
                }
            }
        }
        let (first_fix, reason) = match first {
            Some((target, error)) => (Some(target), self.admission_error_message(&error)),
            None if checking == 0 => return None,
            None if checking == 1 => (None, "Checking 1 file".to_owned()),
            None => (None, format!("Checking {checking} files")),
        };
        Some(StartBlocker {
            first_fix,
            reason,
            attention,
            checking,
        })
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
            EntryAdmissionError::Retired => "Queue validation was cancelled.".into(),
            EntryAdmissionError::WorkerStopped => {
                "Queue validation stopped unexpectedly. Try Start again.".into()
            }
            EntryAdmissionError::QueueBusy => {
                "Wait for the current run to finish before starting again.".to_owned()
            }
            EntryAdmissionError::Entry(id, state) => {
                let reason = match state {
                    EntryReadiness::Inspecting => "File inspection is still in progress.",
                    EntryReadiness::Checking => "Source and output availability is being checked.",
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

    /// Synchronous fixture convenience only; production Start uses the worker.
    #[cfg(test)]
    pub(crate) fn admit_pending(
        &mut self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<Vec<(QueueEntryId, JobId)>, EntryAdmissionError> {
        let snapshot = admission::Snapshot::capture(self, capabilities)?;
        snapshot.validate(&std::sync::atomic::AtomicBool::new(false))?;
        snapshot.commit(self)
    }
}

#[cfg(test)]
mod tests;

impl QueueWorkflow {
    pub fn cancelled_entry_rows(&self) -> Vec<PendingEntryRow> {
        self.entries
            .entries
            .iter()
            .filter_map(|entry| {
                let EntryState::Cancelled { operation } = entry.state else {
                    return None;
                };
                let path = &entry.path;
                let id = entry.id;
                Some(PendingEntryRow {
                    id,
                    name: path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                    operation: operation,
                    status: "Cancelled".into(),
                    editable: false,
                    duplicable: false,
                    retry_inspection: false,
                })
            })
            .collect()
    }

    pub(super) fn pending_rows_from_readiness(
        &self,
        readiness: &[(QueueEntryId, EntryReadiness)],
    ) -> Vec<PendingEntryRow> {
        readiness
            .iter()
            .zip(&self.entries.entries)
            .filter_map(|((id, readiness), entry)| {
                debug_assert_eq!(*id, entry.id);
                let path = &entry.path;
                let status = match readiness {
                    EntryReadiness::Inspecting
                        if self
                            .inspection
                            .as_ref()
                            .is_some_and(|session| session.tools.is_none()) =>
                    {
                        "Waiting for media tools".to_owned()
                    }
                    EntryReadiness::Inspecting => "Inspecting".to_owned(),
                    EntryReadiness::Checking => "Checking".to_owned(),
                    EntryReadiness::Ready => "Ready".to_owned(),
                    EntryReadiness::NotReady(reason) => format!("Not ready · {reason}"),
                    EntryReadiness::Admitted(_) | EntryReadiness::Cancelled => {
                        return None;
                    }
                };
                Some(PendingEntryRow {
                    id: *id,
                    name: path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                    operation: entry.operation(),
                    status,
                    editable: entry.is_editable() || entry.provisional.is_some(),
                    duplicable: entry.is_editable(),
                    retry_inspection: entry.can_retry_inspection(),
                })
            })
            .collect()
    }
}

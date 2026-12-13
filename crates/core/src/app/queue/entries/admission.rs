//! One authoritative Start transaction. The worker owns only immutable requests;
//! the foreground owns queue insertion, run state and retirement.
use super::{EntryAdmissionError, EntryState, QueueEntryId, QueueWorkflow, batch_error_index};
use crate::queue::{
    JobId, MediaQueue, QueueEnqueueError, QueuedJob, QueuedOperation, execution::same_destination,
};
use ::media::{
    media::{
        intake::SourceIdentity,
        model::MediaFile,
        output::{
            OutputCollisionPolicy, normalized_output_destination, require_vacant_destination,
        },
        process::{MediaProcessEvent, MediaProcessWake},
    },
    upscale::draft::UpscaleEncoderCapabilities,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};

#[derive(PartialEq, Eq)]
struct Candidate {
    id: QueueEntryId,
    identity: SourceIdentity,
    media: MediaFile,
    operation: QueuedOperation,
}

#[derive(PartialEq, Eq)]
pub(in crate::app::queue) struct Snapshot {
    entry_revision: u64,
    scheduler_revision: u64,
    waiting: Vec<(QueuedJob, QueuedOperation)>,
    candidates: Vec<Candidate>,
}

impl Snapshot {
    pub(in crate::app::queue) fn capture(
        queue: &QueueWorkflow,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<Self, EntryAdmissionError> {
        if !queue.scheduler.can_edit() {
            return Err(EntryAdmissionError::QueueBusy);
        }
        let waiting = queue
            .scheduler
            .waiting_jobs()
            .map(|job| {
                let mut operation = job.operation().clone();
                if operation.requires_encoder_capabilities() {
                    let Some(UpscaleEncoderCapabilities::Ready(caps)) = capabilities else {
                        return Err(EntryAdmissionError::Waiting(
                            job.id(),
                            "Waiting for encoder capabilities before starting this job.".into(),
                        ));
                    };
                    operation
                        .refresh_encoder_capabilities(Some(caps))
                        .map_err(|error| {
                            EntryAdmissionError::Waiting(job.id(), error.to_string())
                        })?;
                }
                Ok((job.clone(), operation))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let candidates = queue
            .entries
            .entries
            .iter()
            .filter(|entry| entry.is_pending())
            .map(|entry| {
                let (media, operation) = entry
                    .request(capabilities)
                    .map_err(|reason| EntryAdmissionError::Entry(entry.id, reason))?;
                Ok(Candidate {
                    id: entry.id,
                    identity: entry
                        .identity
                        .clone()
                        .expect("draft has inspected identity"),
                    media: media.clone(),
                    operation,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            entry_revision: queue.entries.admission_revision,
            scheduler_revision: queue.scheduler.admission_revision(),
            waiting,
            candidates,
        })
    }

    fn requests(&self) -> Vec<(&SourceIdentity, &MediaFile, &QueuedOperation)> {
        self.candidates
            .iter()
            .map(|candidate| (&candidate.identity, &candidate.media, &candidate.operation))
            .collect()
    }

    pub(in crate::app::queue) fn matches_current(
        &self,
        queue: &QueueWorkflow,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> bool {
        self.entry_revision == queue.entries.admission_revision
            && self.scheduler_revision == queue.scheduler.admission_revision()
            && Self::capture(queue, capabilities).ok().as_ref() == Some(self)
    }

    pub(in crate::app::queue) fn validate(
        &self,
        cancelled: &AtomicBool,
    ) -> Result<(), EntryAdmissionError> {
        let check_cancelled = || {
            if cancelled.load(Ordering::Acquire) {
                Err(EntryAdmissionError::Retired)
            } else {
                Ok(())
            }
        };
        let mut reserved: Vec<(JobId, std::path::PathBuf)> = Vec::with_capacity(self.waiting.len());
        for (job, operation) in &self.waiting {
            check_cancelled()?;
            let validate = || -> Result<_, String> {
                MediaQueue::validate_admission(job.source_identity(), job.media(), operation)
                    .map_err(|error| error.to_string())?;
                if job.collision_policy() == OutputCollisionPolicy::Exact {
                    require_vacant_destination(operation.output())
                        .map_err(|error| error.to_string())?;
                }
                let destination = normalized_output_destination(operation.output())
                    .map_err(|error| error.to_string())?;
                // Ordinary numbered jobs may share a requested name. An exact retry
                // reservation must remain exclusive even if parent aliases changed.
                for ((other_id, other_path), (other, _)) in reserved.iter().zip(&self.waiting) {
                    if (job.collision_policy() == OutputCollisionPolicy::Exact
                        || other.collision_policy() == OutputCollisionPolicy::Exact)
                        && same_destination(&destination, other_path)
                    {
                        return Err(QueueEnqueueError::DestinationReserved(*other_id).to_string());
                    }
                }
                Ok(destination)
            };
            let destination =
                validate().map_err(|reason| EntryAdmissionError::Waiting(job.id(), reason))?;
            reserved.push((job.id(), destination));
        }
        let mut destinations = Vec::with_capacity(self.candidates.len());
        for (index, item) in self.requests().into_iter().enumerate() {
            check_cancelled()?;
            let destination =
                MediaQueue::validate_batch_item(index, item, &reserved, &destinations).map_err(
                    |error| EntryAdmissionError::Batch {
                        entry: batch_error_index(&error).map(|index| self.candidates[index].id),
                        error: Box::new(error),
                    },
                )?;
            destinations.push(destination);
        }
        check_cancelled()
    }

    /// The caller must compare the current snapshot (including revisions) first.
    pub(in crate::app::queue) fn commit(
        &self,
        queue: &mut QueueWorkflow,
    ) -> Result<Vec<(QueueEntryId, JobId)>, EntryAdmissionError> {
        let jobs = queue
            .scheduler
            .append_prevalidated_batch(&self.requests())
            .map_err(|error| EntryAdmissionError::Batch {
                entry: batch_error_index(&error).map(|index| self.candidates[index].id),
                error: Box::new(error),
            })?;
        let admitted: Vec<_> = self
            .candidates
            .iter()
            .map(|candidate| candidate.id)
            .zip(jobs)
            .collect();
        // The snapshot was matched before insertion, and no fallible work follows it.
        for (entry, (_, job)) in queue
            .entries
            .entries
            .iter_mut()
            .filter(|entry| entry.is_pending())
            .zip(&admitted)
        {
            let EntryState::Draft { admitted, .. } = &mut entry.state else {
                unreachable!("validated draft")
            };
            *admitted = Some(*job);
        }
        if !admitted.is_empty() {
            queue.entries.revise_admission();
        }
        Ok(admitted)
    }
}

struct ActiveAdmission {
    snapshot: Option<Arc<Snapshot>>, // None retires this attempt without freeing the worker slot.
    cancelled: Arc<AtomicBool>,
    completion: Receiver<Result<(), EntryAdmissionError>>,
}

#[derive(Default)]
pub(in crate::app::queue) struct AdmissionWorker {
    active: Option<ActiveAdmission>,
}

pub(in crate::app::queue) enum Settlement {
    Retired,
    Validated(Arc<Snapshot>, Result<(), EntryAdmissionError>),
}

impl Drop for AdmissionWorker {
    fn drop(&mut self) {
        // Unexpected owner disposal must also stop subsequent filesystem checks.
        // The worker owns no child or staging output, and Drop never waits for I/O.
        self.retire();
    }
}

impl AdmissionWorker {
    pub(in crate::app::queue) fn active(&self) -> bool {
        self.active.is_some()
    }
    pub(in crate::app::queue) fn retired(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.snapshot.is_none())
    }
    pub(in crate::app::queue) fn retire(&mut self) -> bool {
        self.active.as_mut().is_some_and(|active| {
            active.cancelled.store(true, Ordering::Release);
            active.snapshot.take().is_some()
        })
    }

    pub(in crate::app::queue) fn start(
        &mut self,
        snapshot: Snapshot,
        wake: MediaProcessWake,
    ) -> std::io::Result<()> {
        self.start_with(snapshot, wake, Snapshot::validate)
    }

    pub(in crate::app::queue) fn start_with(
        &mut self,
        snapshot: Snapshot,
        wake: MediaProcessWake,
        validate: impl FnOnce(&Snapshot, &AtomicBool) -> Result<(), EntryAdmissionError>
        + Send
        + 'static,
    ) -> std::io::Result<()> {
        debug_assert!(!self.active());
        let snapshot = Arc::new(snapshot);
        let request = Arc::clone(&snapshot);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let (sender, completion) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("apollo-admission".into())
            .spawn(move || {
                // On panic the sender disconnects, which is also a terminal failure.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    validate(&request, &worker_cancelled)
                }));
                drop(request);
                if let Ok(result) = result {
                    let _ = sender.send(result);
                }
                drop(sender);
                wake.notify(MediaProcessEvent::Terminal);
            })?;
        self.active = Some(ActiveAdmission {
            snapshot: Some(snapshot),
            cancelled,
            completion,
        });
        Ok(())
    }

    pub(in crate::app::queue) fn poll(&mut self) -> Option<Settlement> {
        let active = self.active.as_mut()?;
        let result = match active.completion.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(EntryAdmissionError::WorkerStopped),
        };
        let snapshot = self.active.take()?.snapshot;
        Some(match snapshot {
            Some(snapshot) => Settlement::Validated(snapshot, result),
            None => Settlement::Retired,
        })
    }
}

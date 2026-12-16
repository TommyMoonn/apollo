//! Advisory filesystem evidence. One in-flight check; newer keys replace pending work.
use super::{EntryReadiness, EntryState, QueueEntries, QueueEntry, QueueEntryId};
use ::media::media::{intake::SourceIdentity, output::preflight_output_parent};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReadinessKey {
    input: PathBuf,
    parent: PathBuf,
}

fn output_parent(output: &Path) -> &Path {
    output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Source failures can be recovered by inspecting the file again; output
/// failures need a different destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ReadinessFailure {
    Source(String),
    Output(String),
}

impl ReadinessFailure {
    fn reason(&self) -> &str {
        match self {
            Self::Source(reason) | Self::Output(reason) => reason,
        }
    }
}

type ReadinessResult = Result<PathBuf, ReadinessFailure>;

pub(super) struct ReadinessCheck {
    key: ReadinessKey,
    revision: u64,
    result: Option<ReadinessResult>,
}

struct Request {
    entry: QueueEntryId,
    revision: u64,
    key: ReadinessKey,
    identity: SourceIdentity,
}

impl Request {
    fn validate(&self) -> ReadinessResult {
        let current = SourceIdentity::read(&self.key.input)
            .map_err(|error| ReadinessFailure::Source(format!("Source unavailable: {error}")))?;
        if !self.identity.is_reliably_same(&current) {
            return Err(ReadinessFailure::Source(
                "Source changed after inspection.".into(),
            ));
        }
        preflight_output_parent(&self.key.parent).map_err(|error| {
            ReadinessFailure::Output(format!(
                "Output folder: {error}. Choose an available folder."
            ))
        })
    }
}

struct ActiveCheck {
    entry: QueueEntryId,
    revision: u64,
    completion: Receiver<ReadinessResult>,
}

#[derive(Default)]
pub(super) struct ReadinessWorker {
    next_revision: u64,
    active: Option<ActiveCheck>,
    reconciled_revision: Option<u64>,
    needs_dispatch: bool,
}

impl QueueEntry {
    fn readiness_key(&self) -> Option<ReadinessKey> {
        let EntryState::Draft { editor, .. } = &self.state else {
            return None;
        };
        Some(ReadinessKey {
            input: editor.media.path.clone(),
            parent: if editor.output_directory().as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                editor.output_directory().to_path_buf()
            },
        })
    }

    pub(super) fn filesystem_readiness(&self, output: &Path) -> EntryReadiness {
        match self
            .current_check(output)
            .and_then(|check| check.result.as_ref())
        {
            Some(Ok(_)) => EntryReadiness::Ready,
            Some(Err(failure)) => EntryReadiness::NotReady(self.failure_reason(failure).to_owned()),
            None => EntryReadiness::Checking,
        }
    }

    /// A failed re-inspection explains a source failure better than the
    /// identity mismatch that prompted it.
    fn failure_reason<'a>(&'a self, failure: &'a ReadinessFailure) -> &'a str {
        match (failure, &self.inspection_error) {
            (ReadinessFailure::Source(_), Some(error)) => error,
            _ => failure.reason(),
        }
    }

    /// The draft's settled evidence says its source is missing or changed.
    pub(super) fn source_unconfirmed(&self) -> bool {
        let Some(key) = self.readiness_key() else {
            return false;
        };
        self.readiness_check.as_ref().is_some_and(|check| {
            check.key == key && matches!(check.result, Some(Err(ReadinessFailure::Source(_))))
        })
    }

    fn current_check(&self, output: &Path) -> Option<&ReadinessCheck> {
        let check = self.readiness_check.as_ref()?;
        (self.readiness_key()? == check.key && output_parent(output) == check.key.parent)
            .then_some(check)
    }

    pub(super) fn canonical_destination(&self, output: &Path) -> Option<PathBuf> {
        let parent = self.current_check(output)?.result.as_ref()?.as_ref().ok()?;
        Some(parent.join(output.file_name()?))
    }
}

impl QueueEntries {
    // Observe keys at the mutation/wake boundary, not in render. Filename edits
    // reuse the checked parent; pure request validation still checks the full name.
    fn reconcile_readiness_keys(&mut self) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            // A draft under re-inspection is checked again once it settles.
            let EntryState::Draft { admitted: None, .. } = &entry.state else {
                continue;
            };
            if entry.attempt.is_some() {
                continue;
            }
            let Some(key) = entry.readiness_key() else {
                continue;
            };
            if entry
                .readiness_check
                .as_ref()
                .is_some_and(|check| check.key == key)
            {
                continue;
            }
            let revision = self.readiness_worker.next_revision;
            self.readiness_worker.next_revision = revision
                .checked_add(1)
                .expect("readiness revision exhausted");
            entry.readiness_check = Some(ReadinessCheck {
                key,
                revision,
                result: None,
            });
            changed = true;
        }
        changed
    }

    pub(in crate::app) fn refresh_readiness(
        &mut self,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        self.refresh_readiness_with(wake, Request::validate)
    }

    fn refresh_readiness_with(
        &mut self,
        wake: impl FnOnce() + Send + 'static,
        validate: impl FnOnce(&Request) -> ReadinessResult + Send + 'static,
    ) -> bool {
        let changed = if self.readiness_worker.reconciled_revision != Some(self.admission_revision)
        {
            self.readiness_worker.reconciled_revision = Some(self.admission_revision);
            self.readiness_worker.needs_dispatch = true;
            self.reconcile_readiness_keys()
        } else {
            false
        };
        if self.readiness_worker.active.is_some() || !self.readiness_worker.needs_dispatch {
            return changed;
        }
        self.readiness_worker.needs_dispatch = false;
        let Some(request) = self.entries.iter().find_map(|entry| {
            let EntryState::Draft { admitted: None, .. } = &entry.state else {
                return None;
            };
            if entry.attempt.is_some() {
                return None;
            }
            let check = entry.readiness_check.as_ref()?;
            if check.result.is_some() {
                return None;
            }
            Some(Request {
                entry: entry.id,
                revision: check.revision,
                key: check.key.clone(),
                identity: entry
                    .identity
                    .clone()
                    .expect("draft has inspected identity"),
            })
        }) else {
            return changed;
        };
        let entry = request.entry;
        let revision = request.revision;
        let (sender, completion) = mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("apollo-readiness".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| validate(&request)))
                        .unwrap_or_else(|_| {
                            Err(ReadinessFailure::Output(
                                "Readiness check failed. Choose the output folder again to retry."
                                    .into(),
                            ))
                        });
                let _ = sender.send(result);
                drop(sender);
                wake();
            }) {
            Ok(_) => {
                self.readiness_worker.active = Some(ActiveCheck {
                    entry,
                    revision,
                    completion,
                })
            }
            Err(error) => {
                self.accept_readiness(
                    entry,
                    revision,
                    Err(ReadinessFailure::Output(format!(
                        "Readiness worker could not start: {error}. Choose the output folder again to retry."
                    ))),
                );
                self.readiness_worker.needs_dispatch = true;
                // A failed spawn must not strand the remaining entries waiting for a wake.
                return true;
            }
        }
        changed
    }

    fn accept_readiness(
        &mut self,
        id: QueueEntryId,
        revision: u64,
        result: ReadinessResult,
    ) -> bool {
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        let EntryState::Draft { admitted: None, .. } = &entry.state else {
            return false;
        };
        let Some(key) = entry.readiness_key() else {
            return false;
        };
        let Some(check) = entry.readiness_check.as_mut() else {
            return false;
        };
        if check.revision != revision || check.key != key || check.result.is_some() {
            return false;
        }
        check.result = Some(result);
        self.readiness_revision = self
            .readiness_revision
            .checked_add(1)
            .expect("readiness revision exhausted");
        true
    }

    // Return true even for a retired result so the adapter pumps the next check.
    pub(in crate::app) fn poll_readiness(&mut self) -> bool {
        let Some(active) = &self.readiness_worker.active else {
            return false;
        };
        let result = match active.completion.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(ReadinessFailure::Output(
                "Readiness worker stopped. Choose the output folder again to retry.".into(),
            )),
        };
        let entry = active.entry;
        let revision = active.revision;
        self.readiness_worker.active = None;
        self.readiness_worker.needs_dispatch = true;
        self.accept_readiness(entry, revision, result);
        true
    }

    pub(in crate::app) fn readiness_active(&self) -> bool {
        self.readiness_worker.active.is_some()
    }

    pub(in crate::app) fn readiness_error(&self, id: QueueEntryId) -> Option<&str> {
        let entry = self.entry(id)?;
        let EntryState::Draft { admitted: None, .. } = &entry.state else {
            return None;
        };
        let check = entry.readiness_check.as_ref()?;
        if entry.readiness_key()? != check.key {
            return None;
        }
        let failure = check.result.as_ref()?.as_ref().err()?;
        Some(entry.failure_reason(failure))
    }

    // Explicit selection rechecks the path even if it did not change.
    pub(in crate::app) fn retry_readiness(&mut self, id: QueueEntryId) {
        if let Some(entry) = self.entry_mut(id)
            && matches!(entry.state, EntryState::Draft { admitted: None, .. })
        {
            entry.readiness_check = None;
            self.revise_admission();
        }
    }
}

#[cfg(test)]
impl QueueEntries {
    pub(in crate::app) fn settle_readiness_for_test(&mut self) {
        assert!(!self.readiness_active());
        loop {
            let (sender, receiver) = mpsc::channel();
            self.refresh_readiness(move || {
                let _ = sender.send(());
            });
            if !self.readiness_active() {
                break;
            }
            receiver
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            assert!(self.poll_readiness());
        }
    }
}

#[cfg(test)]
mod tests;

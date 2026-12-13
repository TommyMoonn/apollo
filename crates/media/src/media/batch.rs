use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};

use super::{intake::SourceIdentity, model::MediaFile, tools::MediaTools};

pub const MAX_BATCH_INSPECTIONS: usize = 2;

#[derive(Debug)]
pub struct BatchInspectionResult {
    pub index: usize,
    pub result: Result<InspectionOutcome, String>,
    pub output_directory: Option<PathBuf>,
    pub checked_candidates: Vec<u64>,
}

#[derive(Debug)]
pub enum InspectionOutcome {
    Inspected(BatchInspectedMedia),
    Reused {
        entry: u64,
        source_identity: SourceIdentity,
    },
}

/// Snapshot of an existing editable source. The worker must verify both the
/// selected path and the retained path before reusing its draft.
#[derive(Clone)]
pub struct InspectionCandidate {
    pub entry: u64,
    pub path: PathBuf,
    pub identity: SourceIdentity,
}

#[derive(Debug)]
pub struct BatchInspectedMedia {
    pub source_identity: SourceIdentity,
    pub media: MediaFile,
}

fn inspect_source(
    path: &Path,
    reusable: &[InspectionCandidate],
    probe: impl FnOnce() -> Result<MediaFile, super::probe::MediaProbeError>,
) -> Result<InspectionOutcome, String> {
    let source_identity = SourceIdentity::read(path).map_err(|error| error.to_string())?;
    let matched = reusable.iter().rev().find(|candidate| {
        candidate.identity.is_reliably_same(&source_identity)
            && (candidate.path == path
                || SourceIdentity::read(&candidate.path)
                    .is_ok_and(|current| candidate.identity.is_reliably_same(&current)))
    });
    let outcome = if let Some(candidate) = matched {
        InspectionOutcome::Reused {
            entry: candidate.entry,
            source_identity: source_identity.clone(),
        }
    } else {
        InspectionOutcome::Inspected(BatchInspectedMedia {
            media: probe().map_err(|error| error.to_string())?,
            source_identity: source_identity.clone(),
        })
    };
    let current = SourceIdentity::read(path).map_err(|error| error.to_string())?;
    if !source_identity.is_reliably_same(&current) {
        return Err("The source changed during media inspection. Open it again to retry.".into());
    }
    Ok(outcome)
}

struct InspectionTask {
    index: usize,
    path: PathBuf,
    cancellation: Arc<AtomicBool>,
    reusable: Vec<InspectionCandidate>,
    output_directory: Option<PathBuf>,
}

/// The foreground supplies only work for vacant slots. A supervisor joins the
/// bounded workers off-thread; disconnection is the asynchronous join receipt.
pub struct InspectionPool {
    sender: Option<SyncSender<InspectionTask>>,
    receiver: Receiver<BatchInspectionResult>,
    complete: bool,
}

impl InspectionPool {
    pub fn spawn(
        tools: MediaTools,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::spawn_worker(wake, move |path, reusable, cancellation| {
            inspect_source(path, reusable, || {
                super::probe::probe_media_cancellable(&tools, path, cancellation)
            })
        })
    }

    pub fn spawn_with<F>(
        wake: impl Fn() + Clone + Send + Sync + 'static,
        inspect: F,
    ) -> io::Result<Self>
    where
        F: Fn(&Path, &AtomicBool) -> Result<BatchInspectedMedia, String> + Send + Sync + 'static,
    {
        Self::spawn_worker(wake, move |path, _, cancellation| {
            inspect(path, cancellation).map(InspectionOutcome::Inspected)
        })
    }

    fn spawn_worker<F>(
        wake: impl Fn() + Clone + Send + Sync + 'static,
        inspect: F,
    ) -> io::Result<Self>
    where
        F: Fn(&Path, &[InspectionCandidate], &AtomicBool) -> Result<InspectionOutcome, String>
            + Send
            + Sync
            + 'static,
    {
        let (sender, work) = mpsc::sync_channel::<InspectionTask>(MAX_BATCH_INSPECTIONS);
        let (results, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("apollo-inspection-supervisor".into())
            .spawn(move || {
                let work = Mutex::new(work);
                thread::scope(|scope| {
                    for worker_index in 0..MAX_BATCH_INSPECTIONS {
                        let work = &work;
                        let inspect = &inspect;
                        let results = &results;
                        let wake = &wake;
                        // If one worker cannot start, its sibling still drains the
                        // work. If neither starts, disconnection reports failure.
                        let _ = thread::Builder::new()
                            .name(format!("apollo-inspection-{worker_index}"))
                            .spawn_scoped(scope, move || {
                                loop {
                                    let next = work.lock().ok().and_then(|work| work.recv().ok());
                                    let Some(task) = next else { break };
                                    let result =
                                        if task.cancellation.load(Ordering::Acquire) {
                                            Err("Media inspection cancelled.".into())
                                        } else {
                                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                                || {
                                                    inspect(
                                                        &task.path,
                                                        &task.reusable,
                                                        &task.cancellation,
                                                    )
                                                },
                                            ))
                                            .unwrap_or_else(|_| {
                                                Err("Media inspection worker stopped unexpectedly."
                                                    .into())
                                            })
                                        };
                                    // Even retired tasks acknowledge cleanup and release
                                    // their slot. The foreground discards their result.
                                    if results
                                        .send(BatchInspectionResult {
                                            index: task.index,
                                            output_directory: task.output_directory.filter(
                                                |path| {
                                                    matches!(
                                                        &result,
                                                        Ok(InspectionOutcome::Inspected(_))
                                                    ) && path.is_dir()
                                                },
                                            ),
                                            checked_candidates: task
                                                .reusable
                                                .iter()
                                                .map(|candidate| candidate.entry)
                                                .collect(),
                                            result,
                                        })
                                        .is_err()
                                    {
                                        break;
                                    }
                                    wake();
                                }
                            });
                    }
                });
                drop(work);
                drop(results);
                wake();
            })?;
        Ok(Self {
            sender: Some(sender),
            receiver,
            complete: false,
        })
    }

    pub fn submit(
        &self,
        index: usize,
        path: PathBuf,
        reusable: Vec<InspectionCandidate>,
        output_directory: Option<PathBuf>,
    ) -> io::Result<Arc<AtomicBool>> {
        let cancellation = Arc::new(AtomicBool::new(false));
        let task = InspectionTask {
            index,
            path,
            cancellation: cancellation.clone(),
            reusable,
            output_directory,
        };
        self.sender
            .as_ref()
            .ok_or_else(|| io::Error::other("Inspection pool is closing"))?
            .try_send(task)
            .map_err(io::Error::other)?;
        Ok(cancellation)
    }

    pub fn finish(&mut self) {
        self.sender = None;
    }

    pub fn is_finishing(&self) -> bool {
        self.sender.is_none()
    }

    pub fn poll(&mut self) -> Vec<BatchInspectionResult> {
        let mut results = Vec::new();
        loop {
            match self.receiver.try_recv() {
                Ok(result) => results.push(result),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.complete = true;
                    break;
                }
            }
        }
        results
    }

    pub fn is_complete(&self) -> bool {
        self.complete
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_alias_reuses_identity_without_probing_but_changed_source_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.mkv");
        let alias = dir.path().join(".").join("source.mkv");
        std::fs::write(&path, b"before").unwrap();
        let retained = InspectionCandidate {
            entry: 7,
            path: path.clone(),
            identity: SourceIdentity::read(&path).unwrap(),
        };
        assert!(matches!(
            inspect_source(&alias, std::slice::from_ref(&retained), || panic!(
                "unchanged source must not probe"
            ))
            .unwrap(),
            InspectionOutcome::Reused { entry: 7, .. }
        ));
        std::fs::write(&path, b"replacement of different size").unwrap();
        let result = inspect_source(&alias, &[retained], || {
            Ok(MediaFile {
                path: alias.clone(),
                duration: None,
                streams: Vec::new(),
                video_streams: Vec::new(),
                audio_streams: Vec::new(),
            })
        })
        .unwrap();
        assert!(matches!(result, InspectionOutcome::Inspected(_)));
    }

    #[cfg(unix)]
    #[test]
    fn retargeted_retained_alias_is_not_reused_for_the_original_file() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.mkv");
        let other = dir.path().join("other.mkv");
        let alias = dir.path().join("alias.mkv");
        std::fs::write(&original, b"original").unwrap();
        std::fs::write(&other, b"different").unwrap();
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        let candidate = InspectionCandidate {
            entry: 9,
            path: alias.clone(),
            identity: SourceIdentity::read(&alias).unwrap(),
        };
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&other, &alias).unwrap();

        let result = inspect_source(&original, &[candidate], || {
            Ok(MediaFile {
                path: original.clone(),
                duration: None,
                streams: Vec::new(),
                video_streams: Vec::new(),
                audio_streams: Vec::new(),
            })
        })
        .unwrap();
        assert!(matches!(result, InspectionOutcome::Inspected(_)));
    }

    #[test]
    fn source_replaced_during_inspection_cannot_publish_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.mkv");
        std::fs::write(&path, b"before").unwrap();
        let result = super::inspect_source(&path, &[], || {
            std::fs::write(&path, b"replacement of different size").unwrap();
            Ok(MediaFile {
                path: path.clone(),
                duration: None,
                streams: Vec::new(),
                video_streams: Vec::new(),
                audio_streams: Vec::new(),
            })
        });
        assert!(result.unwrap_err().contains("source changed"));
        std::fs::remove_file(&path).unwrap();
        assert!(
            super::inspect_source(&path, &[], || panic!("missing input must not launch"))
                .unwrap_err()
                .contains("no longer exists")
        );
    }
}

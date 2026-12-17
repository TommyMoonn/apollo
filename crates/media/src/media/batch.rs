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

mod cache;
pub use cache::InspectionCache;
use cache::{Claim, Key};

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
    Inspected {
        inspected: Box<BatchInspectedMedia>,
        probe_identity: Option<SourceIdentity>,
    },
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
    pub probe_identity: SourceIdentity,
}

#[derive(Debug)]
pub struct BatchInspectedMedia {
    pub source_identity: SourceIdentity,
    pub media: MediaFile,
}

fn inspect_source(
    path: &Path,
    tool: &Path,
    reusable: impl FnOnce(&SourceIdentity) -> Vec<InspectionCandidate>,
    cache: &InspectionCache,
    cancellation: &AtomicBool,
    probe: impl FnOnce() -> Result<MediaFile, super::probe::MediaProbeError>,
) -> Result<InspectionOutcome, String> {
    let source_identity = SourceIdentity::read(path).map_err(|error| error.to_string())?;
    let tool_identity = SourceIdentity::read(tool).ok();
    // Revalidate before publication, including after a potentially long
    // single-flight wait.
    let validate = || {
        if cancellation.load(Ordering::Acquire) {
            return Err("Media inspection cancelled.".to_owned());
        }
        let current = SourceIdentity::read(path).map_err(|error| error.to_string())?;
        if !source_identity.is_reliably_same(&current) {
            return Err("The source changed during media inspection.".into());
        }
        if let Some(identity) = tool_identity
            .as_ref()
            .filter(|identity| identity.cacheable())
            && !SourceIdentity::read(tool).is_ok_and(|current| identity.is_reliably_same(&current))
        {
            return Err("FFprobe changed during media inspection.".into());
        }
        Ok(())
    };
    if source_identity.cacheable()
        && let Some(tool) = tool_identity.as_ref().filter(|tool| tool.cacheable())
        && let Some(candidate) = reusable(&source_identity).iter().rev().find(|candidate| {
            candidate.identity.is_reliably_same(&source_identity)
                && candidate.probe_identity.is_reliably_same(tool)
                && (candidate.path == path
                    || SourceIdentity::read(&candidate.path)
                        .is_ok_and(|current| candidate.identity.is_reliably_same(&current)))
        })
    {
        validate()?;
        return Ok(InspectionOutcome::Reused {
            entry: candidate.entry,
            source_identity,
        });
    }
    let claim = if source_identity.cacheable()
        && let Some(tool) = tool_identity.as_ref().filter(|tool| tool.cacheable())
    {
        Some(cache.claim(
            Key {
                source: source_identity.clone(),
                tool: tool.clone(),
            },
            cancellation,
        )?)
    } else {
        None
    };
    if cancellation.load(Ordering::Acquire) {
        return Err("Media inspection cancelled.".into());
    }
    let mut media = match &claim {
        Some(Claim::Hit(media)) => (**media).clone(),
        _ => probe().map_err(|error| error.to_string())?,
    };
    media.path = path.to_path_buf();
    validate()?;
    if let Some(Claim::Probe(flight)) = &claim {
        flight.publish(media.clone(), cancellation)?;
    }
    let inspected = BatchInspectedMedia {
        source_identity,
        media,
    };
    Ok(InspectionOutcome::Inspected {
        inspected: Box::new(inspected),
        probe_identity: tool_identity.filter(|identity| identity.cacheable()),
    })
}

/// Resolve only the aliases of the identity read by the worker. No filesystem
/// operation runs while the foreground's candidate index is borrowed.
pub type CandidateLookup =
    Box<dyn FnOnce(&SourceIdentity) -> Vec<InspectionCandidate> + Send + Sync>;

struct InspectionTask {
    index: usize,
    path: PathBuf,
    cancellation: Arc<AtomicBool>,
    reusable: Option<CandidateLookup>,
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
        cache: InspectionCache,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::spawn_worker(wake, move |path, reusable, cancellation| {
            inspect_source(path, &tools.ffprobe, reusable, &cache, cancellation, || {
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
            inspect(path, cancellation).map(|inspected| InspectionOutcome::Inspected {
                inspected: Box::new(inspected),
                probe_identity: None,
            })
        })
    }

    fn spawn_worker<F>(
        wake: impl Fn() + Clone + Send + Sync + 'static,
        inspect: F,
    ) -> io::Result<Self>
    where
        F: Fn(
                &Path,
                &mut dyn FnMut(&SourceIdentity) -> Vec<InspectionCandidate>,
                &AtomicBool,
            ) -> Result<InspectionOutcome, String>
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
                                    let Some(mut task) = next else { break };
                                    let mut checked_candidates = Vec::new();
                                    let result =
                                        if task.cancellation.load(Ordering::Acquire) {
                                            Err("Media inspection cancelled.".into())
                                        } else {
                                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                                || {
                                                    inspect(
                                                        &task.path,
                                                        &mut |identity| {
                                                            let candidates = task
                                                                .reusable
                                                                .take()
                                                                .map(|lookup| lookup(identity))
                                                                .unwrap_or_default();
                                                            checked_candidates.extend(
                                                                candidates.iter().map(
                                                                    |candidate| candidate.entry,
                                                                ),
                                                            );
                                                            candidates
                                                        },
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
                                            output_directory: task
                                                .output_directory
                                                .filter(|path| result.is_ok() && path.is_dir()),
                                            checked_candidates,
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
        reusable: Option<CandidateLookup>,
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
mod tests;

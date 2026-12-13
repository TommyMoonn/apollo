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
    pub result: Result<BatchInspectedMedia, String>,
}

#[derive(Debug)]
pub struct BatchInspectedMedia {
    pub source_identity: SourceIdentity,
    pub media: MediaFile,
}

fn inspect_source(
    path: &std::path::Path,
    probe: impl FnOnce() -> Result<MediaFile, super::probe::MediaProbeError>,
) -> Result<BatchInspectedMedia, String> {
    let source_identity = SourceIdentity::read(path).map_err(|error| error.to_string())?;
    let media = probe().map_err(|error| error.to_string())?;
    let current = SourceIdentity::read(path).map_err(|error| error.to_string())?;
    if !source_identity.is_reliably_same(&current) {
        return Err("The source changed during media inspection. Open it again to retry.".into());
    }
    Ok(BatchInspectedMedia {
        source_identity,
        media,
    })
}

struct InspectionTask {
    index: usize,
    path: PathBuf,
    cancellation: Arc<AtomicBool>,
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
        Self::spawn_with(wake, move |path, cancellation| {
            inspect_source(path, || {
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
                                                || inspect(&task.path, &task.cancellation),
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

    pub fn submit(&self, index: usize, path: PathBuf) -> io::Result<Arc<AtomicBool>> {
        let cancellation = Arc::new(AtomicBool::new(false));
        let task = InspectionTask {
            index,
            path,
            cancellation: cancellation.clone(),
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
    fn source_replaced_during_inspection_cannot_publish_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.mkv");
        std::fs::write(&path, b"before").unwrap();
        let result = super::inspect_source(&path, || {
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
            super::inspect_source(&path, || panic!("missing input must not launch"))
                .unwrap_err()
                .contains("no longer exists")
        );
    }
}

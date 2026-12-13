use std::{
    collections::VecDeque,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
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

pub struct BatchInspectionOwner {
    receiver: Receiver<BatchInspectionResult>,
    cancellation: Arc<Vec<AtomicBool>>,
    complete: bool,
}

impl BatchInspectionOwner {
    pub fn spawn(
        tools: MediaTools,
        paths: Vec<PathBuf>,
        wake: impl Fn() + Clone + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn_with(paths, wake, move |path, cancellation| {
            inspect_source(path, || {
                super::probe::probe_media_cancellable(&tools, path, cancellation)
            })
        })
    }

    pub fn spawn_with<F>(
        paths: Vec<PathBuf>,
        wake: impl Fn() + Clone + Send + 'static,
        inspect: F,
    ) -> io::Result<Self>
    where
        F: Fn(&std::path::Path, &AtomicBool) -> Result<BatchInspectedMedia, String>
            + Send
            + Sync
            + 'static,
    {
        let remaining = paths.len();
        let work = Arc::new(Mutex::new(
            paths.into_iter().enumerate().collect::<VecDeque<_>>(),
        ));
        let inspect = Arc::new(inspect);
        let cancellation = Arc::new(
            (0..remaining)
                .map(|_| AtomicBool::new(false))
                .collect::<Vec<_>>(),
        );
        let (sender, receiver) = mpsc::channel();
        let worker_count = remaining.min(MAX_BATCH_INSPECTIONS);

        for worker_index in 0..worker_count {
            let work = Arc::clone(&work);
            let inspect = Arc::clone(&inspect);
            let worker_cancellation = Arc::clone(&cancellation);
            let sender = sender.clone();
            let wake = wake.clone();
            let spawned = thread::Builder::new()
                .name(format!("apollo-batch-inspection-{worker_index}"))
                .spawn(move || {
                    loop {
                        let next = work.lock().ok().and_then(|mut work| work.pop_front());
                        let Some((index, path)) = next else {
                            break;
                        };
                        let cancelled = &worker_cancellation[index];
                        if cancelled.load(Ordering::Acquire) {
                            continue;
                        }
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            inspect(&path, cancelled)
                        }))
                        .unwrap_or_else(|_| {
                            Err("Media inspection worker stopped unexpectedly.".to_owned())
                        });
                        if cancelled.load(Ordering::Acquire) {
                            continue;
                        }
                        if sender
                            .send(BatchInspectionResult { index, result })
                            .is_err()
                        {
                            break;
                        }
                        wake();
                    }
                    // Cancellation may finish without producing a result. Drop the sender
                    // before waking so the owner can observe disconnection.
                    drop(sender);
                    wake();
                });
            if let Err(error) = spawned {
                if worker_index == 0 {
                    return Err(error);
                }
                // The existing worker still owns all remaining work. Do not
                // abandon an active child if an additional worker cannot start.
                break;
            }
        }
        drop(sender);
        Ok(Self {
            receiver,
            cancellation,
            complete: remaining == 0,
        })
    }

    pub fn request_cancel(&self) {
        for cancellation in self.cancellation.iter() {
            cancellation.store(true, Ordering::Release);
        }
    }

    pub fn cancel_index(&self, index: usize) {
        if let Some(cancellation) = self.cancellation.get(index) {
            cancellation.store(true, Ordering::Release);
        }
    }

    pub fn poll(&mut self) -> Vec<BatchInspectionResult> {
        let mut results = Vec::new();
        loop {
            match self.receiver.try_recv() {
                Ok(result) => {
                    results.push(result);
                }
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

impl Drop for BatchInspectionOwner {
    fn drop(&mut self) {
        self.request_cancel();
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashSet,
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };

    use super::{BatchInspectedMedia, BatchInspectionOwner};
    use crate::media::{intake::SourceIdentity, model::MediaFile};

    const TIMEOUT: Duration = Duration::from_secs(10);
    const SOURCES: usize = 8;
    const EXPECTED_CONCURRENCY: usize = 2;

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

    #[test]
    fn retired_inspection_holds_its_slot_until_cleanup_without_cancelling_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..2)
            .map(|index| {
                let path = dir.path().join(index.to_string());
                std::fs::write(&path, b"fixture").unwrap();
                path
            })
            .collect();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let (sibling_tx, sibling_rx) = mpsc::channel();
        let sibling_rx = Mutex::new(sibling_rx);
        let (wake_tx, wake_rx) = mpsc::channel();
        let mut owner = BatchInspectionOwner::spawn_with(
            paths.clone(),
            move || {
                let _ = wake_tx.send(());
            },
            move |path, cancellation| {
                let index = path
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                started_tx.send(index).unwrap();
                if index == 0 {
                    release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
                    assert!(cancellation.load(Ordering::Acquire));
                    return Err("cancelled after cleanup".into());
                }
                sibling_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
                assert!(!cancellation.load(Ordering::Acquire));
                Ok(BatchInspectedMedia {
                    source_identity: SourceIdentity::read(path).unwrap(),
                    media: MediaFile {
                        path: path.to_owned(),
                        duration: None,
                        streams: Vec::new(),
                        video_streams: Vec::new(),
                        audio_streams: Vec::new(),
                    },
                })
            },
        )
        .unwrap();
        let started = HashSet::from([
            started_rx.recv_timeout(TIMEOUT).unwrap(),
            started_rx.recv_timeout(TIMEOUT).unwrap(),
        ]);
        assert_eq!(started, HashSet::from([0, 1]));
        owner.cancel_index(0);
        sibling_tx.send(()).unwrap();
        wake_rx.recv_timeout(TIMEOUT).unwrap();
        let results = owner.poll();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].index, 1);
        assert!(results[0].result.is_ok());
        assert!(!owner.is_complete());
        release_tx.send(()).unwrap();
        while !owner.is_complete() {
            wake_rx.recv_timeout(TIMEOUT).unwrap();
            assert!(owner.poll().is_empty());
        }
    }

    #[test]
    fn inspection_concurrency_is_bounded_and_results_keep_source_order_identity() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory = Fixture(std::env::temp_dir().join(format!(
            "apollo-batch-inspection-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir(&directory.0).unwrap();
        let paths: Vec<_> = (0..SOURCES)
            .map(|index| {
                let path = directory.0.join(format!("{index}.mkv"));
                std::fs::write(&path, [index as u8]).unwrap();
                path
            })
            .collect();
        let (started_tx, started_rx) = mpsc::channel();
        let (permits, gates): (Vec<_>, Vec<_>) = (0..SOURCES)
            .map(|_| {
                let (tx, rx) = mpsc::channel();
                (tx, Mutex::new(rx))
            })
            .unzip();
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let worker_active = Arc::clone(&active);
        let worker_peak = Arc::clone(&peak);
        let (wake_tx, wake_rx) = mpsc::channel();
        let mut owner = BatchInspectionOwner::spawn_with(
            paths.clone(),
            move || {
                let _ = wake_tx.send(());
            },
            move |path: &Path, _| {
                let index: usize = path.file_stem().unwrap().to_str().unwrap().parse().unwrap();
                let current = worker_active.fetch_add(1, Ordering::AcqRel) + 1;
                worker_peak.fetch_max(current, Ordering::AcqRel);
                started_tx.send((index, thread::current().id())).unwrap();
                let permit = gates[index].lock().unwrap().recv_timeout(TIMEOUT);
                worker_active.fetch_sub(1, Ordering::AcqRel);
                permit.map_err(|error| error.to_string())?;
                Ok(BatchInspectedMedia {
                    source_identity: SourceIdentity::read(path).unwrap(),
                    media: MediaFile {
                        path: path.to_path_buf(),
                        duration: None,
                        streams: Vec::new(),
                        video_streams: Vec::new(),
                        audio_streams: Vec::new(),
                    },
                })
            },
        )
        .unwrap();
        let deadline = Instant::now() + TIMEOUT;
        let mut workers = HashSet::new();
        let mut started = HashSet::new();
        let mut results = Vec::new();

        // Hold the first two inspections open until both have actually started.
        for _ in 0..EXPECTED_CONCURRENCY {
            let (index, worker) = started_rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            assert!(started.insert(index));
            workers.insert(worker);
        }
        assert_eq!(started, HashSet::from([0, 1]));
        assert_eq!(active.load(Ordering::Acquire), EXPECTED_CONCURRENCY);
        assert!(owner.poll().is_empty());
        assert!(!owner.is_complete());

        // Finish the second source first. Its result must keep index 1 and its own media.
        permits[1].send(()).unwrap();
        wake_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        results.extend(owner.poll());
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].index, 1);
        // Release only jobs that have started; every job's worker identity is observed.
        permits[0].send(()).unwrap();
        for _ in EXPECTED_CONCURRENCY..SOURCES {
            let (index, worker) = started_rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            assert!(started.insert(index));
            workers.insert(worker);
            assert!(workers.len() <= EXPECTED_CONCURRENCY);
            permits[index].send(()).unwrap();
        }
        while !owner.is_complete() {
            wake_rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            results.extend(owner.poll());
        }
        results.sort_unstable_by_key(|result| result.index);
        assert_eq!(results.len(), SOURCES);
        for (index, result) in results.into_iter().enumerate() {
            assert_eq!(result.index, index);
            let inspected = result.result.unwrap();
            assert_eq!(inspected.media.path, paths[index]);
            assert_eq!(
                inspected.source_identity,
                SourceIdentity::read(&paths[index]).unwrap()
            );
        }
        assert_eq!(peak.load(Ordering::Acquire), EXPECTED_CONCURRENCY);
        assert_eq!(workers.len(), EXPECTED_CONCURRENCY);
        assert!(owner.poll().is_empty());
    }
}

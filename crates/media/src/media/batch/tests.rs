use super::super::probe::MediaProbeError;
use super::*;
use std::{sync::atomic::AtomicUsize, time::Duration};

struct Fixture {
    dir: tempfile::TempDir,
    source: PathBuf,
    tool: PathBuf,
    cache: InspectionCache,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.mkv");
        let tool = dir.path().join("ffprobe");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&tool, b"tool").unwrap();
        Self {
            dir,
            source,
            tool,
            cache: InspectionCache::default(),
        }
    }
    fn inspect(
        &self,
        path: &Path,
        reusable: &[InspectionCandidate],
        probe: impl FnOnce() -> Result<MediaFile, MediaProbeError>,
    ) -> Result<InspectionOutcome, String> {
        inspect_source(
            path,
            &self.tool,
            |_| reusable.to_vec(),
            &self.cache,
            &AtomicBool::new(false),
            probe,
        )
    }
}
fn media(path: &Path, seconds: u64) -> MediaFile {
    MediaFile {
        path: path.to_path_buf(),
        duration: Some(Duration::from_secs(seconds)),
        streams: Vec::new(),
        video_streams: Vec::new(),
        audio_streams: Vec::new(),
    }
}
fn inspected(outcome: InspectionOutcome) -> BatchInspectedMedia {
    match outcome {
        InspectionOutcome::Inspected { inspected, .. } => *inspected,
        InspectionOutcome::Reused { .. } => panic!("expected independent metadata"),
    }
}

#[test]
fn unchanged_reopen_and_alias_reuse_metadata_without_retaining_draft() {
    let f = Fixture::new();
    let first = inspected(
        f.inspect(&f.source, &[], || Ok(media(&f.source, 1)))
            .unwrap(),
    );
    let alias = f.dir.path().join(".").join("source.mkv");
    let reopened = inspected(
        f.inspect(&alias, &[], || panic!("unchanged reopen must not probe"))
            .unwrap(),
    );
    assert_eq!(reopened.media, media(&alias, 1));
    let retained = InspectionCandidate {
        entry: 7,
        path: f.source.clone(),
        identity: first.source_identity,
        probe_identity: SourceIdentity::read(&f.tool).unwrap(),
    };
    assert!(matches!(
        inspect_source(
            &alias,
            &f.tool,
            |_| vec![retained],
            &InspectionCache::default(),
            &AtomicBool::new(false),
            || panic!("unchanged active draft must not probe even after cache eviction")
        )
        .unwrap(),
        InspectionOutcome::Reused { entry: 7, .. }
    ));
    std::fs::write(&f.source, b"different size").unwrap();
    assert_eq!(
        inspected(f.inspect(&alias, &[], || Ok(media(&alias, 2))).unwrap()).media,
        media(&alias, 2)
    );
}

#[test]
fn same_size_replacement_and_tool_revision_cannot_reuse_cached_metadata() {
    let f = Fixture::new();
    let original_time = std::fs::metadata(&f.source).unwrap().modified().unwrap();
    f.inspect(&f.source, &[], || Ok(media(&f.source, 1)))
        .unwrap();
    let replacement = f.dir.path().join("replacement.mkv");
    std::fs::write(&replacement, b"second").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(original_time))
        .unwrap();
    std::fs::remove_file(&f.source).unwrap();
    std::fs::rename(replacement, &f.source).unwrap();
    let check = |seconds| {
        let outcome = f
            .inspect(&f.source, &[], || Ok(media(&f.source, seconds)))
            .unwrap();
        assert_eq!(inspected(outcome).media, media(&f.source, seconds));
    };
    check(2);
    std::fs::write(&f.tool, b"new FFprobe version").unwrap();
    check(3);
    let other_tool = f.dir.path().join("other-probe");
    std::fs::write(&other_tool, b"other version").unwrap();
    let outcome = inspect_source(
        &f.source,
        &other_tool,
        |_| Vec::new(),
        &f.cache,
        &AtomicBool::new(false),
        || Ok(media(&f.source, 4)),
    )
    .unwrap();
    assert_eq!(inspected(outcome).media, media(&f.source, 4));
}

#[cfg(unix)]
#[test]
fn retargeted_retained_alias_is_not_merged_for_the_original_file() {
    let f = Fixture::new();
    let other = f.dir.path().join("other.mkv");
    let alias = f.dir.path().join("alias.mkv");
    std::fs::write(&other, b"different").unwrap();
    std::os::unix::fs::symlink(&f.source, &alias).unwrap();
    let original = inspected(f.inspect(&alias, &[], || Ok(media(&alias, 1))).unwrap());
    let candidate = InspectionCandidate {
        entry: 9,
        path: alias.clone(),
        identity: original.source_identity,
        probe_identity: SourceIdentity::read(&f.tool).unwrap(),
    };
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&other, &alias).unwrap();
    let result = f
        .inspect(&f.source, &[candidate], || {
            panic!("original media is still cached")
        })
        .unwrap();
    assert!(matches!(result, InspectionOutcome::Inspected { .. }));
}

#[test]
fn source_replaced_during_inspection_cannot_publish_metadata() {
    let f = Fixture::new();
    let result = f.inspect(&f.source, &[], || {
        std::fs::write(&f.source, b"replacement of different size").unwrap();
        Ok(media(&f.source, 1))
    });
    assert!(result.unwrap_err().contains("source changed"));
    assert_eq!(
        inspected(
            f.inspect(&f.source, &[], || Ok(media(&f.source, 2)))
                .unwrap()
        )
        .media,
        media(&f.source, 2)
    );
    std::fs::remove_file(&f.source).unwrap();
    assert!(
        f.inspect(&f.source, &[], || panic!("missing input must not launch"))
            .unwrap_err()
            .contains("no longer exists")
    );
}

#[test]
fn failed_and_cancelled_probes_are_retryable() {
    let f = Fixture::new();
    assert!(
        f.inspect(&f.source, &[], || Err(MediaProbeError::TimedOut))
            .is_err()
    );
    let cancellation = AtomicBool::new(false);
    assert!(
        inspect_source(
            &f.source,
            &f.tool,
            |_| Vec::new(),
            &f.cache,
            &cancellation,
            || {
                cancellation.store(true, Ordering::Release);
                Ok(media(&f.source, 1))
            }
        )
        .is_err()
    );
    assert_eq!(
        inspected(
            f.inspect(&f.source, &[], || Ok(media(&f.source, 2)))
                .unwrap()
        )
        .media,
        media(&f.source, 2)
    );
    f.inspect(&f.source, &[], || {
        panic!("successful retry should be cached")
    })
    .unwrap();
}

#[test]
fn cache_evicts_inactive_entries_and_retains_recent_hits() {
    let f = Fixture::new();
    f.inspect(&f.source, &[], || Ok(media(&f.source, 1)))
        .unwrap();
    let mut paths = Vec::new();
    for index in 0..31 {
        let path = f.dir.path().join(format!("{index}.mkv"));
        std::fs::write(&path, b"source").unwrap();
        f.inspect(&path, &[], || Ok(media(&path, 1))).unwrap();
        paths.push(path);
    }
    f.inspect(&f.source, &[], || {
        panic!("recently accessed source should still be cached")
    })
    .unwrap();
    let newest = f.dir.path().join("newest.mkv");
    std::fs::write(&newest, b"source").unwrap();
    f.inspect(&newest, &[], || Ok(media(&newest, 1))).unwrap();
    f.inspect(&f.source, &[], || {
        panic!("recent hit must survive eviction")
    })
    .unwrap();
    assert_eq!(
        inspected(
            f.inspect(&paths[0], &[], || Ok(media(&paths[0], 2)))
                .unwrap()
        )
        .media,
        media(&paths[0], 2)
    );
}

#[test]
fn concurrent_aliases_coalesce_and_cancelled_leader_releases_followers() {
    let f = Fixture::new();
    let cancellation = AtomicBool::new(false);
    let probes = AtomicUsize::new(0);
    let alias = f.dir.path().join(".").join("source.mkv");
    for cancel in [false, true] {
        std::fs::write(
            &f.source,
            if cancel {
                &b"new source"[..]
            } else {
                &b"first"[..]
            },
        )
        .unwrap();
        let (entered, started) = mpsc::channel();
        let (release, held) = mpsc::channel();
        thread::scope(|scope| {
            let f = &f;
            let cancellation = &cancellation;
            let probes = &probes;
            let leader = scope.spawn(move || {
                inspect_source(
                    &f.source,
                    &f.tool,
                    |_| Vec::new(),
                    &f.cache,
                    cancellation,
                    || {
                        probes.fetch_add(1, Ordering::Relaxed);
                        entered.send(()).unwrap();
                        held.recv_timeout(Duration::from_secs(10)).unwrap();
                        Ok(media(&f.source, 1))
                    },
                )
            });
            started.recv_timeout(Duration::from_secs(10)).unwrap();
            let waiting = f.cache.observe_waiting();
            let follower = scope.spawn(|| {
                f.inspect(&alias, &[], || {
                    probes.fetch_add(1, Ordering::Relaxed);
                    Ok(media(&alias, 2))
                })
            });
            waiting.recv_timeout(Duration::from_secs(10)).unwrap();
            cancellation.store(cancel, Ordering::Release);
            release.send(()).unwrap();
            assert_eq!(leader.join().unwrap().is_err(), cancel);
            assert_eq!(
                inspected(follower.join().unwrap().unwrap()).media,
                media(&alias, if cancel { 2 } else { 1 })
            );
        });
    }
    assert_eq!(probes.load(Ordering::Relaxed), 3);
}

#[test]
fn cancelling_follower_does_not_retire_leader() {
    let f = Fixture::new();
    let cancellation = AtomicBool::new(false);
    let (entered, started) = mpsc::channel();
    let (release, held) = mpsc::channel();
    thread::scope(|scope| {
        let f = &f;
        let leader = scope.spawn(move || {
            f.inspect(&f.source, &[], || {
                entered.send(()).unwrap();
                held.recv_timeout(Duration::from_secs(10)).unwrap();
                Ok(media(&f.source, 1))
            })
        });
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        let waiting = f.cache.observe_waiting();
        let follower = scope.spawn(|| {
            inspect_source(
                &f.source,
                &f.tool,
                |_| Vec::new(),
                &f.cache,
                &cancellation,
                || panic!("cancelled follower must not probe"),
            )
        });
        waiting.recv_timeout(Duration::from_secs(10)).unwrap();
        cancellation.store(true, Ordering::Release);
        assert!(follower.join().unwrap().is_err());
        release.send(()).unwrap();
        assert!(leader.join().unwrap().is_ok());
    });
    assert_eq!(
        inspected(
            f.inspect(&f.source, &[], || panic!("leader's result remains cached"))
                .unwrap()
        )
        .media,
        media(&f.source, 1)
    );
}

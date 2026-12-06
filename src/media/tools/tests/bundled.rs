use super::*;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct BundleFixture(PathBuf);

impl BundleFixture {
    fn new() -> Self {
        let path = env::temp_dir().join(format!(
            "apollo bundled tools {}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn tool(&self, kind: MediaToolKind) -> PathBuf {
        self.0.join(format!(
            "{}{}",
            kind.executable_name(),
            env::consts::EXE_SUFFIX
        ))
    }

    fn add(&self, kind: MediaToolKind) {
        fs::write(self.tool(kind), b"fixture executable").unwrap();
    }

    fn complete(&self) {
        self.add(MediaToolKind::Ffmpeg);
        self.add(MediaToolKind::Ffprobe);
    }
}

impl Drop for BundleFixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct BundleResolver<'a> {
    fixture: &'a BundleFixture,
    path_calls: RefCell<Vec<MediaToolKind>>,
}

impl<'a> BundleResolver<'a> {
    fn new(fixture: &'a BundleFixture) -> Self {
        Self {
            fixture,
            path_calls: RefCell::default(),
        }
    }
}

impl ExecutableResolver for BundleResolver<'_> {
    fn bundle_directory(&self) -> Result<Option<PathBuf>, MediaToolsError> {
        Ok(Some(self.fixture.0.clone()))
    }

    fn resolve(&self, tool: MediaToolKind) -> Option<PathBuf> {
        self.path_calls.borrow_mut().push(tool);
        complete_resolver().resolve(tool)
    }
}

#[test]
fn complete_bundle_resolves_without_launching_tools_or_querying_path() {
    let fixture = BundleFixture::new();
    // Neither fixture is an executable. Discovery must not attempt to run them.
    fixture.complete();
    let resolver = BundleResolver::new(&fixture);
    let tools = discover_with(&resolver).unwrap();
    assert_eq!(tools.ffmpeg, fixture.tool(MediaToolKind::Ffmpeg));
    assert_eq!(tools.ffprobe, fixture.tool(MediaToolKind::Ffprobe));
    assert_eq!(tools.video_encoders, VideoEncoderCapabilities::default());
    assert!(resolver.path_calls.borrow().is_empty());
}

#[test]
fn missing_executable_after_discovery_is_diagnosed_by_the_media_operation() {
    use crate::media::{
        probe::{MediaProbeError, probe_media},
        process::{MediaProcess, MediaProcessStartError},
    };
    let fixture = BundleFixture::new();
    fixture.complete();
    let tools = discover_with(&BundleResolver::new(&fixture)).unwrap();
    // Remove the discovery fixtures instead of launching invalid .exe files on Windows.
    fs::remove_file(&tools.ffmpeg).unwrap();
    fs::remove_file(&tools.ffprobe).unwrap();
    assert!(matches!(
        probe_media(&tools, &fixture.0.join("source.mkv")),
        Err(MediaProbeError::LaunchFailed(std::io::ErrorKind::NotFound))
    ));
    assert!(matches!(
        MediaProcess::start(
            MediaProcessCommand::new(&tools.ffmpeg).args(["-hide_banner", "-encoders"])
        ),
        Err(MediaProcessStartError::ProcessLaunchFailed(
            std::io::ErrorKind::NotFound
        ))
    ));
}

#[test]
fn absent_bundle_uses_path_pair() {
    let fixture = BundleFixture::new();
    let resolver = BundleResolver::new(&fixture);
    let tools = discover_with(&resolver).unwrap();
    assert_eq!(tools.ffmpeg, PathBuf::from("/tools/ffmpeg"));
    assert_eq!(tools.ffprobe, PathBuf::from("/tools/ffprobe"));
    assert_eq!(
        *resolver.path_calls.borrow(),
        vec![MediaToolKind::Ffmpeg, MediaToolKind::Ffprobe]
    );
}

#[test]
fn either_partial_bundle_fails_without_mixing_or_probing_path_tools() {
    for (present, missing) in [
        (MediaToolKind::Ffmpeg, MediaToolKind::Ffprobe),
        (MediaToolKind::Ffprobe, MediaToolKind::Ffmpeg),
    ] {
        let fixture = BundleFixture::new();
        fixture.add(present);
        let resolver = BundleResolver::new(&fixture);
        let error = discover_with(&resolver).unwrap_err();
        assert_eq!(
            error,
            MediaToolsError::PartialBundle {
                directory: fixture.0.clone(),
                missing
            }
        );
        assert!(resolver.path_calls.borrow().is_empty());
    }
}

#[test]
fn directory_in_bundle_is_rejected_without_path_fallback() {
    for tool in [MediaToolKind::Ffmpeg, MediaToolKind::Ffprobe] {
        let fixture = BundleFixture::new();
        fixture.complete();
        fs::remove_file(fixture.tool(tool)).unwrap();
        fs::create_dir(fixture.tool(tool)).unwrap();
        let resolver = BundleResolver::new(&fixture);
        let error = discover_with(&resolver).unwrap_err();
        assert_eq!(
            error,
            MediaToolsError::ValidationFailed {
                tool,
                path: fixture.tool(tool),
                reason: MediaToolValidationError::NotAFile,
            }
        );
        assert!(resolver.path_calls.borrow().is_empty());
    }
}

#[test]
fn retry_observes_repaired_bundle_and_invalidates_path_capabilities() {
    let fixture = BundleFixture::new();
    let resolver = BundleResolver::new(&fixture);
    let mut cache = VideoEncoderCapabilityCache::default();
    let detector = FakeCapabilityDetector::new(VideoEncoderCapabilities::default());
    let path_tools = discover_with(&resolver).unwrap();
    cache.get_or_detect(&path_tools.ffmpeg, &detector);
    fixture.add(MediaToolKind::Ffmpeg);
    assert!(matches!(
        discover_with(&resolver),
        Err(MediaToolsError::PartialBundle { .. })
    ));
    fixture.add(MediaToolKind::Ffprobe);
    let bundle_tools = discover_with(&resolver).unwrap();
    cache.get_or_detect(&bundle_tools.ffmpeg, &detector);
    cache.get_or_detect(&bundle_tools.ffmpeg, &detector);
    assert_eq!(
        *detector.calls.borrow(),
        vec![path_tools.ffmpeg, bundle_tools.ffmpeg]
    );
}

#[test]
fn replacing_bundled_ffmpeg_invalidates_cached_capabilities() {
    let fixture = BundleFixture::new();
    fixture.complete();
    let path = fixture.tool(MediaToolKind::Ffmpeg);
    let mut cache = VideoEncoderCapabilityCache::default();
    let detector = FakeCapabilityDetector::new(VideoEncoderCapabilities::default());
    cache.get_or_detect(&path, &detector);
    fs::write(
        &path,
        b"different replacement executable with different length",
    )
    .unwrap();
    cache.get_or_detect(&path, &detector);
    assert_eq!(*detector.calls.borrow(), vec![path.clone(), path]);
}

#[test]
fn invalid_bundle_error_reaches_existing_user_error_owner() {
    use crate::media::error::{MediaError, MediaErrorKind};
    let error = MediaError::from_tools_error(&MediaToolsError::PartialBundle {
        directory: PathBuf::from("/Apollo installation"),
        missing: MediaToolKind::Ffprobe,
    });
    assert_eq!(error.kind(), MediaErrorKind::IncompleteMediaToolsBundle);
    assert!(
        error
            .guidance()
            .unwrap()
            .contains("both FFmpeg and FFprobe")
    );
    assert!(error.diagnostic().unwrap().contains("/Apollo installation"));
    assert!(!error.guidance().unwrap().contains("PATH"));
}

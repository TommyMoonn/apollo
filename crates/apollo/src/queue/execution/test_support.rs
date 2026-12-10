//! Deterministic scheduler fixtures for engine and presentation regressions.
use crate::queue::{JobId, MediaQueue, QueuedOperation};
use ::media::{
    media::{
        container::MediaContainer,
        execution::ProcessControl,
        intake::SourceIdentity,
        model::{AudioStream, MediaFile, MediaStream, StreamKind, VideoStream},
        process::{MediaProcessCommand, MediaProcessStartError, MediaProcessState},
        tools::{MediaTools, VideoEncoderCapability},
    },
    remux::model::RemuxRequest,
    upscale::model::{
        UpscaleEncoderSettings, UpscaleRequest, UpscaleTarget, VideoCodec, VideoEncoderSelection,
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

static NEXT_TEST_DIRECTORY: AtomicUsize = AtomicUsize::new(0);

// Keep the injected launcher seam private in production. Presentation tests can
// drive the same deterministic scheduler transitions without a real child process.
pub(crate) fn start<F, P>(
    queue: &mut MediaQueue,
    tools: &MediaTools,
    ready: bool,
    launcher: &mut F,
) -> bool
where
    F: FnMut(JobId, MediaProcessCommand) -> Result<P, MediaProcessStartError>,
    P: ProcessControl + 'static,
{
    queue.start_with_launcher(tools, ready, launcher)
}

pub(crate) fn poll<F, P>(queue: &mut MediaQueue, tools: &MediaTools, ready: bool, launcher: &mut F)
where
    F: FnMut(JobId, MediaProcessCommand) -> Result<P, MediaProcessStartError>,
    P: ProcessControl + 'static,
{
    queue.poll_with_launcher(Some(tools), ready, launcher);
}

pub(crate) fn media(directory: &TestDirectory, file_name: &str) -> (SourceIdentity, MediaFile) {
    let path = directory.path().join(file_name);
    fs::write(&path, b"source").unwrap();
    let identity = SourceIdentity::read(&path).unwrap();
    (
        identity,
        MediaFile {
            path,
            duration: Some(std::time::Duration::from_secs(10)),
            streams: vec![
                MediaStream {
                    stream_index: 0,
                    kind: StreamKind::Video,
                    codec: Some("h264".to_owned()),
                },
                MediaStream {
                    stream_index: 1,
                    kind: StreamKind::Audio,
                    codec: Some("aac".to_owned()),
                },
            ],
            video_streams: Vec::new(),
            audio_streams: vec![AudioStream {
                stream_index: 1,
                codec: Some("aac".to_owned()),
                channels: Some(2),
                channel_layout: Some("stereo".to_owned()),
                title: None,
                language: None,
            }],
        },
    )
}

pub(crate) fn video_media(directory: &TestDirectory) -> (SourceIdentity, MediaFile) {
    let (identity, mut media) = media(directory, "source.mkv");
    media.video_streams.push(VideoStream {
        stream_index: 0,
        codec: Some("h264".to_owned()),
        width: Some(320),
        height: Some(180),
        frame_rate: None,
        format: Default::default(),
    });
    (identity, media)
}

pub(crate) fn upscale(
    media: &MediaFile,
    output: PathBuf,
    selection: VideoEncoderSelection,
    capability: VideoEncoderCapability,
) -> QueuedOperation {
    let mut encoder_settings = UpscaleEncoderSettings::default();
    encoder_settings.set_selection(selection);
    QueuedOperation::Upscale(UpscaleRequest {
        input: media.path.clone(),
        output,
        target: UpscaleTarget::Custom {
            max_width: 640,
            max_height: 360,
        },
        codec: VideoCodec::H264,
        encoder_settings,
        nvenc_capability: capability,
    })
}

pub(crate) fn remux(media: &MediaFile, output: PathBuf) -> QueuedOperation {
    QueuedOperation::Remux(RemuxRequest {
        input: media.path.clone(),
        output,
        container: MediaContainer::Matroska,
    })
}

pub(crate) fn tools(directory: &TestDirectory) -> MediaTools {
    MediaTools::new(
        directory.path().join("fake-ffmpeg"),
        directory.path().join("fake-ffprobe"),
    )
}

#[derive(Clone)]
pub(crate) struct FakeProcessControl {
    state: Arc<Mutex<MediaProcessState>>,
    progress: Arc<Mutex<Vec<String>>>,
    defer_cancellation: bool,
}

impl FakeProcessControl {
    pub(crate) fn running() -> Self {
        Self {
            state: Arc::new(Mutex::new(MediaProcessState::Running)),
            progress: Arc::new(Mutex::new(Vec::new())),
            defer_cancellation: false,
        }
    }

    pub(crate) fn deferred_cancellation() -> Self {
        Self {
            defer_cancellation: true,
            ..Self::running()
        }
    }

    pub(crate) fn report_progress(&self, lines: impl IntoIterator<Item = String>) {
        self.progress.lock().unwrap().extend(lines);
    }

    pub(crate) fn set_state(&self, state: MediaProcessState) {
        *self.state.lock().unwrap() = state;
    }
}

impl ProcessControl for FakeProcessControl {
    fn state(&self) -> MediaProcessState {
        self.state.lock().unwrap().clone()
    }

    fn cancel(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if *state != MediaProcessState::Running {
            return false;
        }
        if !self.defer_cancellation {
            *state = MediaProcessState::Cancelled;
        }
        true
    }

    fn diagnostic_stderr(&self) -> String {
        String::new()
    }

    fn drain_progress(&self) -> Vec<String> {
        std::mem::take(&mut *self.progress.lock().unwrap())
    }
}

pub(crate) struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    pub(crate) fn new(label: &str) -> Self {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "apollo-queue-test-{}-{sequence}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

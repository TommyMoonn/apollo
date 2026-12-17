//! Bounded full-resolution frame extraction and decoding, independent of native publication.
use std::{fmt, io::Cursor, path::PathBuf};

use crate::media::{
    error::{MediaError, MediaOutputContainer},
    execution::{MediaExecutionFailure, ProcessControl},
    intake::SourceIdentity,
    model::MediaFile,
    process::{
        MediaProcess, MediaProcessCommand, MediaProcessFailure, MediaProcessStartError,
        MediaProcessState, MediaProcessWake,
    },
    tools::MediaTools,
};

use super::{
    command::build_copy_frame_invocation, model::FramePosition, validation::validate_frame_position,
};

const COPY_FRAME_MAX_RGBA_BYTES: usize = 256 * 1024 * 1024;
const COPY_FRAME_DECODE_ALLOCATION_LIMIT_BYTES: u64 = 512 * 1024 * 1024;
const PNG_OVERHEAD_ALLOWANCE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyFrameRequest {
    pub source_identity: SourceIdentity,
    pub input: PathBuf,
    pub video_stream_index: u32,
    pub position: FramePosition,
    pub source_size: [u32; 2],
    stdout_limit: usize,
}

impl CopyFrameRequest {
    pub fn new(
        source_identity: &SourceIdentity,
        media: &MediaFile,
        position: FramePosition,
    ) -> Result<Self, CopyFrameError> {
        let source = validated_copy_source(media, position)?;

        Ok(Self {
            source_identity: source_identity.clone(),
            input: media.path.clone(),
            video_stream_index: source.video_stream_index,
            position,
            source_size: source.size,
            stdout_limit: source.stdout_limit,
        })
    }

    pub fn stdout_limit(&self) -> usize {
        self.stdout_limit
    }
}

pub fn copy_frame_action_eligible(media: &MediaFile, position: FramePosition) -> bool {
    selected_copy_source(media, position).is_ok()
}

struct ValidatedCopySource {
    video_stream_index: u32,
    size: [u32; 2],
    stdout_limit: usize,
}

fn validated_copy_source(
    media: &MediaFile,
    position: FramePosition,
) -> Result<ValidatedCopySource, CopyFrameError> {
    let (video_stream_index, size) = selected_copy_source(media, position)?;
    let rgba_bytes = checked_rgba_bytes(size)?;
    let stdout_limit = rgba_bytes
        .checked_add(size[1] as usize)
        .and_then(|bytes| bytes.checked_add(PNG_OVERHEAD_ALLOWANCE_BYTES))
        .ok_or(CopyFrameError::FrameTooLarge {
            size,
            maximum_bytes: COPY_FRAME_MAX_RGBA_BYTES,
        })?;
    Ok(ValidatedCopySource {
        video_stream_index,
        size,
        stdout_limit,
    })
}

fn selected_copy_source(
    media: &MediaFile,
    position: FramePosition,
) -> Result<(u32, [u32; 2]), CopyFrameError> {
    validate_frame_position(position, media.duration)
        .map_err(|error| CopyFrameError::InvalidPosition(error.to_string()))?;
    let video = media
        .video_streams
        .first()
        .ok_or(CopyFrameError::MissingVideoStream)?;
    let size = [
        video.width.ok_or(CopyFrameError::MissingDimensions)?,
        video.height.ok_or(CopyFrameError::MissingDimensions)?,
    ];
    if size.contains(&0) {
        return Err(CopyFrameError::MissingDimensions);
    }
    Ok((video.stream_index, size))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyFrameImage {
    size: [u32; 2],
    rgba: Vec<u8>,
}

impl CopyFrameImage {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

/// Shared copy-action error contract used by extraction and platform publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyFrameError {
    MissingVideoStream,
    MissingDimensions,
    InvalidPosition(String),
    FrameTooLarge {
        size: [u32; 2],
        maximum_bytes: usize,
    },
    Start(MediaProcessStartError),
    Process {
        reason: MediaProcessFailure,
        diagnostic: String,
    },
    Decode(String),
    Clipboard(String),
    WorkerStart(std::io::ErrorKind),
    WorkerStopped,
    AlreadyRunning,
    Cancelled,
}

impl CopyFrameError {
    pub fn user_error(&self) -> MediaError {
        match self {
            Self::MissingVideoStream => MediaError::missing_stream(self.to_string()),
            Self::FrameTooLarge { .. } => MediaError::frame_too_large(self.to_string()),
            Self::Start(error) => MediaError::from_process_start_error(error),
            Self::Process { reason, diagnostic } => MediaError::from_execution_failure(
                &MediaExecutionFailure::Process {
                    reason: reason.clone(),
                    diagnostic: diagnostic.clone(),
                },
                MediaOutputContainer::Other,
            ),
            Self::Cancelled => MediaError::cancelled(),
            Self::MissingDimensions
            | Self::InvalidPosition(_)
            | Self::Decode(_)
            | Self::Clipboard(_)
            | Self::WorkerStart(_)
            | Self::WorkerStopped
            | Self::AlreadyRunning => MediaError::clipboard_unavailable(self.to_string()),
        }
    }
}

impl fmt::Display for CopyFrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingVideoStream => formatter.write_str("the source has no video stream"),
            Self::MissingDimensions => {
                formatter.write_str("the source video dimensions are unavailable")
            }
            Self::InvalidPosition(reason) => {
                write!(formatter, "the selected frame is invalid: {reason}")
            }
            Self::FrameTooLarge {
                size,
                maximum_bytes,
            } => write!(
                formatter,
                "the {} x {} frame exceeds the safe {} MiB decoded-image limit",
                size[0],
                size[1],
                maximum_bytes / (1024 * 1024)
            ),
            Self::Start(error) => write!(formatter, "copy-frame process could not start: {error}"),
            Self::Process { reason, .. } => {
                write!(formatter, "copy-frame process failed: {reason:?}")
            }
            Self::Decode(reason) => {
                write!(formatter, "copied frame could not be decoded: {reason}")
            }
            Self::Clipboard(reason) => write!(formatter, "clipboard publication failed: {reason}"),
            Self::WorkerStart(kind) => {
                write!(formatter, "copy-frame worker could not start ({kind:?})")
            }
            Self::WorkerStopped => formatter.write_str("copy-frame worker stopped unexpectedly"),
            Self::AlreadyRunning => formatter.write_str("a frame copy is already running"),
            Self::Cancelled => formatter.write_str("frame copy was cancelled"),
        }
    }
}

impl std::error::Error for CopyFrameError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyFrameCompletion {
    pub request: CopyFrameRequest,
    pub result: Result<Vec<u8>, CopyFrameError>,
}

pub struct CopyFrameExtraction {
    request: CopyFrameRequest,
    process: Option<Box<dyn CopyFrameProcessControl>>,
}

#[derive(Debug, Default)]
pub struct CopyFrameExtractionOwner {
    active: Option<CopyFrameExtraction>,
}

impl CopyFrameExtractionOwner {
    pub fn start(
        &mut self,
        tools: &MediaTools,
        request: CopyFrameRequest,
        wake: MediaProcessWake,
    ) -> Result<(), CopyFrameError> {
        if self.active.is_some() {
            return Err(CopyFrameError::AlreadyRunning);
        }
        self.active = Some(
            CopyFrameExtraction::start_with_wake(tools, request, wake)
                .map_err(CopyFrameError::Start)?,
        );
        Ok(())
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn poll(&mut self) -> Option<CopyFrameCompletion> {
        let completion = self.active.as_mut()?.poll()?;
        self.active = None;
        Some(completion)
    }

    /// Request cancellation but retain the process until its terminal notification.
    pub fn request_cancel(&self) {
        if let Some(active) = &self.active {
            active.cancel();
        }
    }

    pub fn poll_shutdown(&mut self) -> bool {
        self.poll();
        self.active.is_none()
    }

    pub fn cancel(&mut self) -> bool {
        let Some(active) = self.active.take() else {
            return false;
        };
        active.cancel()
    }
}

trait CopyFrameProcessControl: ProcessControl {
    fn captured_stdout_bytes(&self) -> Vec<u8>;
}

impl CopyFrameProcessControl for MediaProcess {
    fn captured_stdout_bytes(&self) -> Vec<u8> {
        MediaProcess::captured_stdout_bytes(self)
    }
}

impl fmt::Debug for CopyFrameExtraction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CopyFrameExtraction")
            .field("request", &self.request)
            .field("running", &self.process.is_some())
            .finish()
    }
}

impl CopyFrameExtraction {
    pub fn start_with_wake(
        tools: &MediaTools,
        request: CopyFrameRequest,
        wake: MediaProcessWake,
    ) -> Result<Self, MediaProcessStartError> {
        Self::start_with_launcher(tools, request, move |command| {
            MediaProcess::launch_with_wake(command, wake)
        })
    }

    pub fn cancel(&self) -> bool {
        self.process
            .as_ref()
            .is_some_and(|process| process.cancel())
    }

    pub fn poll(&mut self) -> Option<CopyFrameCompletion> {
        let state = self.process.as_ref()?.state();
        if !state.is_terminal() {
            return None;
        }
        let process = self
            .process
            .take()
            .expect("copy-frame process exists while terminal output is settled");
        let result = match state {
            MediaProcessState::Completed => Ok(process.captured_stdout_bytes()),
            MediaProcessState::Failed(MediaProcessFailure::Start(error)) => {
                Err(CopyFrameError::Start(error))
            }
            MediaProcessState::Failed(reason) => Err(CopyFrameError::Process {
                reason,
                diagnostic: process.diagnostic_stderr(),
            }),
            MediaProcessState::Cancelled => Err(CopyFrameError::Cancelled),
            MediaProcessState::Starting | MediaProcessState::Running => {
                unreachable!("running copy-frame work returned above")
            }
        };
        Some(CopyFrameCompletion {
            request: self.request.clone(),
            result,
        })
    }

    fn start_with_launcher<F, P>(
        tools: &MediaTools,
        request: CopyFrameRequest,
        launcher: F,
    ) -> Result<Self, MediaProcessStartError>
    where
        F: FnOnce(MediaProcessCommand) -> Result<P, MediaProcessStartError>,
        P: CopyFrameProcessControl + 'static,
    {
        let invocation = build_copy_frame_invocation(&request);
        let stdout_limit = request.stdout_limit();
        let process = launcher(
            MediaProcessCommand::new(&tools.ffmpeg)
                .args(invocation.args)
                .captured_stdout_limit(stdout_limit),
        )?;
        Ok(Self {
            request,
            process: Some(Box::new(process)),
        })
    }
}

pub fn decode_copy_frame_png(
    bytes: &[u8],
    expected_size: [u32; 2],
) -> Result<CopyFrameImage, CopyFrameError> {
    checked_rgba_bytes(expected_size)?;
    let maximum_edge = expected_size[0].max(expected_size[1]);
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(maximum_edge);
    limits.max_image_height = Some(maximum_edge);
    limits.max_alloc = Some(COPY_FRAME_DECODE_ALLOCATION_LIMIT_BYTES);
    reader.limits(limits);
    let rgba = reader
        .decode()
        .map_err(|error| CopyFrameError::Decode(error.to_string()))?
        .to_rgba8();
    let size = [rgba.width(), rgba.height()];
    let dimensions_match = size == expected_size || size == [expected_size[1], expected_size[0]];
    if !dimensions_match || rgba.as_raw().len() != checked_rgba_bytes(size)? {
        return Err(CopyFrameError::Decode(format!(
            "decoded dimensions {} x {} do not match source dimensions {} x {}",
            size[0], size[1], expected_size[0], expected_size[1]
        )));
    }
    Ok(CopyFrameImage {
        size,
        rgba: rgba.into_raw(),
    })
}

fn checked_rgba_bytes(size: [u32; 2]) -> Result<usize, CopyFrameError> {
    let bytes = usize::try_from(size[0])
        .ok()
        .and_then(|width| {
            usize::try_from(size[1])
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|bytes| size[0] > 0 && size[1] > 0 && *bytes <= COPY_FRAME_MAX_RGBA_BYTES)
        .ok_or(CopyFrameError::FrameTooLarge {
            size,
            maximum_bytes: COPY_FRAME_MAX_RGBA_BYTES,
        })?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Cursor,
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use image::{DynamicImage, ImageFormat, RgbaImage};

    use crate::{
        frame_capture::{
            command::build_copy_frame_invocation,
            model::{FrameTimeBase, FrameTimestamp, ResolvedFramePosition},
        },
        media::{
            error::MediaErrorKind,
            execution::ProcessControl,
            intake::SourceIdentity,
            model::{MediaFile, VideoStream},
            process::{MediaProcessFailure, MediaProcessState, MediaProcessWake},
            tools::MediaTools,
        },
    };

    use super::{
        COPY_FRAME_MAX_RGBA_BYTES, CopyFrameError, CopyFrameExtraction, CopyFrameExtractionOwner,
        CopyFrameProcessControl, CopyFrameRequest, checked_rgba_bytes, copy_frame_action_eligible,
        decode_copy_frame_png,
    };

    static NEXT_DIRECTORY: AtomicUsize = AtomicUsize::new(0);

    fn media(path: PathBuf, size: [u32; 2]) -> MediaFile {
        MediaFile {
            path,
            duration: Some(std::time::Duration::from_secs(30)),
            streams: Vec::new(),
            video_streams: vec![VideoStream {
                stream_index: 7,
                codec: Some("h264".to_owned()),
                width: Some(size[0]),
                height: Some(size[1]),
                frame_rate: None,
                format: Default::default(),
            }],
            audio_streams: Vec::new(),
        }
    }

    fn request(size: [u32; 2]) -> (PathBuf, CopyFrameRequest) {
        let directory = std::env::temp_dir().join(format!(
            "apollo-copy-frame-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("source.mp4");
        fs::write(&path, b"source").unwrap();
        let identity = SourceIdentity::read(&path).unwrap();
        let request = CopyFrameRequest::new(
            &identity,
            &media(path, size),
            FrameTimestamp::from_milliseconds(1_250).into(),
        )
        .unwrap();
        (directory, request)
    }

    fn png_bytes(size: [u32; 2]) -> Vec<u8> {
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(RgbaImage::new(size[0], size[1]))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn arguments(request: &CopyFrameRequest) -> Vec<String> {
        build_copy_frame_invocation(request)
            .args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn command_copies_one_exact_primary_frame_without_scaling_or_public_output() {
        let (directory, mut request) = request([1920, 1080]);
        request.position = ResolvedFramePosition::new(1001, FrameTimeBase::new(1, 24_000).unwrap())
            .unwrap()
            .into();
        let args = arguments(&request);

        assert!(args.windows(2).any(|pair| pair == ["-map", "0:7"]));
        assert!(args.windows(2).any(|pair| pair == ["-frames:v", "1"]));
        assert!(args.windows(2).any(|pair| pair == ["-an", "-c:v"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-compression_level", "1"])
        );
        assert!(args.windows(2).any(|pair| pair == ["-f", "image2pipe"]));
        assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
        assert!(!args.iter().any(|argument| argument == "-vf"));
        assert_eq!(args[1], request.position.ffmpeg_timestamp());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn checked_copy_allocation_accepts_4k_and_8k_and_rejects_unsafe_dimensions() {
        assert_eq!(checked_rgba_bytes([3840, 2160]).unwrap(), 33_177_600);
        assert_eq!(checked_rgba_bytes([7680, 4320]).unwrap(), 132_710_400);
        assert!(matches!(
            checked_rgba_bytes([16_384, 16_384]),
            Err(CopyFrameError::FrameTooLarge {
                maximum_bytes: COPY_FRAME_MAX_RGBA_BYTES,
                ..
            })
        ));
        assert!(checked_rgba_bytes([0, 1080]).is_err());
    }

    #[test]
    fn action_eligibility_defers_oversized_allocation_failure_to_request_preflight() {
        let (directory, normal_request) = request([1920, 1080]);
        let position = normal_request.position;
        let normal_media = media(normal_request.input.clone(), [1920, 1080]);
        assert!(copy_frame_action_eligible(&normal_media, position));

        let invalid_position = FrameTimestamp::from_milliseconds(30_000).into();
        assert!(!copy_frame_action_eligible(&normal_media, invalid_position));
        let mut missing_video = normal_media.clone();
        missing_video.video_streams.clear();
        assert!(!copy_frame_action_eligible(&missing_video, position));

        let oversized_media = media(normal_request.input.clone(), [16_384, 16_384]);
        assert!(copy_frame_action_eligible(&oversized_media, position));
        let error =
            CopyFrameRequest::new(&normal_request.source_identity, &oversized_media, position)
                .unwrap_err();
        assert!(matches!(error, CopyFrameError::FrameTooLarge { .. }));
        assert_eq!(
            error.user_error().kind(),
            MediaErrorKind::FrameTooLargeToCopy
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn decode_requires_the_full_expected_dimensions_without_downscaling() {
        let image = decode_copy_frame_png(&png_bytes([4, 2]), [4, 2]).unwrap();
        assert_eq!(image.size(), [4, 2]);
        assert_eq!(image.rgba().len(), 4 * 2 * 4);
        assert!(decode_copy_frame_png(&png_bytes([2, 1]), [4, 2]).is_err());
        assert!(decode_copy_frame_png(b"invalid PNG", [4, 2]).is_err());
        assert!(matches!(
            decode_copy_frame_png(&[], [16_384, 16_384]),
            Err(CopyFrameError::FrameTooLarge { .. })
        ));
        let rotated = decode_copy_frame_png(&png_bytes([2, 4]), [4, 2]).unwrap();
        assert_eq!(rotated.size(), [2, 4]);
        assert_eq!(rotated.rgba().len(), 32);
    }

    #[test]
    fn extraction_returns_exact_png_bytes_with_the_original_request() {
        let (directory, request) = request([4, 2]);
        let payload = png_bytes([4, 2]);
        let mut extraction = CopyFrameExtraction::start_with_launcher(
            &MediaTools::new("resolved-ffmpeg", "resolved-ffprobe"),
            request.clone(),
            |_| Ok(FakeProcess::completed(payload.clone())),
        )
        .unwrap();

        let completion = extraction.poll().unwrap();
        assert_eq!(completion.request, request);
        assert_eq!(completion.result, Ok(payload));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn extraction_failure_retains_diagnostic_and_active_owner_rejects_competition() {
        let (directory, request) = request([4, 2]);
        let mut failed = CopyFrameExtraction::start_with_launcher(
            &MediaTools::new("resolved-ffmpeg", "resolved-ffprobe"),
            request.clone(),
            |_| {
                Ok(FakeProcess::failed(
                    MediaProcessFailure::Exit(Some(9)),
                    "decoder failed",
                ))
            },
        )
        .unwrap();
        assert!(matches!(
            failed.poll().unwrap().result,
            Err(CopyFrameError::Process { diagnostic, .. }) if diagnostic == "decoder failed"
        ));

        let process = FakeProcess::running();
        let process_state = Arc::clone(&process.state);
        let active = CopyFrameExtraction::start_with_launcher(
            &MediaTools::new("resolved-ffmpeg", "resolved-ffprobe"),
            request.clone(),
            |_| Ok(process),
        )
        .unwrap();
        let mut owner = CopyFrameExtractionOwner {
            active: Some(active),
        };
        assert!(matches!(
            owner.start(
                &MediaTools::new("other-ffmpeg", "other-ffprobe"),
                request,
                MediaProcessWake::default(),
            ),
            Err(CopyFrameError::AlreadyRunning)
        ));
        // Retirement must retain the process slot until its terminal result is drained.
        owner.request_cancel();
        assert_eq!(*process_state.lock().unwrap(), MediaProcessState::Cancelled);
        assert!(owner.is_active());
        assert!(matches!(
            owner.poll().unwrap().result,
            Err(CopyFrameError::Cancelled)
        ));
        assert!(!owner.is_active());
        fs::remove_dir_all(directory).unwrap();
    }

    struct FakeProcess {
        state: Arc<Mutex<MediaProcessState>>,
        stdout: Vec<u8>,
        diagnostic: String,
    }

    impl FakeProcess {
        fn running() -> Self {
            Self {
                state: Arc::new(Mutex::new(MediaProcessState::Running)),
                stdout: Vec::new(),
                diagnostic: String::new(),
            }
        }

        fn completed(stdout: Vec<u8>) -> Self {
            Self {
                state: Arc::new(Mutex::new(MediaProcessState::Completed)),
                stdout,
                diagnostic: String::new(),
            }
        }

        fn failed(reason: MediaProcessFailure, diagnostic: &str) -> Self {
            Self {
                state: Arc::new(Mutex::new(MediaProcessState::Failed(reason))),
                stdout: Vec::new(),
                diagnostic: diagnostic.to_owned(),
            }
        }
    }

    impl ProcessControl for FakeProcess {
        fn state(&self) -> MediaProcessState {
            self.state.lock().unwrap().clone()
        }

        fn cancel(&self) -> bool {
            let mut state = self.state.lock().unwrap();
            if *state != MediaProcessState::Running {
                return false;
            }
            *state = MediaProcessState::Cancelled;
            true
        }

        fn diagnostic_stderr(&self) -> String {
            self.diagnostic.clone()
        }

        fn take_progress(&self) -> Option<crate::media::progress::MediaProgress> {
            None
        }
    }

    impl CopyFrameProcessControl for FakeProcess {
        fn captured_stdout_bytes(&self) -> Vec<u8> {
            self.stdout.clone()
        }
    }
}

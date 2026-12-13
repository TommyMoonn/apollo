use std::{
    fmt, io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use serde::Deserialize;

use super::{
    model::{
        AudioStream, FrameRate, MediaFile, MediaStream, StreamKind, VideoFormat, VideoStream,
        pixel_format_bit_depth,
    },
    process::{
        MediaProcess, MediaProcessCommand, MediaProcessFailure, MediaProcessStartError,
        MediaProcessState, MediaProcessWake,
    },
    tools::MediaTools,
};

// Keep complete metadata, including all stream types and tags. Allow generous
// headroom for unusual inventories while bounding a broken probe.
const PROBE_JSON_LIMIT: usize = 16 * 1024 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaProbeError {
    LaunchFailed(io::ErrorKind),
    ProcessFailed(MediaProcessStartError),
    ReadFailed(io::ErrorKind),
    TimedOut,
    OutputTooLarge,
    Cancelled,
    FfprobeFailed {
        code: Option<i32>,
        diagnostic: String,
    },
    InvalidOutput {
        message: String,
        line: usize,
        column: usize,
    },
}

impl fmt::Display for MediaProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LaunchFailed(kind) => write!(f, "FFprobe could not start ({kind:?})"),
            Self::ProcessFailed(error) => write!(f, "FFprobe could not start: {error}"),
            Self::ReadFailed(kind) => write!(f, "FFprobe output could not be read ({kind:?})"),
            Self::TimedOut => write!(f, "FFprobe inspection timed out."),
            Self::OutputTooLarge => {
                write!(f, "FFprobe metadata exceeded the inspection size limit.")
            }
            Self::Cancelled => write!(f, "Media inspection was cancelled."),
            Self::FfprobeFailed {
                code: Some(code), ..
            } => {
                write!(f, "FFprobe exited with status code {code}")
            }
            Self::FfprobeFailed { code: None, .. } => {
                write!(f, "FFprobe exited unsuccessfully")
            }
            Self::InvalidOutput {
                message,
                line,
                column,
            } => write!(
                f,
                "FFprobe returned invalid JSON at line {line}, column {column}: {message}"
            ),
        }
    }
}

impl std::error::Error for MediaProbeError {}

#[derive(Debug, Deserialize)]
struct RawProbe {
    #[serde(default)]
    streams: Vec<RawStream>,
    format: Option<RawFormat>,
}

#[derive(Debug, Deserialize)]
struct RawFormat {
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawStream {
    index: u32,
    codec_type: Option<String>,
    codec_name: Option<String>,
    duration: Option<String>,
    channels: Option<u32>,
    channel_layout: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    tags: Option<RawTags>,
    pix_fmt: Option<String>,
    bits_per_raw_sample: Option<String>,
    color_range: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawTags {
    title: Option<String>,
    language: Option<String>,
}

pub fn probe_media(tools: &MediaTools, path: &Path) -> Result<MediaFile, MediaProbeError> {
    probe_media_cancellable(tools, path, &AtomicBool::new(false))
}

pub(super) fn probe_media_cancellable(
    tools: &MediaTools,
    path: &Path,
    cancellation: &AtomicBool,
) -> Result<MediaFile, MediaProbeError> {
    run_probe(
        ffprobe_command(&tools.ffprobe, path),
        path,
        cancellation,
        PROBE_TIMEOUT,
        PROBE_JSON_LIMIT,
    )
}

fn run_probe(
    command: MediaProcessCommand,
    path: &Path,
    cancellation: &AtomicBool,
    timeout: Duration,
    limit: usize,
) -> Result<MediaFile, MediaProbeError> {
    if cancellation.load(Ordering::Acquire) {
        return Err(MediaProbeError::Cancelled);
    }
    let started = Instant::now();
    let mut process = MediaProcess::launch_with_wake(
        command.captured_stdout_limit(limit),
        MediaProcessWake::default(),
    )
    .map_err(probe_start_error)?;
    loop {
        let state = process.state();
        let failure = if cancellation.load(Ordering::Acquire) {
            Some(MediaProbeError::Cancelled)
        } else if process.captured_stdout_truncated() {
            Some(MediaProbeError::OutputTooLarge)
        } else if started.elapsed() >= timeout && !state.is_terminal() {
            Some(MediaProbeError::TimedOut)
        } else {
            None
        };
        if let Some(error) = failure {
            process.stop_and_wait();
            return Err(error);
        }
        match state {
            MediaProcessState::Starting | MediaProcessState::Running => {
                thread::sleep(PROBE_POLL_INTERVAL)
            }
            MediaProcessState::Completed => {
                return parse_ffprobe_json(path, &process.captured_stdout_bytes());
            }
            MediaProcessState::Failed(MediaProcessFailure::Start(error)) => {
                return Err(probe_start_error(error));
            }
            MediaProcessState::Failed(MediaProcessFailure::Exit(code)) => {
                return Err(MediaProbeError::FfprobeFailed {
                    code,
                    diagnostic: process.diagnostic_stderr(),
                });
            }
            MediaProcessState::Failed(MediaProcessFailure::Io(kind)) => {
                return Err(MediaProbeError::ReadFailed(kind));
            }
            MediaProcessState::Cancelled => return Err(MediaProbeError::Cancelled),
        }
    }
}

fn probe_start_error(error: MediaProcessStartError) -> MediaProbeError {
    match error {
        MediaProcessStartError::ProcessLaunchFailed(kind) => MediaProbeError::LaunchFailed(kind),
        other => MediaProbeError::ProcessFailed(other),
    }
}

pub fn parse_ffprobe_json(path: &Path, json: &[u8]) -> Result<MediaFile, MediaProbeError> {
    let raw: RawProbe =
        serde_json::from_slice(json).map_err(|error| MediaProbeError::InvalidOutput {
            message: error.to_string(),
            line: error.line(),
            column: error.column(),
        })?;

    Ok(normalize_probe(path, raw))
}

fn ffprobe_command(executable: &Path, input: &Path) -> MediaProcessCommand {
    MediaProcessCommand::new(executable)
        .args([
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
        ])
        .arg(input)
}

fn normalize_probe(path: &Path, raw: RawProbe) -> MediaFile {
    let duration = raw
        .format
        .and_then(|format| format.duration)
        .and_then(|duration| parse_duration(&duration));

    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();
    let mut streams = Vec::with_capacity(raw.streams.len());

    for stream in raw.streams {
        let kind = stream_kind(stream.codec_type.as_deref());
        let codec = nonempty(stream.codec_name);
        streams.push(MediaStream {
            stream_index: stream.index,
            kind,
            codec: codec.clone(),
        });

        match kind {
            StreamKind::Video => video_streams.push(VideoStream {
                stream_index: stream.index,
                codec,
                width: stream.width,
                height: stream.height,
                format: VideoFormat {
                    bit_depth: stream
                        .pix_fmt
                        .as_deref()
                        .and_then(pixel_format_bit_depth)
                        .or_else(|| {
                            stream
                                .bits_per_raw_sample
                                .as_deref()?
                                .parse::<u8>()
                                .ok()
                                .filter(|depth| *depth > 0)
                        }),
                    pixel_format: known_metadata(stream.pix_fmt),
                    color_range: known_metadata(stream.color_range),
                    color_space: known_metadata(stream.color_space),
                    color_transfer: known_metadata(stream.color_transfer),
                    color_primaries: known_metadata(stream.color_primaries),
                },
                frame_rate: stream
                    .avg_frame_rate
                    .as_deref()
                    .and_then(parse_frame_rate)
                    .or_else(|| stream.r_frame_rate.as_deref().and_then(parse_frame_rate)),
            }),
            StreamKind::Audio => {
                let tags = stream.tags.unwrap_or_default();
                audio_streams.push(AudioStream {
                    stream_index: stream.index,
                    duration: stream.duration.as_deref().and_then(parse_duration),
                    codec,
                    channels: stream.channels,
                    channel_layout: nonempty(stream.channel_layout),
                    title: nonempty(tags.title),
                    language: nonempty(tags.language),
                });
            }
            _ => {}
        }
    }

    MediaFile {
        path: path.to_path_buf(),
        duration,
        streams,
        video_streams,
        audio_streams,
    }
}

fn stream_kind(codec_type: Option<&str>) -> StreamKind {
    match codec_type {
        Some("video") => StreamKind::Video,
        Some("audio") => StreamKind::Audio,
        Some("subtitle") => StreamKind::Subtitle,
        Some("data") => StreamKind::Data,
        Some("attachment") => StreamKind::Attachment,
        _ => StreamKind::Unknown,
    }
}

fn parse_duration(value: &str) -> Option<Duration> {
    let seconds = value.parse::<f64>().ok()?;
    Duration::try_from_secs_f64(seconds).ok()
}

fn parse_frame_rate(value: &str) -> Option<FrameRate> {
    let (numerator, denominator) = value.split_once('/')?;
    FrameRate::new(numerator.parse().ok()?, denominator.parse().ok()?)
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

fn known_metadata(value: Option<String>) -> Option<String> {
    value.filter(|value| !matches!(value.trim(), "" | "unknown" | "unspecified" | "N/A"))
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsStr, path::Path};

    use super::{MediaProbeError, ffprobe_command, parse_frame_rate};
    use crate::media::model::FrameRate;

    #[test]
    fn ffprobe_command_requests_json_format_and_stream_metadata() {
        let command = ffprobe_command(Path::new("/tools/ffprobe"), Path::new("input file.mkv"));
        let args = command.arguments();

        assert_eq!(command.program().as_os_str(), OsStr::new("/tools/ffprobe"));
        assert_eq!(
            args,
            [
                OsStr::new("-v"),
                OsStr::new("error"),
                OsStr::new("-show_format"),
                OsStr::new("-show_streams"),
                OsStr::new("-of"),
                OsStr::new("json"),
                OsStr::new("input file.mkv"),
            ]
        );
    }

    fn fixture_command(script: &str) -> super::MediaProcessCommand {
        #[cfg(windows)]
        {
            super::MediaProcessCommand::new("cmd.exe").args(["/D", "/S", "/C", script])
        }
        #[cfg(not(windows))]
        {
            super::MediaProcessCommand::new("sh").args(["-c", script])
        }
    }

    #[test]
    fn ffprobe_failure_retains_stderr_for_diagnostics() {
        let script = if cfg!(windows) {
            "1>&2 echo probe-failure& exit /b 7"
        } else {
            "printf 'probe-failure' >&2; exit 7"
        };
        let error = super::run_probe(
            fixture_command(script),
            Path::new("fixture"),
            &super::AtomicBool::new(false),
            super::PROBE_TIMEOUT,
            1024,
        )
        .unwrap_err();
        assert!(matches!(error, MediaProbeError::FfprobeFailed {
            code: Some(7), diagnostic
        } if diagnostic.trim() == "probe-failure"));
    }

    #[test]
    fn complete_json_is_accepted_but_a_valid_truncated_tail_is_rejected() {
        // The oversized payload ends in a complete JSON document. Parsing
        // only the retained tail would silently accept the wrong inventory.
        let script = if cfg!(windows) {
            "echo {}"
        } else {
            r#"printf '{"streams":[]}'"#
        };
        let cancellation = super::AtomicBool::new(false);
        let run = |script, limit| {
            super::run_probe(
                fixture_command(script),
                Path::new("fixture"),
                &cancellation,
                super::PROBE_TIMEOUT,
                limit,
            )
        };
        assert!(run(script, 1024).unwrap().streams.is_empty());
        let oversized = if cfg!(windows) {
            "echo invalid-prefix&echo {}"
        } else {
            r#"printf 'invalid-prefix{"streams":[]}'"#
        };
        let limit = if cfg!(windows) { 4 } else { 14 };
        assert_eq!(run(oversized, limit), Err(MediaProbeError::OutputTooLarge));
        assert!(matches!(
            run("echo malformed", 1024),
            Err(MediaProbeError::InvalidOutput { .. })
        ));
    }

    #[test]
    fn hanging_probe_times_out_and_can_be_retried() {
        let script = if cfg!(windows) {
            "for /L %i in (1,1,2147483647) do @rem"
        } else {
            "exec sleep 60"
        };
        let cancellation = super::AtomicBool::new(false);
        // This is an injected policy deadline, not a wall-time assertion.
        assert_eq!(
            super::run_probe(
                fixture_command(script),
                Path::new("fixture"),
                &cancellation,
                super::Duration::from_millis(100),
                1024
            ),
            Err(MediaProbeError::TimedOut)
        );
        assert!(matches!(
            super::run_probe(
                fixture_command("echo malformed"),
                Path::new("fixture"),
                &cancellation,
                super::PROBE_TIMEOUT,
                1024
            ),
            Err(MediaProbeError::InvalidOutput { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_during_partial_json_reaps_the_child_before_return() {
        use std::{
            sync::{Arc, mpsc},
            time::{Duration, Instant},
        };
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("started");
        let cancellation = Arc::new(super::AtomicBool::new(false));
        let token = cancellation.clone();
        let command = super::MediaProcessCommand::new("sh")
            .args([
                "-c",
                r#"printf '{"streams":['; printf '%s' "$$" > "$1"; exec sleep 60"#,
                "fixture",
            ])
            .arg(&marker);
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = super::run_probe(
                command,
                Path::new("fixture"),
                &token,
                super::PROBE_TIMEOUT,
                1024,
            );
            tx.send(result).unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid = loop {
            if let Ok(value) = std::fs::read_to_string(&marker)
                && let Ok(pid) = value.parse::<u32>()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "fixture never started");
            std::thread::sleep(Duration::from_millis(5));
        };
        cancellation.store(true, super::Ordering::Release);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            Err(MediaProbeError::Cancelled)
        );
        worker.join().unwrap();
        #[cfg(target_os = "linux")]
        assert!(
            !Path::new("/proc").join(pid.to_string()).exists(),
            "probe child survived settlement"
        );
        #[cfg(not(target_os = "linux"))]
        let _ = pid;
    }

    #[test]
    fn invalid_or_zero_frame_rates_are_absent() {
        assert_eq!(
            parse_frame_rate("30000/1001"),
            FrameRate::new(30_000, 1_001)
        );
        assert_eq!(parse_frame_rate("0/0"), None);
        assert_eq!(parse_frame_rate("N/A"), None);
    }
}

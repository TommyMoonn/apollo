use std::{
    fmt, io,
    path::Path,
    process::{Command, ExitStatus, Stdio},
    time::Duration,
};

use serde::Deserialize;

use super::{
    model::{
        AudioStream, FrameRate, MediaFile, MediaStream, StreamKind, VideoFormat, VideoStream,
        pixel_format_bit_depth,
    },
    process::background_command,
    tools::MediaTools,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaProbeError {
    LaunchFailed(io::ErrorKind),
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
    let output = ffprobe_command(&tools.ffprobe, path)
        .output()
        .map_err(|error| MediaProbeError::LaunchFailed(error.kind()))?;

    validate_exit_status(output.status, &output.stderr)?;
    parse_ffprobe_json(path, &output.stdout)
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

fn ffprobe_command(executable: &Path, input: &Path) -> Command {
    let mut command = background_command(executable);
    command
        .args([
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
        ])
        .arg(input)
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    command
}

fn validate_exit_status(status: ExitStatus, stderr: &[u8]) -> Result<(), MediaProbeError> {
    if status.success() {
        Ok(())
    } else {
        Err(ffprobe_failure(status.code(), stderr))
    }
}

fn ffprobe_failure(code: Option<i32>, stderr: &[u8]) -> MediaProbeError {
    MediaProbeError::FfprobeFailed {
        code,
        diagnostic: String::from_utf8_lossy(stderr).into_owned(),
    }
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

    use super::{MediaProbeError, ffprobe_command, ffprobe_failure, parse_frame_rate};
    use crate::media::model::FrameRate;

    #[test]
    fn ffprobe_command_requests_json_format_and_stream_metadata() {
        let command = ffprobe_command(Path::new("/tools/ffprobe"), Path::new("input file.mkv"));
        let args = command.get_args().collect::<Vec<_>>();

        assert_eq!(command.get_program(), OsStr::new("/tools/ffprobe"));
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

    #[test]
    fn ffprobe_failure_retains_raw_stderr_for_diagnostics() {
        let error = ffprobe_failure(Some(1), b"Invalid data found when processing input");
        assert_eq!(
            error,
            MediaProbeError::FfprobeFailed {
                code: Some(1),
                diagnostic: "Invalid data found when processing input".to_owned(),
            }
        );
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

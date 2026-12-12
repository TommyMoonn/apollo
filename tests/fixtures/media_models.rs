//! Shared synthetic media inventories for unit tests in the media and application crates.

use crate::media_engine::{model as media_model, tools as media_tools};

pub(crate) mod audio_mix {
    use super::media_model::{AudioStream, MediaFile, VideoStream};
    use std::{path::PathBuf, time::Duration};
    pub(crate) fn media() -> MediaFile {
        MediaFile {
            path: PathBuf::from("captures/recording.mkv"),
            duration: Some(Duration::from_secs(6136)),
            streams: Vec::new(),
            video_streams: vec![VideoStream {
                stream_index: 0,
                codec: Some("h264".to_owned()),
                width: Some(3840),
                height: Some(2160),
                frame_rate: None,
                format: Default::default(),
            }],
            audio_streams: vec![
                AudioStream {
                    stream_index: 1,
                    duration: None,
                    codec: Some("aac".to_owned()),
                    channels: Some(2),
                    channel_layout: Some("stereo".to_owned()),
                    title: Some("Desktop Audio".to_owned()),
                    language: Some("eng".to_owned()),
                },
                AudioStream {
                    stream_index: 4,
                    duration: None,
                    codec: Some("aac".to_owned()),
                    channels: Some(1),
                    channel_layout: Some("mono".to_owned()),
                    title: Some("Microphone".to_owned()),
                    language: None,
                },
                AudioStream {
                    stream_index: 9,
                    duration: None,
                    codec: Some("opus".to_owned()),
                    channels: Some(2),
                    channel_layout: None,
                    title: None,
                    language: Some("jpn".to_owned()),
                },
            ],
        }
    }
}

pub(crate) mod audio_extract {
    use super::media_model::{AudioStream, MediaFile, MediaStream, StreamKind};
    use std::path::PathBuf;
    pub(crate) fn media() -> MediaFile {
        MediaFile {
            path: PathBuf::from("captures/recording.mkv"),
            duration: None,
            streams: vec![
                MediaStream {
                    stream_index: 0,
                    kind: StreamKind::Video,
                    codec: Some("h264".into()),
                },
                MediaStream {
                    stream_index: 3,
                    kind: StreamKind::Audio,
                    codec: Some("aac".into()),
                },
                MediaStream {
                    stream_index: 7,
                    kind: StreamKind::Audio,
                    codec: Some("opus".into()),
                },
            ],
            video_streams: Vec::new(),
            audio_streams: vec![
                AudioStream {
                    stream_index: 3,
                    duration: None,
                    codec: Some("aac".into()),
                    channels: Some(2),
                    channel_layout: Some("stereo".into()),
                    title: Some("Program".into()),
                    language: None,
                },
                AudioStream {
                    stream_index: 7,
                    duration: None,
                    codec: Some("opus".into()),
                    channels: Some(2),
                    channel_layout: Some("stereo".into()),
                    title: Some("Commentary".into()),
                    language: Some("eng".into()),
                },
            ],
        }
    }
}

pub(crate) mod remux {
    use super::media_model::{MediaFile, MediaStream, StreamKind};
    use std::path::PathBuf;
    pub(crate) fn media() -> MediaFile {
        MediaFile {
            path: PathBuf::from("captures/recording.mkv"),
            duration: None,
            streams: vec![MediaStream {
                stream_index: 0,
                kind: StreamKind::Video,
                codec: Some("h264".to_owned()),
            }],
            video_streams: Vec::new(),
            audio_streams: Vec::new(),
        }
    }
}

pub(crate) mod upscale {
    use super::{
        media_model::{FrameRate, MediaFile, VideoStream},
        media_tools::{VideoEncoderCapabilities, VideoEncoderCapability},
    };
    use std::path::PathBuf;
    pub(crate) fn media(width: Option<u32>, height: Option<u32>) -> MediaFile {
        MediaFile {
            path: PathBuf::from("captures/recording.mkv"),
            duration: None,
            streams: Vec::new(),
            video_streams: vec![VideoStream {
                stream_index: 0,
                codec: Some("h264".to_owned()),
                width,
                height,
                frame_rate: FrameRate::new(60, 1),
                format: Default::default(),
            }],
            audio_streams: Vec::new(),
        }
    }

    pub(crate) fn capabilities(
        h264_nvenc: VideoEncoderCapability,
        h265_nvenc: VideoEncoderCapability,
    ) -> VideoEncoderCapabilities {
        VideoEncoderCapabilities {
            h264_nvenc,
            h265_nvenc,
        }
    }
}

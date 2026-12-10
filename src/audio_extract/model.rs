use std::path::PathBuf;

use crate::media::model::AudioStream;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioExtractFormat {
    Original,
    Aac,
    Flac,
}

impl AudioExtractFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Original => "mka",
            Self::Aac => "m4a",
            Self::Flac => "flac",
        }
    }

    pub const fn ffmpeg_muxer_name(self) -> &'static str {
        match self {
            Self::Original => "matroska",
            Self::Aac => "mp4",
            Self::Flac => "flac",
        }
    }
}

/// Source-relative policy for batches; single-source intake still selects its first track.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchTrackPolicy {
    #[default]
    ReviewMultiple,
    #[cfg(any(windows, test))]
    First,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AudioExtractDefaults {
    pub(crate) format: AudioExtractFormat,
    pub(crate) batch_track_policy: BatchTrackPolicy,
}

impl Default for AudioExtractDefaults {
    fn default() -> Self {
        Self {
            format: AudioExtractFormat::Original,
            batch_track_policy: BatchTrackPolicy::ReviewMultiple,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioExtractRequest {
    pub input: PathBuf,
    pub output: PathBuf,
    pub audio_stream_index: u32,
    pub format: AudioExtractFormat,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioExtractMetadata {
    pub title: Option<String>,
    pub language: Option<String>,
}

impl From<&AudioStream> for AudioExtractMetadata {
    fn from(stream: &AudioStream) -> Self {
        Self {
            title: stream.title.clone(),
            language: stream.language.clone(),
        }
    }
}

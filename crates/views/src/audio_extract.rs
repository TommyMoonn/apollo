#[cfg(test)]
use ::media::audio_extract::draft::AudioExtractDraft;
use ::media::audio_extract::draft::AudioExtractReadyError;
#[cfg(windows)]
use ::media::audio_extract::model::AudioExtractFormat;
use ::media::{
    audio_extract::validation::AudioExtractValidationError,
    media::{model::MediaFile, output::MediaOutputError},
};
#[cfg(windows)]
pub(super) const FORMATS: [AudioExtractFormat; 3] = [
    AudioExtractFormat::Original,
    AudioExtractFormat::Aac,
    AudioExtractFormat::Flac,
];
#[cfg(windows)]
pub(super) const FORMAT_OPTIONS: [&str; 3] = ["Original (copy)", "AAC", "FLAC"];
pub(super) const NO_AUDIO_FEEDBACK: &str = "This source has no audio tracks to extract.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioExtractPresentation {
    pub(super) tracks: Vec<AudioTrackPresentation>,
}

impl AudioExtractPresentation {
    pub fn new(media: &MediaFile) -> Self {
        Self {
            tracks: media
                .audio_streams
                .iter()
                .map(|stream| AudioTrackPresentation {
                    stream_index: stream.stream_index,
                    title: stream
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|title| !title.is_empty())
                        .unwrap_or("Untitled audio")
                        .to_owned(),
                    metadata: track_metadata(stream),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AudioTrackPresentation {
    pub(super) stream_index: u32,
    pub(super) title: String,
    pub(super) metadata: String,
}
fn track_metadata(stream: &::media::media::model::AudioStream) -> String {
    let mut parts = vec![format!("stream {}", stream.stream_index)];
    if let Some(channel) = stream
        .channel_layout
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(channel.to_owned());
    } else if let Some(channels) = stream.channels {
        parts.push(format!("{channels} ch"));
    }
    if let Some(language) = stream
        .language
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(language.to_owned());
    }
    if let Some(codec) = stream
        .codec
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(codec.to_ascii_uppercase());
    }
    parts.join(" · ")
}

pub(super) fn ready_feedback(error: &AudioExtractReadyError) -> Option<&'static str> {
    match error {
        AudioExtractReadyError::NoAudioStreams => Some(NO_AUDIO_FEEDBACK),
        AudioExtractReadyError::TrackRequired => Some("Select one audio track."),
        AudioExtractReadyError::Request(AudioExtractValidationError::OutputExtensionMismatch {
            actual: None,
            ..
        })
        | AudioExtractReadyError::Request(AudioExtractValidationError::Output(
            MediaOutputError::InvalidOutputPath(_),
        )) => Some("Enter a usable output filename."),
        AudioExtractReadyError::Request(AudioExtractValidationError::OutputExtensionMismatch {
            ..
        }) => Some("Output filename must match the selected format."),
        AudioExtractReadyError::Request(
            AudioExtractValidationError::UnknownStreamIndex { .. }
            | AudioExtractValidationError::StreamIsNotAudio { .. },
        ) => Some("Choose an available audio track."),
        AudioExtractReadyError::Request(AudioExtractValidationError::Output(_)) => None,
    }
}

#[cfg(windows)]
pub(super) fn format_label(format: AudioExtractFormat) -> &'static str {
    match format {
        AudioExtractFormat::Original => "Original (copy)",
        AudioExtractFormat::Aac => "AAC",
        AudioExtractFormat::Flac => "FLAC",
    }
}

#[cfg(windows)]
pub(super) const EXTRACT_TRACK_POLICIES: [(::media::audio_extract::model::BatchTrackPolicy, &str);
    2] = [
    (
        ::media::audio_extract::model::BatchTrackPolicy::ReviewMultiple,
        "Review multiple",
    ),
    (
        ::media::audio_extract::model::BatchTrackPolicy::First,
        "First track",
    ),
];

#[cfg(windows)]
pub(super) fn format_index(format: AudioExtractFormat) -> usize {
    FORMATS
        .iter()
        .position(|candidate| *candidate == format)
        .expect("supported format")
}

#[cfg(windows)]
pub(super) fn select_format(
    core: &mut app_core::app::Application,
    session: u64,
    index: usize,
) -> bool {
    if let Some(&format) = FORMATS.get(index)
        && let Some((_, draft)) = core.audio_extract_draft_mut(session)
    {
        draft.set_format(format);
        true
    } else {
        false
    }
}

#[cfg(windows)]
pub(super) fn output_snapshot(
    core: &app_core::app::Application,
) -> Option<crate::output::OutputSnapshot> {
    core.audio_extract_context().map(|(session, media, draft)| {
        let feedback = draft.validation(media).err().map(|error| {
            ready_feedback(&error)
                .map(str::to_owned)
                .unwrap_or_else(|| match error {
                    ::media::audio_extract::draft::AudioExtractReadyError::Request(error) => {
                        error.to_string()
                    }
                    ::media::audio_extract::draft::AudioExtractReadyError::NoAudioStreams => {
                        NO_AUDIO_FEEDBACK.to_owned()
                    }
                    ::media::audio_extract::draft::AudioExtractReadyError::TrackRequired => {
                        "Select one audio track.".to_owned()
                    }
                })
        });
        let format = format_index(draft.format());
        (
            session,
            format,
            draft.output_directory().to_path_buf(),
            draft.output_filename_stem().to_string_lossy().into_owned(),
            draft.output_filename_stem().to_str().is_some(),
            feedback,
        )
    })
}

#[cfg(test)]
mod tests {

    use ::media::media::model::StreamKind;

    use super::{AudioExtractDraft, NO_AUDIO_FEEDBACK, ready_feedback};

    use crate::test_fixtures::audio_extract::media;

    #[test]
    fn duplicate_titles_keep_distinct_absolute_stream_metadata() {
        let mut media = media();
        media.audio_streams[1].title = media.audio_streams[0].title.clone();
        let presentation = super::AudioExtractPresentation::new(&media);
        assert_eq!(
            presentation
                .tracks
                .iter()
                .map(|track| track.stream_index)
                .collect::<Vec<_>>(),
            [3, 7]
        );
        assert_eq!(presentation.tracks[0].title, presentation.tracks[1].title);
        assert_ne!(
            presentation.tracks[0].metadata,
            presentation.tracks[1].metadata
        );
        assert!(presentation.tracks[1].metadata.contains("eng"));
        assert!(presentation.tracks[1].metadata.contains("OPUS"));
    }

    #[test]
    fn no_audio_source_is_non_runnable_with_clear_feedback() {
        let mut media = media();
        media.audio_streams.clear();
        media
            .streams
            .retain(|stream| stream.kind != StreamKind::Audio);
        let state = AudioExtractDraft::new(&media);
        assert_eq!(state.selected_stream_index(), None);
        assert!(!state.can_extract(&media));
        assert_eq!(
            ready_feedback(&state.validation(&media).unwrap_err()),
            Some(NO_AUDIO_FEEDBACK)
        );
    }
}

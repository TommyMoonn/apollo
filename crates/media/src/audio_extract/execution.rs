use std::fmt;

use crate::media::{
    error::MediaError,
    model::MediaFile,
    operation::PreparedMediaOperation,
    output::{MediaOutput, MediaOutputError, OutputCollisionPolicy},
    tools::MediaTools,
};

use super::{
    command::build_audio_extract_invocation_to,
    model::{AudioExtractMetadata, AudioExtractRequest},
    validation::{AudioExtractValidationError, validate_audio_extract_request},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioExtractPreparationError {
    Validation(AudioExtractValidationError),
    Output(MediaOutputError),
}

impl fmt::Display for AudioExtractPreparationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(error) => write!(f, "audio extraction request is invalid: {error}"),
            Self::Output(error) => {
                write!(f, "audio extraction output could not be prepared: {error}")
            }
        }
    }
}

impl std::error::Error for AudioExtractPreparationError {}

impl AudioExtractPreparationError {
    pub fn user_error(&self) -> MediaError {
        match self {
            Self::Validation(error) => match error {
                AudioExtractValidationError::UnknownStreamIndex { .. } => {
                    MediaError::missing_stream(error.to_string())
                }
                AudioExtractValidationError::StreamIsNotAudio { .. }
                | AudioExtractValidationError::OutputExtensionMismatch { .. } => {
                    MediaError::invalid_request(error.to_string())
                }
                AudioExtractValidationError::Output(error) => MediaError::from_output_error(error),
            },
            Self::Output(error) => MediaError::from_output_error(error),
        }
    }
}

pub fn prepare_audio_extract_operation(
    tools: &MediaTools,
    media: &MediaFile,
    request: &AudioExtractRequest,
    collision_policy: OutputCollisionPolicy,
) -> Result<PreparedMediaOperation, AudioExtractPreparationError> {
    validate_audio_extract_request(request, media)
        .map_err(AudioExtractPreparationError::Validation)?;

    let selected = media
        .audio_streams
        .iter()
        .find(|stream| stream.stream_index == request.audio_stream_index);
    let metadata = selected.map(AudioExtractMetadata::from).unwrap_or_default();
    // Container duration may include video or longer, unselected audio tracks.
    let duration = selected
        .and_then(|stream| stream.duration)
        .filter(|duration| !duration.is_zero())
        .or_else(|| {
            (media.streams.len() == 1
                && media.streams[0].stream_index == request.audio_stream_index)
                .then_some(media.duration)
                .flatten()
        });

    let output = MediaOutput::prepare_with_policy(&request.output, collision_policy)
        .map_err(AudioExtractPreparationError::Output)?;
    let invocation = build_audio_extract_invocation_to(request, &metadata, output.temporary_path());
    Ok(PreparedMediaOperation::new(
        output,
        tools,
        invocation.args,
        duration,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audio_extract::model::AudioExtractFormat, media::probe::parse_ffprobe_json};
    use std::{fs, time::Duration};

    #[test]
    fn selected_audio_duration_is_used_instead_of_container_duration() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("source.mp4");
        fs::write(&input, b"source").unwrap();
        let media = parse_ffprobe_json(
            &input,
            br#"{
            "format": {"duration": "60"},
            "streams": [
                {"index": 0, "codec_type": "video", "duration": "60"},
                {"index": 1, "codec_type": "audio", "duration": "12.5"},
                {"index": 2, "codec_type": "audio", "duration": "N/A"}
            ]
        }"#,
        )
        .unwrap();
        let tools = MediaTools::new("ffmpeg", "ffprobe");
        for (index, expected) in [(1, Some(Duration::from_millis(12_500))), (2, None)] {
            let request = AudioExtractRequest {
                input: input.clone(),
                output: directory.path().join("out.mka"),
                audio_stream_index: index,
                format: AudioExtractFormat::Original,
            };
            let (_, _, duration) = prepare_audio_extract_operation(
                &tools,
                &media,
                &request,
                OutputCollisionPolicy::Numbered,
            )
            .unwrap()
            .into_parts();
            assert_eq!(duration, expected);
        }
    }
}

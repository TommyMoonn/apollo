use ::media::{
    media::{
        container::MediaContainer,
        model::{MediaFile, StreamKind},
        output::MediaOutputError,
    },
    remux::validation::RemuxValidationError,
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemuxPresentation {
    mp4_compatible: bool,
    matroska_compatible: bool,
    streams: Vec<RemuxStreamPresentation>,
}

impl RemuxPresentation {
    pub fn new(media: &MediaFile) -> Self {
        Self {
            mp4_compatible: MediaContainer::Mp4.is_inventory_stream_copy_compatible(&media.streams),
            matroska_compatible: MediaContainer::Matroska
                .is_inventory_stream_copy_compatible(&media.streams),
            streams: media
                .streams
                .iter()
                .map(|stream| RemuxStreamPresentation {
                    stream_index: stream.stream_index,
                    description: stream_description(
                        stream.stream_index,
                        stream.kind,
                        stream.codec.as_deref(),
                    ),
                })
                .collect(),
        }
    }

    fn container_compatible(&self, container: MediaContainer) -> bool {
        match container {
            MediaContainer::Mp4 => self.mp4_compatible,
            MediaContainer::Matroska => self.matroska_compatible,
        }
    }

    fn stream_description(&self, stream_index: u32) -> &str {
        self.streams
            .iter()
            .find(|stream| stream.stream_index == stream_index)
            .map(|stream| stream.description.as_str())
            .unwrap_or("Unknown source stream")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemuxStreamPresentation {
    stream_index: u32,
    description: String,
}

pub(super) fn remux_ready_feedback(
    error: &RemuxValidationError,
    presentation: &RemuxPresentation,
    footer_owns_source: bool,
) -> Option<String> {
    match error {
        RemuxValidationError::NoStreams => {
            Some("This source has no media streams to remux.".to_owned())
        }
        RemuxValidationError::IncompatibleStream {
            container,
            stream_index,
            ..
        } => {
            let selected = container_label(*container);
            let other = match container {
                MediaContainer::Mp4 => MediaContainer::Matroska,
                MediaContainer::Matroska => MediaContainer::Mp4,
            };
            let guidance = if presentation.container_compatible(other) {
                format!("Use {} instead.", container_label(other))
            } else {
                "Neither MP4 nor MKV can copy every source stream.".to_owned()
            };
            if footer_owns_source {
                return Some(guidance);
            }
            let stream = presentation.stream_description(*stream_index);
            Some(format!(
                "{stream} cannot be copied into {selected}. {guidance}"
            ))
        }
        RemuxValidationError::OutputExtensionMismatch { actual: None, .. }
        | RemuxValidationError::Output(MediaOutputError::InvalidOutputPath(_)) => {
            Some("Enter a usable output filename.".to_owned())
        }
        RemuxValidationError::OutputExtensionMismatch { .. } => {
            Some("Output filename must match the selected container.".to_owned())
        }
        RemuxValidationError::Output(_) => None,
    }
}

fn stream_description(stream_index: u32, kind: StreamKind, codec: Option<&str>) -> String {
    let codec = codec
        .filter(|codec| !codec.trim().is_empty())
        .map(|codec| codec.to_ascii_uppercase())
        .unwrap_or_else(|| "codec unknown".to_owned());
    format!(
        "Stream {stream_index} ({}, {codec})",
        stream_kind_label(kind)
    )
}

fn stream_kind_label(kind: StreamKind) -> &'static str {
    match kind {
        StreamKind::Video => "video",
        StreamKind::Audio => "audio",
        StreamKind::Subtitle => "subtitle",
        StreamKind::Data => "data",
        StreamKind::Attachment => "attachment",
        StreamKind::Unknown => "unknown",
    }
}

pub(super) fn container_label(container: MediaContainer) -> &'static str {
    match container {
        MediaContainer::Mp4 => "MP4",
        MediaContainer::Matroska => "MKV",
    }
}

#[cfg(windows)]
pub(super) const FORMATS: [MediaContainer; 2] = [MediaContainer::Mp4, MediaContainer::Matroska];
#[cfg(windows)]
pub(super) const FORMAT_OPTIONS: [&str; 2] = ["MP4", "MKV"];

#[cfg(windows)]
pub(super) fn format_index(container: MediaContainer) -> usize {
    usize::from(container == FORMATS[1])
}

#[cfg(windows)]
pub(super) fn select_format(
    core: &mut app_core::app::Application,
    session: u64,
    index: usize,
) -> bool {
    let Some(&container) = FORMATS.get(index) else {
        return false;
    };
    let Some(draft) = core.remux_draft_mut(session) else {
        return false;
    };
    draft.set_container(container);
    true
}

#[cfg(windows)]
pub(super) fn output_snapshot(
    core: &app_core::app::Application,
    footer_owns_source: bool,
) -> Option<crate::output::OutputSnapshot> {
    core.remux_context().map(|(session, media, draft)| {
        let feedback = media.and_then(|media| {
            draft.validation(media).err().map(|error| {
                remux_ready_feedback(&error, &RemuxPresentation::new(media), footer_owns_source)
                    .unwrap_or_else(|| error.to_string())
            })
        });
        (
            session,
            format_index(draft.container()),
            draft.output_directory().to_path_buf(),
            draft.output_filename_stem().to_string_lossy().into_owned(),
            draft.output_filename_stem().to_str().is_some(),
            feedback,
        )
    })
}

#[cfg(test)]
mod tests {

    use ::media::{
        media::{
            container::MediaContainer,
            model::{MediaStream, StreamKind},
        },
        remux::validation::RemuxValidationError,
    };

    use super::{RemuxPresentation, remux_ready_feedback};

    fn media_with_streams(
        streams: Vec<::media::media::model::MediaStream>,
    ) -> ::media::media::model::MediaFile {
        let mut media = crate::test_fixtures::remux::media();
        media.streams = streams;
        media
    }

    #[test]
    fn incompatible_mp4_feedback_is_visible_before_execution() {
        let media = media_with_streams(vec![
            MediaStream {
                stream_index: 0,
                kind: StreamKind::Video,
                codec: Some("h264".to_owned()),
            },
            MediaStream {
                stream_index: 4,
                kind: StreamKind::Audio,
                codec: Some("wmav2".to_owned()),
            },
        ]);
        let presentation = RemuxPresentation::new(&media);
        assert_eq!(
            remux_ready_feedback(
                &RemuxValidationError::IncompatibleStream {
                    container: MediaContainer::Mp4,
                    stream_index: 4,
                    kind: StreamKind::Audio,
                    codec: Some("wmav2".to_owned()),
                },
                &presentation,
                false,
            ),
            Some("Stream 4 (audio, WMAV2) cannot be copied into MP4. Use MKV instead.".to_owned())
        );
    }

    #[test]
    fn inventory_incompatible_with_both_containers_does_not_recommend_mkv() {
        let media = media_with_streams(vec![MediaStream {
            stream_index: 15,
            kind: StreamKind::Data,
            codec: Some("bin_data".to_owned()),
        }]);
        let presentation = RemuxPresentation::new(&media);
        let error = RemuxValidationError::IncompatibleStream {
            container: MediaContainer::Mp4,
            stream_index: 15,
            kind: StreamKind::Data,
            codec: Some("bin_data".to_owned()),
        };
        assert_eq!(
            remux_ready_feedback(&error, &presentation, false).as_deref(),
            Some(
                "Stream 15 (data, BIN_DATA) cannot be copied into MP4. Neither MP4 nor MKV can copy every source stream."
            )
        );
        assert_eq!(
            remux_ready_feedback(&error, &presentation, true).as_deref(),
            Some("Neither MP4 nor MKV can copy every source stream.")
        );
    }
}

//! Source identity and metadata presentation.
use super::media_lifecycle;
use ::media::media::model::MediaFile;
use std::path::Path;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePresentation {
    pub(crate) file_name: String,
    pub(crate) metadata: Option<String>,
}

impl WorkspacePresentation {
    pub fn new(media: &MediaFile) -> Self {
        Self::with_metadata(media, true)
    }

    pub(crate) fn with_metadata(media: &MediaFile, show_metadata: bool) -> Self {
        Self {
            file_name: source_file_name(&media.path),
            metadata: if show_metadata {
                source_metadata(media)
            } else {
                None
            },
        }
    }
}

fn source_file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Untitled media".to_owned())
}

fn source_metadata(media: &MediaFile) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(video) = media.video_streams.first()
        && let (Some(width), Some(height)) = (video.width, video.height)
        && width > 0
        && height > 0
    {
        parts.push(format!("{width}×{height}"));
    }
    if let Some(duration) = media.duration {
        parts.push(media_lifecycle::format_duration(duration));
    }
    if parts.is_empty() && !media.streams.is_empty() {
        parts.push(format!(
            "{} {}",
            media.streams.len(),
            if media.streams.len() == 1 {
                "stream"
            } else {
                "streams"
            }
        ));
    }

    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::media::media::model::{AudioStream, MediaStream, StreamKind, VideoStream};
    use std::{path::PathBuf, time::Duration};
    fn media() -> MediaFile {
        MediaFile {
            path: PathBuf::from("recording.mkv"),
            duration: Some(Duration::from_secs(151)),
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
            video_streams: vec![VideoStream {
                stream_index: 0,
                codec: Some("h264".to_owned()),
                width: Some(1920),
                height: Some(1080),
                frame_rate: None,
                format: Default::default(),
            }],
            audio_streams: vec![AudioStream {
                stream_index: 1,
                codec: Some("aac".to_owned()),
                channels: Some(2),
                channel_layout: Some("stereo".to_owned()),
                title: None,
                language: None,
            }],
        }
    }

    #[test]
    fn hiding_secondary_metadata_preserves_source_identity() {
        let media = media();
        let visible = WorkspacePresentation::new(&media);
        let hidden = WorkspacePresentation::with_metadata(&media, false);
        assert!(visible.metadata.is_some());
        assert_eq!(hidden.metadata, None);
        assert_eq!(hidden.file_name, visible.file_name);
    }

    #[test]
    fn shared_metadata_uses_source_dimensions_and_duration() {
        assert_eq!(
            source_metadata(&media()).as_deref(),
            Some("1920×1080 · 02:31")
        );
    }
}

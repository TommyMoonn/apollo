//! Shared typed drafts for fixed-source operation editors.
use super::{Operation, frame_capture::FrameCaptureEditorState};
use crate::{queue::QueuedOperation, settings::operations::OperationDefaults};
use ::media::{
    audio_extract::draft::AudioExtractDraft,
    audio_mix::draft::AudioMixDraft,
    frame_capture::draft::FrameCaptureDraft,
    media::{error::MediaError, intake::SourceIdentity, model::MediaFile},
    remux::draft::RemuxDraft,
    upscale::draft::{UpscaleDraft, UpscaleEncoderCapabilities},
};

/// Duration and other measurements may differ after a file is rewritten; a
/// selected track is the same only when its index and description match.
fn same_audio_stream(
    previous: &::media::media::model::AudioStream,
    current: &::media::media::model::AudioStream,
) -> bool {
    previous.stream_index == current.stream_index
        && previous.codec == current.codec
        && previous.channels == current.channels
        && previous.channel_layout == current.channel_layout
        && previous.title == current.title
        && previous.language == current.language
}

#[derive(PartialEq, Eq)]
pub(crate) struct ProvisionalDrafts {
    pub(crate) audio_mix: AudioMixDraft,
    pub(crate) audio_extract: AudioExtractDraft,
    pub(crate) remux: RemuxDraft,
    pub(crate) upscale: UpscaleDraft,
    pub(crate) frame_capture: FrameCaptureDraft,
    pub(crate) operation_changed: bool,
}

impl ProvisionalDrafts {
    pub(crate) fn new(path: &std::path::Path, defaults: OperationDefaults) -> Self {
        Self {
            audio_mix: AudioMixDraft::provisional(path, defaults.audio_mix),
            audio_extract: AudioExtractDraft::provisional(path, defaults.audio_extract),
            remux: RemuxDraft::provisional(path, defaults.remux),
            upscale: UpscaleDraft::provisional(path, defaults.upscale),
            frame_capture: FrameCaptureDraft::provisional(path, defaults.frame_capture),
            operation_changed: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationEditorState {
    pub session_id: u64,
    pub media: MediaFile,
    pub active_operation: Operation,
    pub audio_mix: AudioMixDraft,
    pub upscale: UpscaleDraft,
    pub remux: RemuxDraft,
    pub audio_extract: AudioExtractDraft,
    pub frame_capture: FrameCaptureEditorState,
    pub error: Option<MediaError>,
    pub error_details_open: bool,
}

impl OperationEditorState {
    pub(crate) fn output_directory(&self) -> &std::path::Path {
        match self.active_operation {
            Operation::AudioMix => self.audio_mix.output_directory(),
            Operation::VideoUpscale => self.upscale.output_directory(),
            Operation::Remux => self.remux.output_directory(),
            Operation::AudioExtract => self.audio_extract.output_directory(),
            Operation::FrameCapture => self.frame_capture.selection.output_directory(),
        }
    }

    pub(crate) fn output_path(&self) -> std::path::PathBuf {
        match self.active_operation {
            Operation::AudioMix => self.audio_mix.output_path(),
            Operation::VideoUpscale => self.upscale.output_path(),
            Operation::Remux => self.remux.output_path(),
            Operation::AudioExtract => self.audio_extract.output_path(),
            Operation::FrameCapture => self.frame_capture.selection.output_path(),
        }
    }

    pub(crate) fn new(
        session_id: u64,
        source_identity: Option<SourceIdentity>,
        media: MediaFile,
        active_operation: Operation,
    ) -> Self {
        Self::seeded(
            session_id,
            source_identity,
            media,
            active_operation,
            OperationDefaults::default(),
        )
    }

    pub(crate) fn seeded(
        session_id: u64,
        source_identity: Option<SourceIdentity>,
        media: MediaFile,
        active_operation: Operation,
        defaults: OperationDefaults,
    ) -> Self {
        let drafts = ProvisionalDrafts::new(&media.path, defaults);
        Self::from_provisional(
            session_id,
            source_identity,
            media,
            active_operation,
            defaults,
            drafts,
        )
    }

    pub(crate) fn from_provisional(
        session_id: u64,
        source_identity: Option<SourceIdentity>,
        media: MediaFile,
        active_operation: Operation,
        defaults: OperationDefaults,
        mut drafts: ProvisionalDrafts,
    ) -> Self {
        drafts
            .audio_mix
            .resolve_metadata(&media, defaults.audio_mix);
        let _ = drafts.audio_mix.validation(&media);
        drafts.audio_extract.resolve_metadata(&media);
        drafts.upscale.resolve_metadata(&media);
        Self {
            session_id,
            active_operation,
            audio_mix: drafts.audio_mix,
            upscale: drafts.upscale,
            remux: drafts.remux,
            audio_extract: drafts.audio_extract,
            frame_capture: FrameCaptureEditorState::from_draft(
                session_id,
                source_identity,
                drafts.frame_capture,
            ),
            media,
            error: None,
            error_details_open: false,
        }
    }

    /// Adopt re-inspected media for the same session and edits. Track
    /// selections survive only when their stream identity is unchanged.
    pub(crate) fn reconcile_media(&mut self, media: MediaFile, identity: &SourceIdentity) {
        let unchanged: std::collections::BTreeSet<u32> = media
            .audio_streams
            .iter()
            .filter(|stream| {
                self.media
                    .audio_streams
                    .iter()
                    .any(|previous| same_audio_stream(previous, stream))
            })
            .map(|stream| stream.stream_index)
            .collect();
        let retained = |index| unchanged.contains(&index);
        self.audio_mix.reconcile_streams(&media, retained);
        self.audio_extract.reconcile_stream(&media, retained);
        self.upscale.resolve_metadata(&media);
        // Preview and frame-index caches belong to the previous source identity.
        self.frame_capture = FrameCaptureEditorState::from_draft(
            self.session_id,
            Some(identity.clone()),
            self.frame_capture.selection.clone(),
        );
        self.media = media;
        self.error = None;
        self.error_details_open = false;
    }

    pub(crate) fn seed_output_directory(&mut self, directory: &std::path::Path) {
        self.audio_mix.seed_output_directory(directory);
        self.upscale.seed_output_directory(directory);
        self.remux.seed_output_directory(directory);
        self.audio_extract.seed_output_directory(directory);
        self.frame_capture
            .selection
            .seed_output_directory(directory);
    }

    pub(crate) fn hydrate(&mut self, operation: &QueuedOperation) {
        match operation {
            QueuedOperation::AudioMix(request) => {
                self.audio_mix = AudioMixDraft::from_request(&self.media, request);
            }
            QueuedOperation::Upscale(request) => {
                self.upscale = UpscaleDraft::from_request(&self.media, request);
            }
            QueuedOperation::Remux(request) => {
                self.remux = RemuxDraft::from_request(&self.media, request);
            }
            QueuedOperation::AudioExtract(request) => {
                self.audio_extract = AudioExtractDraft::from_request(&self.media, request);
            }
            QueuedOperation::FrameCapture(request) => {
                self.frame_capture.hydrate(&self.media, request);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn validated_request(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Option<QueuedOperation> {
        self.validated_request_with_reason(capabilities)
            .ok()
            .flatten()
    }

    pub(crate) fn validated_request_with_reason(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<Option<QueuedOperation>, String> {
        use ::media::{
            audio_extract::draft::AudioExtractReadyError,
            frame_capture::draft::FrameCaptureReadyError,
        };
        let media = &self.media;
        let request = match self.active_operation {
            Operation::AudioMix => self
                .audio_mix
                .validated_request(media)
                .map(QueuedOperation::AudioMix)
                .map_err(|error| error.to_string()),
            Operation::VideoUpscale => {
                return self
                    .upscale
                    .validated_request(
                        media,
                        capabilities.ok_or("Encoder capabilities are unavailable.")?,
                    )
                    .map(|result| result.map(QueuedOperation::Upscale))
                    .transpose()
                    .map_err(|error| match error {
                        ::media::upscale::validation::UpscaleValidationError::NvencUnavailable { .. } =>
                            super::upscale::NVENC_UNAVAILABLE.to_owned(),
                        other => other.to_string(),
                    });
            }
            Operation::Remux => self
                .remux
                .validated_request(media)
                .map(QueuedOperation::Remux)
                .map_err(|error| error.to_string()),
            Operation::AudioExtract => self
                .audio_extract
                .validated_request(media)
                .map(QueuedOperation::AudioExtract)
                .map_err(|error| match error {
                    AudioExtractReadyError::NoAudioStreams => "No audio tracks.".to_owned(),
                    AudioExtractReadyError::TrackRequired => "Select one audio track.".to_owned(),
                    AudioExtractReadyError::Request(error) => error.to_string(),
                }),
            Operation::FrameCapture => self
                .frame_capture
                .selection
                .validated_request(media)
                .map(QueuedOperation::FrameCapture)
                .map_err(|error| match error {
                    FrameCaptureReadyError::Timestamp(error) => error.to_string(),
                    FrameCaptureReadyError::Request(error) => error.to_string(),
                }),
        };
        request.map(Some)
    }
}

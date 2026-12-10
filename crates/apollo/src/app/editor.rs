//! Shared typed drafts for fixed-source operation editors.
use super::{Operation, frame_capture::FrameCaptureEditorState};
use crate::{queue::QueuedOperation, settings::operations::OperationDefaults};
use ::media::{
    audio_extract::{draft::AudioExtractDraft, model::BatchTrackPolicy},
    audio_mix::{
        draft::AudioMixDraft,
        model::{TrackGain, TrackPolicy},
    },
    media::{error::MediaError, intake::SourceIdentity, model::MediaFile},
    remux::draft::RemuxDraft,
    upscale::draft::{UpscaleDraft, UpscaleEncoderCapabilities},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OperationEditorState {
    pub(crate) session_id: u64,
    pub(crate) media: MediaFile,
    pub(crate) active_operation: Operation,
    pub(crate) audio_mix: AudioMixDraft,
    // Source-independent selection and gain used only by the shared batch editor.
    pub(crate) mix_track_policy: TrackPolicy,
    pub(crate) mix_gain: TrackGain,
    pub(crate) upscale: UpscaleDraft,
    pub(crate) remux: RemuxDraft,
    pub(crate) audio_extract: AudioExtractDraft,
    // Used only in the source-independent shared batch editor.
    pub(crate) extract_batch_track_policy: BatchTrackPolicy,
    pub(crate) frame_capture: FrameCaptureEditorState,
    pub(crate) error: Option<MediaError>,
    pub(crate) error_details_open: bool,
}

impl OperationEditorState {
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
        Self {
            session_id,
            active_operation,
            audio_mix: AudioMixDraft::seeded(&media, defaults.audio_mix),
            mix_track_policy: TrackPolicy::default(),
            mix_gain: TrackGain::ZERO,
            upscale: UpscaleDraft::seeded(&media, defaults.upscale),
            remux: RemuxDraft::seeded(&media, defaults.remux),
            audio_extract: AudioExtractDraft::seeded(&media, defaults.audio_extract),
            extract_batch_track_policy: BatchTrackPolicy::default(),
            frame_capture: FrameCaptureEditorState::seeded(
                session_id,
                source_identity,
                &media,
                defaults.frame_capture,
            ),
            media,
            error: None,
            error_details_open: false,
        }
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
        self.validated_request_with_reason(capabilities).ok()
    }

    pub(crate) fn validated_request_with_reason(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Result<QueuedOperation, String> {
        use ::media::{
            audio_extract::draft::AudioExtractReadyError,
            frame_capture::draft::FrameCaptureReadyError,
        };
        let media = &self.media;
        match self.active_operation {
            Operation::AudioMix => self
                .audio_mix
                .validated_request(media)
                .map(QueuedOperation::AudioMix)
                .map_err(|error| error.to_string()),
            Operation::VideoUpscale => self
                .upscale
                .validated_request(
                    media,
                    capabilities.ok_or("Encoder capabilities are unavailable.")?,
                )
                .ok_or("Checking NVIDIA NVENC...")?
                .map(QueuedOperation::Upscale)
                .map_err(|error| error.to_string()),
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
        }
    }
}

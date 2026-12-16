//! Editable operation configuration and typed request construction.

use super::{
    model::{
        CpuQuality, EncoderQuality, NvencQuality, UpscaleDefaults, UpscaleEncoderSettings,
        UpscaleRequest, UpscaleTarget, VideoCodec, VideoEncoderBackend, VideoEncoderSelection,
        capability_for_codec,
    },
    sizing::{OutputDimensions, calculate_output_dimensions, resolve_target_boundary},
    validation::{UpscaleValidationError, validate_upscale_request},
};
use crate::media::{
    model::MediaFile,
    output_name::OutputNameState,
    tools::{VideoEncoderCapabilities, VideoEncoderCapability},
};
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
};

/// Editable upscale settings; sizing and execution remain in their domain owners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpscaleDraft {
    target: UpscaleTarget,
    custom_boundary: Option<(u32, u32)>,
    codec: VideoCodec,
    encoder_settings: UpscaleEncoderSettings,
    output_name: OutputNameState,
}

impl UpscaleDraft {
    /// New Upscale sessions default to 4K, H.264, MP4 output.
    pub fn new(media: &MediaFile) -> Self {
        Self::seeded(media, UpscaleDefaults::default())
    }

    pub fn seeded(media: &MediaFile, defaults: UpscaleDefaults) -> Self {
        let mut state = Self::provisional(&media.path, defaults);
        state.resolve_metadata(media);
        state
    }

    pub fn provisional(path: &std::path::Path, defaults: UpscaleDefaults) -> Self {
        let target = defaults.target;
        Self {
            target,
            custom_boundary: target.is_custom().then(|| target.boundary()),
            codec: defaults.codec,
            encoder_settings: defaults.encoder_settings,
            output_name: OutputNameState::new(
                path,
                generated_output_stem(path, None, target).unwrap_or_else(|| {
                    let mut stem = path
                        .file_stem()
                        .unwrap_or(OsStr::new("output"))
                        .to_os_string();
                    stem.push("-upscaled");
                    stem
                }),
            ),
        }
    }

    pub fn resolve_metadata(&mut self, media: &MediaFile) {
        self.refresh_generated_output_stem(media);
    }

    pub fn set_provisional_target(&mut self, path: &std::path::Path, target: UpscaleTarget) {
        self.target = target;
        if let UpscaleTarget::Custom {
            max_width,
            max_height,
        } = target
        {
            self.custom_boundary = Some((max_width, max_height));
        }
        if let Some(stem) = generated_output_stem(path, None, target) {
            self.output_name.set_generated_stem(stem);
        }
    }

    pub fn from_request(media: &MediaFile, request: &UpscaleRequest) -> Self {
        let custom_boundary = request
            .target
            .is_custom()
            .then(|| request.target.boundary());
        let mut state = Self {
            target: request.target,
            custom_boundary,
            codec: request.codec,
            encoder_settings: request.encoder_settings,
            output_name: OutputNameState::new(
                &media.path,
                request
                    .output
                    .file_stem()
                    .unwrap_or_default()
                    .to_os_string(),
            ),
        };
        state.output_name.set_custom_path(request.output.clone());
        state
    }

    pub fn target(&self) -> UpscaleTarget {
        self.target
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }

    pub fn encoder_selection(&self) -> VideoEncoderSelection {
        self.encoder_settings.selection()
    }

    pub fn encoder_settings(&self) -> &UpscaleEncoderSettings {
        &self.encoder_settings
    }

    pub fn set_encoder_selection(&mut self, selection: VideoEncoderSelection) {
        self.encoder_settings.set_selection(selection);
    }

    pub fn cpu_quality(&self, codec: VideoCodec) -> CpuQuality {
        self.encoder_settings.cpu_quality(codec)
    }

    pub fn set_cpu_quality(&mut self, codec: VideoCodec, quality: CpuQuality) {
        self.encoder_settings.set_cpu_quality(codec, quality);
    }

    pub fn nvenc_quality(&self, codec: VideoCodec) -> NvencQuality {
        self.encoder_settings.nvenc_quality(codec)
    }

    pub fn set_nvenc_quality(&mut self, codec: VideoCodec, quality: NvencQuality) {
        self.encoder_settings.set_nvenc_quality(codec, quality);
    }

    pub fn output_path(&self) -> PathBuf {
        self.output_name.path("mp4")
    }

    pub fn output_directory(&self) -> &std::path::Path {
        self.output_name.directory()
    }

    pub fn output_filename_stem(&self) -> &OsStr {
        self.output_name.stem()
    }

    pub fn output_is_customized(&self) -> bool {
        self.output_name.is_customized()
    }

    pub fn set_target(&mut self, media: &MediaFile, target: UpscaleTarget) {
        if self.target == target {
            return;
        }

        self.target = target;
        if let UpscaleTarget::Custom {
            max_width,
            max_height,
        } = target
        {
            self.custom_boundary = Some((max_width, max_height));
        }
        self.refresh_generated_output_stem(media);
    }

    pub fn select_custom_target(&mut self, media: &MediaFile) {
        if matches!(self.target, UpscaleTarget::Custom { .. }) {
            return;
        }

        let (max_width, max_height) = self.custom_boundary.unwrap_or_else(|| {
            source_dimensions(media)
                .and_then(|(width, height)| {
                    resolve_target_boundary(self.target, width, height).ok()
                })
                .map_or_else(
                    || self.target.boundary(),
                    |boundary| (boundary.width, boundary.height),
                )
        });
        self.set_target(
            media,
            UpscaleTarget::Custom {
                max_width,
                max_height,
            },
        );
    }

    pub fn custom_boundary(&self) -> Option<(u32, u32)> {
        self.custom_boundary
    }

    /// Before metadata, Custom starts from the saved bounds or the selected
    /// preset's nominal bounds. Aspect fitting waits for source dimensions.
    pub fn select_provisional_custom_target(&mut self) {
        if self.target.is_custom() {
            return;
        }
        let (max_width, max_height) = self
            .custom_boundary
            .unwrap_or_else(|| self.target.boundary());
        self.target = UpscaleTarget::Custom {
            max_width,
            max_height,
        };
        self.custom_boundary = Some((max_width, max_height));
    }

    /// The generated name needs source dimensions, so it updates on inspection.
    pub fn set_provisional_custom_boundary(&mut self, max_width: u32, max_height: u32) {
        self.custom_boundary = Some((max_width, max_height));
        if self.target.is_custom() {
            self.target = UpscaleTarget::Custom {
                max_width,
                max_height,
            };
        }
    }

    pub fn set_custom_boundary(&mut self, media: &MediaFile, max_width: u32, max_height: u32) {
        self.set_provisional_custom_boundary(max_width, max_height);
        if self.target.is_custom() {
            self.refresh_generated_output_stem(media);
        }
    }

    /// The backend whose quality the user edits, if it is already known.
    pub fn quality_backend(
        &self,
        capabilities: UpscaleEncoderCapabilities<'_>,
    ) -> Option<VideoEncoderBackend> {
        quality_backend(self.encoder_selection(), self.codec, capabilities)
    }

    pub fn quality(&self, backend: VideoEncoderBackend) -> EncoderQuality {
        match backend {
            VideoEncoderBackend::Cpu => EncoderQuality::Cpu(self.cpu_quality(self.codec)),
            VideoEncoderBackend::NvidiaNvenc => {
                EncoderQuality::NvidiaNvenc(self.nvenc_quality(self.codec))
            }
        }
    }

    pub fn set_codec(&mut self, codec: VideoCodec) {
        self.codec = codec;
    }

    pub fn set_output_filename_stem(&mut self, stem: OsString) {
        self.output_name.set_stem(stem);
    }

    pub fn seed_output_directory(&mut self, directory: &std::path::Path) {
        self.output_name.seed_directory(directory);
    }

    pub fn set_custom_output_path(&mut self, output: PathBuf) {
        self.output_name.set_custom_path(output);
    }

    pub fn output_dimensions(&self, media: &MediaFile) -> Option<OutputDimensions> {
        let (width, height) = source_dimensions(media)?;
        calculate_output_dimensions(width, height, self.target).ok()
    }

    pub fn can_upscale(&self, media: &MediaFile) -> bool {
        self.validation(media).is_ok()
    }

    pub fn validation(&self, media: &MediaFile) -> Result<(), UpscaleValidationError> {
        validate_upscale_request(&self.request(media), media)
    }

    pub fn ready_validation(
        &self,
        media: &MediaFile,
        capabilities: UpscaleEncoderCapabilities<'_>,
    ) -> Option<Result<(), UpscaleValidationError>> {
        self.validated_request(media, capabilities)
            .map(|result| result.map(|_| ()))
    }

    /// Pending discovery admits explicit CPU requests only.
    pub fn request_for_capabilities(
        &self,
        media: &MediaFile,
        capabilities: UpscaleEncoderCapabilities<'_>,
    ) -> Option<UpscaleRequest> {
        Some(self.request_with_nvenc_capability(media, self.encoder_capability(capabilities)?))
    }

    fn encoder_capability(
        &self,
        capabilities: UpscaleEncoderCapabilities<'_>,
    ) -> Option<VideoEncoderCapability> {
        let capability = match capabilities {
            UpscaleEncoderCapabilities::Checking
                if self.encoder_selection() != VideoEncoderSelection::Cpu =>
            {
                return None;
            }
            UpscaleEncoderCapabilities::Checking => VideoEncoderCapability::EncoderNotCompiled,
            UpscaleEncoderCapabilities::Ready(capabilities) => {
                capability_for_codec(capabilities, self.codec).clone()
            }
        };
        Some(capability)
    }
    pub fn encoder_state(
        &self,
        capabilities: Option<UpscaleEncoderCapabilities<'_>>,
    ) -> Option<Result<super::model::ResolvedVideoEncoder, super::model::NvencUnavailableError>>
    {
        let capability =
            self.encoder_capability(capabilities.unwrap_or(UpscaleEncoderCapabilities::Checking))?;
        Some(self.encoder_settings.resolve(self.codec, &capability))
    }

    pub fn validated_request(
        &self,
        media: &MediaFile,
        capabilities: UpscaleEncoderCapabilities<'_>,
    ) -> Option<Result<UpscaleRequest, UpscaleValidationError>> {
        let request = self.request_for_capabilities(media, capabilities)?;
        Some(validate_upscale_request(&request, media).map(|_| request))
    }

    /// Build the current typed request without starting work or calculating command dimensions.
    pub fn request(&self, media: &MediaFile) -> UpscaleRequest {
        self.request_with_nvenc_capability(media, VideoEncoderCapability::EncoderNotCompiled)
    }

    pub fn request_with_nvenc_capability(
        &self,
        media: &MediaFile,
        nvenc_capability: VideoEncoderCapability,
    ) -> UpscaleRequest {
        UpscaleRequest {
            input: media.path.clone(),
            output: self.output_path(),
            target: self.target,
            codec: self.codec,
            encoder_settings: self.encoder_settings,
            nvenc_capability,
        }
    }

    fn refresh_generated_output_stem(&mut self, media: &MediaFile) {
        if let Some(stem) =
            generated_output_stem(&media.path, source_dimensions(media), self.target)
        {
            self.output_name.set_generated_stem(stem);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum UpscaleEncoderCapabilities<'a> {
    Checking,
    Ready(&'a VideoEncoderCapabilities),
}

/// Explicit selections fix the quality scale before encoder verification. Auto
/// waits for the codec's capability because it may resolve to either backend.
pub fn quality_backend(
    selection: VideoEncoderSelection,
    codec: VideoCodec,
    capabilities: UpscaleEncoderCapabilities<'_>,
) -> Option<VideoEncoderBackend> {
    match (selection, capabilities) {
        (VideoEncoderSelection::Cpu, _) => Some(VideoEncoderBackend::Cpu),
        (VideoEncoderSelection::NvidiaNvenc, _) => Some(VideoEncoderBackend::NvidiaNvenc),
        (VideoEncoderSelection::Auto, UpscaleEncoderCapabilities::Checking) => None,
        (VideoEncoderSelection::Auto, UpscaleEncoderCapabilities::Ready(capabilities)) => Some(
            if *capability_for_codec(capabilities, codec) == VideoEncoderCapability::Available {
                VideoEncoderBackend::NvidiaNvenc
            } else {
                VideoEncoderBackend::Cpu
            },
        ),
    }
}

pub fn source_dimensions(media: &MediaFile) -> Option<(u32, u32)> {
    let video = media.video_streams.first()?;
    match (video.width, video.height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => Some((width, height)),
        _ => None,
    }
}

fn generated_output_stem(
    path: &std::path::Path,
    dimensions: Option<(u32, u32)>,
    target: UpscaleTarget,
) -> Option<OsString> {
    let stem = path
        .file_stem()
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| OsStr::new("output"));

    let mut output_stem = OsString::from(stem);
    output_stem.push("-");
    match target {
        UpscaleTarget::Qhd1440 => output_stem.push("1440"),
        UpscaleTarget::Uhd4k => output_stem.push("4k"),
        UpscaleTarget::Uhd8k => output_stem.push("8k"),
        UpscaleTarget::Custom { .. } => {
            let (source_width, source_height) = dimensions?;
            let dimensions =
                calculate_output_dimensions(source_width, source_height, target).ok()?;
            output_stem.push(format!("{}x{}", dimensions.width, dimensions.height));
        }
    }
    Some(output_stem)
}

#[cfg(test)]
mod tests {
    use crate::test_fixtures::upscale::{capabilities, media};
    use std::{
        ffi::OsString,
        path::{Path, PathBuf},
    };

    use crate::{
        media::tools::VideoEncoderCapability,
        upscale::{
            model::{CpuQuality, NvencQuality, UpscaleTarget, VideoCodec, VideoEncoderSelection},
            validation::UpscaleValidationError,
        },
    };

    use super::*;

    #[test]
    fn default_policy_selects_4k_h264_and_mp4_output() {
        let media = media(Some(1920), Some(1080));
        let state = UpscaleDraft::new(&media);

        assert_eq!(state.target(), UpscaleTarget::Uhd4k);
        assert_eq!(state.codec(), VideoCodec::H264);
        assert_eq!(state.output_path(), Path::new("captures/recording-4k.mp4"));
        assert!(!state.output_is_customized());
        assert_eq!(state.encoder_selection(), VideoEncoderSelection::Auto);
        assert_eq!(
            state.cpu_quality(VideoCodec::H264),
            CpuQuality::H264_DEFAULT
        );
        assert_eq!(
            state.cpu_quality(VideoCodec::H265),
            CpuQuality::H265_DEFAULT
        );
        assert_eq!(state.nvenc_quality(VideoCodec::H264), NvencQuality::DEFAULT);
        assert_eq!(state.nvenc_quality(VideoCodec::H265), NvencQuality::DEFAULT);
    }

    #[test]
    fn saved_custom_defaults_use_existing_sizing_and_encoder_resolution() {
        use crate::upscale::model::{EncoderQuality, VideoEncoderBackend};
        let source = media(Some(1920), Some(1080));
        let mut defaults = UpscaleDefaults {
            target: UpscaleTarget::Custom {
                max_width: 3000,
                max_height: 2000,
            },
            codec: VideoCodec::H265,
            ..UpscaleDefaults::default()
        };
        defaults
            .encoder_settings
            .set_cpu_quality(VideoCodec::H265, CpuQuality::new(23).unwrap());
        defaults
            .encoder_settings
            .set_nvenc_quality(VideoCodec::H265, NvencQuality::new(29).unwrap());
        let state = UpscaleDraft::seeded(&source, defaults);
        assert_eq!(state.custom_boundary(), Some((3000, 2000)));
        assert_eq!(
            state.output_path(),
            Path::new("captures/recording-3000x1688.mp4")
        );
        assert!(
            state
                .request_for_capabilities(&source, UpscaleEncoderCapabilities::Checking)
                .is_none()
        );
        let caps = capabilities(
            VideoEncoderCapability::Available,
            VideoEncoderCapability::EncoderNotCompiled,
        );
        let request = state
            .validated_request(&source, UpscaleEncoderCapabilities::Ready(&caps))
            .unwrap()
            .unwrap();
        let resolved = request.resolve_video_encoder().unwrap();
        assert_eq!(resolved.backend, VideoEncoderBackend::Cpu);
        assert_eq!(
            resolved.quality,
            EncoderQuality::Cpu(CpuQuality::new(23).unwrap())
        );
        assert_eq!(request.encoder_settings, defaults.encoder_settings);
        defaults
            .encoder_settings
            .set_selection(VideoEncoderSelection::NvidiaNvenc);
        let explicit = UpscaleDraft::seeded(&source, defaults);
        assert!(
            explicit
                .validated_request(&source, UpscaleEncoderCapabilities::Ready(&caps))
                .unwrap()
                .is_err()
        );
        let compatible = capabilities(
            VideoEncoderCapability::EncoderNotCompiled,
            VideoEncoderCapability::Available,
        );
        let resolved = explicit
            .validated_request(&source, UpscaleEncoderCapabilities::Ready(&compatible))
            .unwrap()
            .unwrap()
            .resolve_video_encoder()
            .unwrap();
        assert_eq!(
            resolved.quality,
            EncoderQuality::NvidiaNvenc(NvencQuality::new(29).unwrap())
        );
        let too_large = media(Some(3840), Some(2160));
        assert!(
            UpscaleDraft::seeded(&too_large, defaults)
                .validation(&too_large)
                .is_err()
        );
        let missing = media(None, None);
        assert!(
            UpscaleDraft::seeded(&missing, defaults)
                .validation(&missing)
                .is_err()
        );
    }

    #[test]
    fn backend_and_codec_quality_values_are_preserved_independently() {
        let source = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&source);
        state.set_cpu_quality(VideoCodec::H264, CpuQuality::new(12).unwrap());
        state.set_cpu_quality(VideoCodec::H265, CpuQuality::new(24).unwrap());
        state.set_nvenc_quality(VideoCodec::H264, NvencQuality::new(8).unwrap());
        state.set_nvenc_quality(VideoCodec::H265, NvencQuality::new(30).unwrap());

        state.set_encoder_selection(VideoEncoderSelection::NvidiaNvenc);
        state.set_codec(VideoCodec::H265);
        state.set_encoder_selection(VideoEncoderSelection::Cpu);
        state.set_codec(VideoCodec::H264);

        assert_eq!(state.cpu_quality(VideoCodec::H264).value(), 12);
        assert_eq!(state.cpu_quality(VideoCodec::H265).value(), 24);
        assert_eq!(state.nvenc_quality(VideoCodec::H264).value(), 8);
        assert_eq!(state.nvenc_quality(VideoCodec::H265).value(), 30);
    }

    #[test]
    fn target_selection_updates_generated_output_name() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);

        state.set_target(&media, UpscaleTarget::Qhd1440);
        assert_eq!(state.target(), UpscaleTarget::Qhd1440);
        assert_eq!(
            state.output_path(),
            Path::new("captures/recording-1440.mp4")
        );

        state.set_target(&media, UpscaleTarget::Uhd8k);
        assert_eq!(state.target(), UpscaleTarget::Uhd8k);
        assert_eq!(state.output_path(), Path::new("captures/recording-8k.mp4"));
    }

    #[test]
    fn first_custom_selection_seeds_the_resolved_preset_boundary() {
        let landscape = media(Some(1920), Some(1080));
        let mut landscape_state = UpscaleDraft::new(&landscape);
        landscape_state.select_custom_target(&landscape);

        assert_eq!(
            landscape_state.target(),
            UpscaleTarget::Custom {
                max_width: 3840,
                max_height: 2160,
            }
        );
        assert_eq!(landscape_state.custom_boundary(), Some((3840, 2160)));
        assert_eq!(
            landscape_state.output_path(),
            PathBuf::from("captures/recording-3840x2160.mp4")
        );

        let portrait = media(Some(1080), Some(1920));
        let mut portrait_state = UpscaleDraft::new(&portrait);
        portrait_state.select_custom_target(&portrait);
        assert_eq!(portrait_state.custom_boundary(), Some((2160, 3840)));
    }

    #[test]
    fn custom_values_survive_preset_switches_and_update_the_request() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);
        state.select_custom_target(&media);
        state.set_custom_boundary(&media, 3000, 2000);

        state.set_target(&media, UpscaleTarget::Uhd8k);
        assert_eq!(state.custom_boundary(), Some((3000, 2000)));
        state.select_custom_target(&media);

        assert_eq!(
            state.request(&media).target,
            UpscaleTarget::Custom {
                max_width: 3000,
                max_height: 2000,
            }
        );
        assert_eq!(
            state.output_dimensions(&media),
            Some(crate::upscale::sizing::OutputDimensions {
                width: 3000,
                height: 1688,
            })
        );
        assert_eq!(
            state.output_path(),
            PathBuf::from("captures/recording-3000x1688.mp4")
        );
    }

    #[test]
    fn invalid_custom_values_are_retained_but_non_runnable() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);
        state.select_custom_target(&media);
        state.set_custom_boundary(&media, 2999, 0);

        assert_eq!(state.custom_boundary(), Some((2999, 0)));
        assert_eq!(state.output_dimensions(&media), None);
        assert!(!state.can_upscale(&media));
        assert!(matches!(
            state.validation(&media),
            Err(UpscaleValidationError::InvalidTargetBoundary {
                target_width: 2999,
                target_height: 0,
            })
        ));
    }

    #[test]
    fn manual_output_stem_survives_custom_dimension_changes() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);
        state.select_custom_target(&media);
        state.set_output_filename_stem(OsString::from("deliberate-name"));

        state.set_custom_boundary(&media, 3000, 2000);

        assert_eq!(
            state.output_path(),
            PathBuf::from("captures/deliberate-name.mp4")
        );
        assert!(state.output_is_customized());
    }

    #[test]
    fn replacement_source_starts_without_retained_custom_values() {
        let first = media(Some(1920), Some(1080));
        let mut first_state = UpscaleDraft::new(&first);
        first_state.select_custom_target(&first);
        first_state.set_custom_boundary(&first, 3000, 2000);

        let replacement = media(Some(1280), Some(720));
        let replacement_state = UpscaleDraft::new(&replacement);

        assert_eq!(replacement_state.target(), UpscaleTarget::Uhd4k);
        assert_eq!(replacement_state.custom_boundary(), None);
    }

    #[test]
    fn codec_selection_updates_state() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);

        state.set_codec(VideoCodec::H265);

        assert_eq!(state.codec(), VideoCodec::H265);
    }

    #[test]
    fn ultrawide_actual_output_uses_shared_aspect_preserving_sizing() {
        let media = media(Some(1920), Some(800));
        let state = UpscaleDraft::new(&media);

        assert_eq!(
            state.output_dimensions(&media),
            Some(crate::upscale::sizing::OutputDimensions {
                width: 3840,
                height: 1600,
            })
        );
    }

    #[test]
    fn pure_request_validity_controls_primary_action() {
        let source = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&source);
        state.set_custom_output_path(PathBuf::from("recording-4k.mp4"));

        assert!(state.can_upscale(&source));

        state.set_custom_output_path(source.path.clone());
        assert!(state.can_upscale(&source));

        state.set_custom_output_path(PathBuf::new());
        assert!(!state.can_upscale(&source));

        state.set_custom_output_path(PathBuf::from("missing-upscale-ui-parent/output.mp4"));
        assert!(state.can_upscale(&source));
    }

    #[test]
    fn invalid_dimensions_and_downscale_target_disable_primary_action() {
        let source = media(Some(3840), Some(2160));
        let mut state = UpscaleDraft::new(&source);
        state.set_custom_output_path(PathBuf::from("recording-upscaled.mp4"));

        assert!(!state.can_upscale(&source));

        state.set_target(&source, UpscaleTarget::Uhd8k);
        assert!(state.can_upscale(&source));

        let missing_dimensions = media(None, Some(1080));
        assert!(!UpscaleDraft::new(&missing_dimensions).can_upscale(&missing_dimensions));
    }

    #[test]
    fn generated_default_filename_uses_selected_target_suffix() {
        let media = media(Some(1920), Some(1080));
        let state = UpscaleDraft::new(&media);

        assert_eq!(
            state.output_path(),
            PathBuf::from("captures/recording-4k.mp4")
        );
        assert!(!state.output_is_customized());
    }

    #[test]
    fn customized_output_stem_is_preserved_across_target_changes() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);
        state.set_custom_output_path(PathBuf::from("exports/final-video.mkv"));

        assert_eq!(
            state.output_path(),
            PathBuf::from("exports/final-video.mp4")
        );
        state.set_output_filename_stem(OsString::from("renamed upscale"));
        assert_eq!(
            state.output_path(),
            PathBuf::from("exports/renamed upscale.mp4")
        );

        state.set_target(&media, UpscaleTarget::Uhd8k);

        assert_eq!(
            state.output_path(),
            PathBuf::from("exports/renamed upscale.mp4")
        );
        assert_eq!(
            state.output_filename_stem(),
            OsString::from("renamed upscale")
        );
        assert!(state.output_is_customized());
    }

    #[test]
    fn edited_filename_stem_preserves_unicode_spaces_and_mp4_extension() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);

        state.set_output_filename_stem(OsString::from("final upscale 日本語"));

        assert_eq!(
            state.output_path(),
            PathBuf::from("captures/final upscale 日本語.mp4")
        );
        assert_eq!(
            state.request(&media).output,
            PathBuf::from("captures/final upscale 日本語.mp4")
        );

        state.set_target(&media, UpscaleTarget::Uhd8k);
        assert_eq!(
            state.output_path(),
            PathBuf::from("captures/final upscale 日本語.mp4")
        );
    }

    #[test]
    fn windows_reserved_device_stem_disables_upscale() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);

        state.set_output_filename_stem(OsString::from("NuL"));

        assert!(!state.can_upscale(&media));
        assert!(state.request(&media).output.as_os_str().is_empty());
    }

    #[test]
    fn request_uses_current_pre_execution_selection() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);
        state.set_target(&media, UpscaleTarget::Uhd8k);
        state.set_codec(VideoCodec::H265);

        let request = state.request(&media);

        assert_eq!(request.input, media.path);
        assert_eq!(request.output, PathBuf::from("captures/recording-8k.mp4"));
        assert_eq!(request.target, UpscaleTarget::Uhd8k);
        assert_eq!(request.codec, VideoCodec::H265);
    }
}

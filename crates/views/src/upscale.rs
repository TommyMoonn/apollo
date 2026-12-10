use ::media::upscale::draft::{UpscaleDraft, UpscaleEncoderCapabilities};
use ::media::{
    media::{model::MediaFile, tools::VideoEncoderCapability},
    upscale::model::{
        CpuQuality, NvencQuality, UpscaleTarget, VideoCodec, VideoEncoderBackend,
        VideoEncoderSelection, capability_for_codec,
    },
};
#[cfg(windows)]
pub(super) const PRESET_TARGETS: [UpscaleTarget; 3] = [
    UpscaleTarget::Qhd1440,
    UpscaleTarget::Uhd4k,
    UpscaleTarget::Uhd8k,
];

/// Parse pixel fields without clamping, rounding or accepting fractional values.
#[cfg(any(windows, test))]
pub(super) fn parse_custom_dimensions(values: &[String; 2]) -> Result<(u32, u32), &'static str> {
    let width = values[0]
        .trim()
        .parse::<u32>()
        .map_err(|_| "Enter width as a whole number of pixels (0 to 4,294,967,295).")?;
    let height = values[1]
        .trim()
        .parse::<u32>()
        .map_err(|_| "Enter height as a whole number of pixels (0 to 4,294,967,295).")?;
    Ok((width, height))
}

/// Display the requested boundary separately from the actual aspect-preserving result.
#[cfg(any(windows, test))]
pub(super) fn sizing_preview(
    media: &MediaFile,
    target: UpscaleTarget,
    input_error: Option<&str>,
) -> ([String; 3], Option<String>) {
    use ::media::upscale::{
        draft::source_dimensions,
        sizing::{calculate_output_dimensions, resolve_target_boundary},
    };
    let source = source_dimensions(media);
    let format_dimensions = |dimensions: Option<(u32, u32)>| {
        dimensions.map_or_else(
            || "Unavailable".to_owned(),
            |(w, h)| format!("{w} × {h} px"),
        )
    };
    let (boundary, actual) = if input_error.is_none() {
        source.map_or((None, None), |(w, h)| {
            (
                resolve_target_boundary(target, w, h).ok(),
                Some(calculate_output_dimensions(w, h, target)),
            )
        })
    } else {
        (None, None)
    };
    let values = [
        format_dimensions(source),
        format_dimensions(boundary.map(|value| (value.width, value.height))),
        format_dimensions(
            actual
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .map(|value| (value.width, value.height)),
        ),
    ];
    let message = input_error.map(str::to_owned).or_else(|| {
        if source.is_none() {
            Some("Source video dimensions are missing or invalid.".to_owned())
        } else {
            actual.and_then(Result::err).map(|error| error.to_string())
        }
    });
    (values, message)
}

/// The selected codec's effective encoder, without starting discovery or changing the draft.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum EncodingState {
    Checking,
    Unavailable(String),
    Ready(::media::upscale::model::ResolvedVideoEncoder),
}

#[cfg(any(windows, test))]
pub(super) fn encoding_state(
    media: &MediaFile,
    draft: &UpscaleDraft,
    capabilities: UpscaleEncoderCapabilities<'_>,
) -> EncodingState {
    match draft.request_for_capabilities(media, capabilities) {
        None => EncodingState::Checking,
        Some(request) => match request.resolve_video_encoder() {
            Ok(encoder) => EncodingState::Ready(encoder),
            Err(error) => EncodingState::Unavailable(error.reason),
        },
    }
}

/// Combine accepted domain validation with transient field errors.
#[cfg(any(windows, test))]
pub(super) fn configuration_ready(
    media: &MediaFile,
    draft: &UpscaleDraft,
    capabilities: UpscaleEncoderCapabilities<'_>,
    fields_valid: bool,
) -> bool {
    fields_valid && matches!(draft.ready_validation(media, capabilities), Some(Ok(())))
}

/// Check source compatibility separately from sizing so both errors remain actionable.
#[cfg(any(windows, test))]
pub(super) fn encoding_format_error(
    media: &MediaFile,
    codec: VideoCodec,
    selection: VideoEncoderSelection,
    state: &EncodingState,
) -> Option<String> {
    use ::media::upscale::validation::resolve_output_pixel_format;
    let format = &media.video_streams.first()?.format;
    let check = |backend| resolve_output_pixel_format(format, codec, backend).err();
    let error = match state {
        EncodingState::Ready(encoder) => check(encoder.backend),
        _ if selection == VideoEncoderSelection::NvidiaNvenc => {
            check(VideoEncoderBackend::NvidiaNvenc)
        }
        _ => check(VideoEncoderBackend::Cpu)
            .filter(|_| check(VideoEncoderBackend::NvidiaNvenc).is_some()),
    };
    error.map(|error| error.to_string())
}

/// Recommend the backend Auto would resolve for this codec, only if it can
/// preserve the source format. Pending discovery does not imply CPU fallback.
#[cfg(any(windows, test))]
pub(super) fn recommended_encoder(
    media: &MediaFile,
    codec: VideoCodec,
    capabilities: UpscaleEncoderCapabilities<'_>,
) -> Option<&'static str> {
    use ::media::upscale::validation::resolve_output_pixel_format;

    let backend = quality_backend(VideoEncoderSelection::Auto, codec, capabilities)?;
    let format = &media.video_streams.first()?.format;
    resolve_output_pixel_format(format, codec, backend).ok()?;
    Some(match backend {
        VideoEncoderBackend::Cpu => "CPU",
        VideoEncoderBackend::NvidiaNvenc => "NVIDIA NVENC",
    })
}

/// Quality is an integer, not a percentage; invalid edits never overwrite the typed draft.
#[cfg(any(windows, test))]
pub(super) fn parse_quality(
    backend: VideoEncoderBackend,
    text: &str,
) -> Option<::media::upscale::model::EncoderQuality> {
    use ::media::upscale::model::EncoderQuality;
    let value = text.trim().parse::<u8>().ok()?;
    match backend {
        VideoEncoderBackend::Cpu => CpuQuality::new(value).map(EncoderQuality::Cpu),
        VideoEncoderBackend::NvidiaNvenc => {
            NvencQuality::new(value).map(EncoderQuality::NvidiaNvenc)
        }
    }
}

#[cfg(any(windows, test))]
pub(super) fn quality_range(backend: VideoEncoderBackend) -> (&'static str, u8, u8) {
    match backend {
        VideoEncoderBackend::Cpu => ("CRF", CpuQuality::MIN, CpuQuality::MAX),
        VideoEncoderBackend::NvidiaNvenc => ("CQ", NvencQuality::MIN, NvencQuality::MAX),
    }
}
#[cfg(windows)]
pub(super) const CODEC_OPTIONS: [&str; 2] = ["H.264", "H.265"];
#[cfg(windows)]
pub(super) const ENCODER_OPTIONS: [&str; 3] = ["Auto", "NVIDIA NVENC", "CPU"];
fn quality_backend(
    selection: VideoEncoderSelection,
    codec: VideoCodec,
    capabilities: UpscaleEncoderCapabilities<'_>,
) -> Option<VideoEncoderBackend> {
    match selection {
        VideoEncoderSelection::Cpu => Some(VideoEncoderBackend::Cpu),
        VideoEncoderSelection::NvidiaNvenc => match capabilities {
            UpscaleEncoderCapabilities::Checking => None,
            UpscaleEncoderCapabilities::Ready(_) => Some(VideoEncoderBackend::NvidiaNvenc),
        },
        VideoEncoderSelection::Auto => match capabilities {
            UpscaleEncoderCapabilities::Checking => None,
            UpscaleEncoderCapabilities::Ready(capabilities) => {
                if *capability_for_codec(capabilities, codec) == VideoEncoderCapability::Available {
                    Some(VideoEncoderBackend::NvidiaNvenc)
                } else {
                    Some(VideoEncoderBackend::Cpu)
                }
            }
        },
    }
}

#[cfg(windows)]
pub(super) fn encoder_option_label(selection: VideoEncoderSelection) -> &'static str {
    match selection {
        VideoEncoderSelection::Auto => "Auto",
        VideoEncoderSelection::Cpu => "CPU",
        VideoEncoderSelection::NvidiaNvenc => "NVIDIA NVENC",
    }
}

#[cfg(windows)]
pub(super) fn target_label(target: UpscaleTarget) -> &'static str {
    match target {
        UpscaleTarget::Qhd1440 => "1440p",
        UpscaleTarget::Uhd4k => "4K",
        UpscaleTarget::Uhd8k => "8K",
        UpscaleTarget::Custom { .. } => "Custom",
    }
}

#[cfg(windows)]
pub(super) fn codec_label(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "H.264",
        VideoCodec::H265 => "H.265",
    }
}

/// Upscale boundaries use the full positive-even u32 domain, not NumberSpec's
/// signed fixed-precision range. Never overflow or admit a zero boundary.
#[cfg(any(windows, test))]
pub(super) fn step_even_dimension(value: u32, increase: bool) -> Option<u32> {
    let next = if increase {
        value.checked_add(2)
    } else {
        value.checked_sub(2)
    }?;
    (next > 0 && next.is_multiple_of(2)).then_some(next)
}

/// Project Upscale output validation into the shared filename and Browse row.
#[cfg(windows)]
pub(super) fn output_snapshot(
    core: &app_core::app::Application,
) -> Option<crate::output::OutputSnapshot> {
    core.upscale_context().map(|(session, media, draft)| {
        let feedback = core
            .discovery()
            .upscale_capabilities()
            .and_then(|capabilities| draft.ready_validation(media, capabilities))
            .and_then(Result::err)
            .filter(|error| {
                matches!(
                    error,
                    ::media::upscale::validation::UpscaleValidationError::Output(_)
                )
            })
            .map(|error| error.to_string());
        (
            session,
            0,
            draft.output_directory().to_path_buf(),
            draft.output_filename_stem().to_string_lossy().into_owned(),
            draft.output_filename_stem().to_str().is_some(),
            feedback,
        )
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn dimension_steps_preserve_positive_even_bounds_without_overflow() {
        use super::step_even_dimension;
        assert_eq!(step_even_dimension(3840, true), Some(3842));
        assert_eq!(step_even_dimension(3840, false), Some(3838));
        assert_eq!(step_even_dimension(2, false), None);
        assert_eq!(step_even_dimension(u32::MAX - 1, true), None);
        assert_eq!(step_even_dimension(3841, true), None);
    }

    use std::ffi::OsString;

    use ::media::{
        media::tools::VideoEncoderCapability,
        upscale::model::{VideoCodec, VideoEncoderBackend, VideoEncoderSelection},
    };

    use super::{UpscaleDraft, UpscaleEncoderCapabilities, quality_backend};

    use crate::test_fixtures::upscale::{capabilities, media};

    #[test]
    fn encoding_preview_resolves_selected_codec_without_fallback_for_explicit_nvenc() {
        use super::{EncodingState, encoding_format_error, encoding_state, parse_quality};
        use ::media::upscale::model::{CpuQuality, EncoderQuality, NvencQuality};
        let mut source = media(Some(1920), Some(1080));
        let mut draft = UpscaleDraft::new(&source);
        let checking = UpscaleEncoderCapabilities::Checking;
        assert_eq!(
            encoding_state(&source, &draft, checking),
            EncodingState::Checking
        );
        draft.set_encoder_selection(VideoEncoderSelection::Cpu);
        assert!(matches!(encoding_state(&source, &draft, checking),
            EncodingState::Ready(encoder) if encoder.quality == EncoderQuality::Cpu(CpuQuality::H264_DEFAULT)));
        let caps = capabilities(
            VideoEncoderCapability::Available,
            VideoEncoderCapability::RuntimeUnavailable {
                reason: "driver missing".into(),
            },
        );
        let ready = UpscaleEncoderCapabilities::Ready(&caps);
        draft.set_encoder_selection(VideoEncoderSelection::Auto);
        assert!(matches!(encoding_state(&source, &draft, ready),
            EncodingState::Ready(encoder) if encoder.backend == VideoEncoderBackend::NvidiaNvenc));
        draft.set_codec(VideoCodec::H265);
        assert!(matches!(encoding_state(&source, &draft, ready),
            EncodingState::Ready(encoder) if encoder.quality == EncoderQuality::Cpu(CpuQuality::H265_DEFAULT)));
        draft.set_encoder_selection(VideoEncoderSelection::NvidiaNvenc);
        assert_eq!(
            encoding_state(&source, &draft, ready),
            EncodingState::Unavailable("driver missing".into())
        );
        draft.set_codec(VideoCodec::H264);
        source.video_streams[0].format.pixel_format = Some("yuv420p10le".into());
        source.video_streams[0].format.bit_depth = Some(10);
        assert!(
            encoding_format_error(
                &source,
                draft.codec(),
                draft.encoder_selection(),
                &encoding_state(&source, &draft, checking)
            )
            .unwrap()
            .contains("H.265")
        );
        draft.set_codec(VideoCodec::H265);
        assert!(
            encoding_format_error(
                &source,
                draft.codec(),
                draft.encoder_selection(),
                &encoding_state(&source, &draft, checking)
            )
            .is_none()
        );
        assert_eq!(
            parse_quality(VideoEncoderBackend::Cpu, "0"),
            Some(EncoderQuality::Cpu(CpuQuality::new(0).unwrap()))
        );
        assert_eq!(
            parse_quality(VideoEncoderBackend::NvidiaNvenc, "51"),
            Some(EncoderQuality::NvidiaNvenc(NvencQuality::new(51).unwrap()))
        );
        for invalid in ["", "-1", "52", "1.5"] {
            assert!(parse_quality(VideoEncoderBackend::Cpu, invalid).is_none());
            assert!(parse_quality(VideoEncoderBackend::NvidiaNvenc, invalid).is_none());
        }
        assert!(parse_quality(VideoEncoderBackend::NvidiaNvenc, "0").is_none());
        assert_eq!(
            super::quality_range(VideoEncoderBackend::Cpu),
            ("CRF", 0, 51)
        );
        assert_eq!(
            super::quality_range(VideoEncoderBackend::NvidiaNvenc),
            ("CQ", 1, 51)
        );
    }

    #[test]
    fn encoder_recommendation_requires_discovered_compatible_backend() {
        use super::recommended_encoder;

        let mut source = media(Some(1920), Some(1080));
        let caps = capabilities(
            VideoEncoderCapability::Available,
            VideoEncoderCapability::EncoderNotCompiled,
        );
        let ready = UpscaleEncoderCapabilities::Ready(&caps);
        assert_eq!(
            recommended_encoder(
                &source,
                VideoCodec::H264,
                UpscaleEncoderCapabilities::Checking
            ),
            None
        );
        assert_eq!(
            recommended_encoder(&source, VideoCodec::H264, ready),
            Some("NVIDIA NVENC")
        );
        assert_eq!(
            recommended_encoder(&source, VideoCodec::H265, ready),
            Some("CPU")
        );
        source.video_streams[0].format.pixel_format = Some("yuv420p10le".into());
        source.video_streams[0].format.bit_depth = Some(10);
        assert_eq!(recommended_encoder(&source, VideoCodec::H264, ready), None);
        assert_eq!(
            recommended_encoder(&source, VideoCodec::H265, ready),
            Some("CPU")
        );
    }

    #[test]
    fn configuration_readiness_requires_both_domain_validation_and_valid_field_text() {
        use super::configuration_ready;
        let source = media(Some(1920), Some(1080));
        let mut draft = UpscaleDraft::new(&source);
        let checking = UpscaleEncoderCapabilities::Checking;
        assert!(!configuration_ready(&source, &draft, checking, true));
        draft.set_encoder_selection(VideoEncoderSelection::Cpu);
        assert!(configuration_ready(&source, &draft, checking, true));
        assert!(!configuration_ready(&source, &draft, checking, false));
        draft.set_custom_boundary(&source, 640, 480);
        draft.select_custom_target(&source);
        assert!(!configuration_ready(&source, &draft, checking, true));
    }

    #[test]
    fn custom_pixel_text_does_not_round_or_clamp() {
        use super::parse_custom_dimensions;
        let parse = |width: &str, height: &str| {
            parse_custom_dimensions(&[width.to_owned(), height.to_owned()])
        };
        assert_eq!(parse("3001", "2000"), Ok((3001, 2000)));
        assert_eq!(parse("0", "2000"), Ok((0, 2000)));
        assert_eq!(parse("4294967295", "2000"), Ok((u32::MAX, 2000)));
        for value in ["", "-1", "1.5", "4294967296", "abc"] {
            assert!(parse(value, "2000").is_err());
            assert!(parse("3000", value).is_err());
        }
    }

    #[test]
    fn preview_distinguishes_boundary_and_actual_output_and_blocks_invalid_text() {
        use super::sizing_preview;
        use ::media::upscale::model::UpscaleTarget;
        let source = media(Some(2560), Some(1080));
        let (values, error) = sizing_preview(&source, UpscaleTarget::Uhd4k, None);
        assert_eq!(
            values,
            ["2560 × 1080 px", "3840 × 2160 px", "3840 × 1620 px"]
        );
        assert_eq!(error, None);
        let (values, error) = sizing_preview(&source, UpscaleTarget::Qhd1440, None);
        assert_eq!(values[1], "2560 × 1440 px");
        assert_eq!(values[2], "Unavailable");
        assert!(error.unwrap().contains("not larger"));
        let target = UpscaleTarget::Custom {
            max_width: 3840,
            max_height: 2160,
        };
        let (values, error) = sizing_preview(&source, target, Some("Enter width"));
        assert_eq!(values[2], "Unavailable");
        assert_eq!(error.as_deref(), Some("Enter width"));
        let (values, error) =
            sizing_preview(&media(Some(1080), Some(1920)), UpscaleTarget::Uhd4k, None);
        assert_eq!(values[1], "2160 × 3840 px");
        assert_eq!(values[2], "2160 × 3840 px");
        assert_eq!(error, None);
        let (values, error) = sizing_preview(&media(None, None), UpscaleTarget::Uhd4k, None);
        assert_eq!(values, ["Unavailable"; 3]);
        assert!(error.is_some());
    }

    #[test]
    fn checking_capability_is_compact_and_keeps_cpu_ready() {
        let source = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&source);

        assert_eq!(
            quality_backend(
                VideoEncoderSelection::Auto,
                VideoCodec::H264,
                UpscaleEncoderCapabilities::Checking,
            ),
            None
        );
        assert!(
            state
                .ready_validation(&source, UpscaleEncoderCapabilities::Checking)
                .is_none()
        );

        state.set_encoder_selection(VideoEncoderSelection::Cpu);
        assert!(matches!(
            state.ready_validation(&source, UpscaleEncoderCapabilities::Checking),
            Some(Ok(()))
        ));
    }

    #[test]
    fn ten_bit_source_disables_h264_with_visible_guidance_and_accepts_h265() {
        let mut source = media(Some(1920), Some(1080));
        source.video_streams[0].format.pixel_format = Some("yuv420p10le".to_owned());
        source.video_streams[0].format.bit_depth = Some(10);
        let mut state = UpscaleDraft::new(&source);
        assert!(!state.can_upscale(&source));
        state.set_codec(VideoCodec::H265);
        assert!(state.can_upscale(&source));
    }

    #[test]
    fn empty_or_unusable_filename_stem_disables_upscale_and_invalidates_request_output() {
        let media = media(Some(1920), Some(1080));
        let mut state = UpscaleDraft::new(&media);

        for stem in ["", "   ", "../escape", "bad\\name"] {
            state.set_output_filename_stem(OsString::from(stem));
            assert!(
                !state.can_upscale(&media),
                "{stem:?} should not be runnable"
            );
            assert!(state.request(&media).output.as_os_str().is_empty());
            assert!(state.validation(&media).is_err());
        }
    }
}

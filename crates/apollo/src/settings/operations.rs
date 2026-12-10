//! Typed defaults for future operation drafts, never admitted requests.
use ::media::audio_extract::model::{AudioExtractDefaults, AudioExtractFormat, BatchTrackPolicy};
use ::media::audio_mix::model::{
    AudioMixDefaults, LoudnessTargets, OutputContainer, TrackGain, TrackPolicy,
};
use ::media::frame_capture::{
    frame_index::FrameStep,
    model::{FrameCaptureDefaults, FrameCaptureFormat},
};
use ::media::media::container::MediaContainer;
use ::media::remux::model::RemuxDefaults;
use ::media::upscale::model::{
    CpuQuality, NvencQuality, UpscaleDefaults, UpscaleTarget, VideoCodec, VideoEncoderSelection,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OutputDestination {
    #[default]
    Source,
    LastOutput,
    Custom,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct OutputDefaults {
    #[serde(default, deserialize_with = "super::deserialize_default")]
    pub(crate) destination: OutputDestination,
    #[serde(default, deserialize_with = "super::deserialize_default")]
    pub(crate) custom_directory: Option<PathBuf>,
}

impl OutputDefaults {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct OperationDefaults {
    #[serde(default, with = "audio_mix")]
    pub(crate) audio_mix: AudioMixDefaults,
    #[serde(default, with = "upscale", skip_serializing_if = "upscale::is_default")]
    pub(crate) upscale: UpscaleDefaults,
    #[serde(default, with = "remux", skip_serializing_if = "remux::is_default")]
    pub(crate) remux: RemuxDefaults,
    #[serde(
        default,
        with = "audio_extract",
        skip_serializing_if = "audio_extract::is_default"
    )]
    pub(crate) audio_extract: AudioExtractDefaults,
    #[serde(
        default,
        with = "frame_capture",
        skip_serializing_if = "frame_capture::is_default"
    )]
    pub(crate) frame_capture: FrameCaptureDefaults,
}

impl OperationDefaults {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

// Keep the persistence boundary separate from the operation's domain types.
mod audio_mix {
    use super::*;
    use serde::{Deserializer, Serializer};
    use serde_json::{Value, json};

    pub(super) fn serialize<S: Serializer>(
        prefs: &AudioMixDefaults,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        json!({
            "track_policy": match prefs.track_policy { TrackPolicy::All => "all", TrackPolicy::First => "first" },
            "gain_tenths_db": prefs.gain.tenths_db(),
            "normalization_enabled": prefs.normalization_enabled,
            "integrated_loudness_tenths": prefs.targets.integrated_loudness_tenths(),
            "maximum_true_peak_tenths": prefs.targets.maximum_true_peak_tenths(),
            "loudness_range_tenths": prefs.targets.loudness_range_tenths(),
            "container": prefs.container.extension(),
        }).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<AudioMixDefaults, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let mut prefs = AudioMixDefaults::default();
        let integer = |key: &str| value.get(key)?.as_i64().and_then(|n| i16::try_from(n).ok());
        if value.get("track_policy").and_then(Value::as_str) == Some("first") {
            prefs.track_policy = TrackPolicy::First;
        }
        if let Some(gain) = integer("gain_tenths_db")
            .map(TrackGain::from_tenths_db)
            .filter(|gain| gain.is_valid())
        {
            prefs.gain = gain;
        }
        prefs.normalization_enabled = value
            .get("normalization_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let targets = prefs.targets;
        let candidate = LoudnessTargets::from_tenths(
            integer("integrated_loudness_tenths").unwrap_or(targets.integrated_loudness_tenths()),
            integer("maximum_true_peak_tenths").unwrap_or(targets.maximum_true_peak_tenths()),
            integer("loudness_range_tenths").unwrap_or(targets.loudness_range_tenths()),
        );
        prefs.targets = LoudnessTargets::from_tenths(
            if candidate.integrated_loudness_is_valid() {
                candidate.integrated_loudness_tenths()
            } else {
                targets.integrated_loudness_tenths()
            },
            if candidate.maximum_true_peak_is_valid() {
                candidate.maximum_true_peak_tenths()
            } else {
                targets.maximum_true_peak_tenths()
            },
            if candidate.loudness_range_is_valid() {
                candidate.loudness_range_tenths()
            } else {
                targets.loudness_range_tenths()
            },
        );
        if value.get("container").and_then(Value::as_str) == Some("mkv") {
            prefs.container = OutputContainer::Mkv;
        }
        Ok(prefs)
    }
}

mod upscale {
    use super::*;
    use serde::{Deserializer, Serializer};
    use serde_json::{Value, json};

    pub(super) fn is_default(prefs: &UpscaleDefaults) -> bool {
        *prefs == UpscaleDefaults::default()
    }

    pub(super) fn serialize<S: Serializer>(
        prefs: &UpscaleDefaults,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let (width, height) = prefs.target.boundary();
        let enc = prefs.encoder_settings;
        json!({
            "target": match prefs.target { UpscaleTarget::Qhd1440 => "1440p", UpscaleTarget::Uhd4k => "4k", UpscaleTarget::Uhd8k => "8k", UpscaleTarget::Custom { .. } => "custom" },
            "max_width": width,
            "max_height": height,
            "codec": match prefs.codec { VideoCodec::H264 => "h264", VideoCodec::H265 => "h265" },
            "encoder": match enc.selection() { VideoEncoderSelection::Auto => "auto", VideoEncoderSelection::Cpu => "cpu", VideoEncoderSelection::NvidiaNvenc => "nvenc" },
            "h264_crf": enc.cpu_quality(VideoCodec::H264).value(),
            "h265_crf": enc.cpu_quality(VideoCodec::H265).value(),
            "h264_cq": enc.nvenc_quality(VideoCodec::H264).value(),
            "h265_cq": enc.nvenc_quality(VideoCodec::H265).value(),
        }).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<UpscaleDefaults, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let mut prefs = UpscaleDefaults::default();
        let text = |key: &str| value.get(key).and_then(Value::as_str);
        let integer = |key: &str| value.get(key).and_then(Value::as_u64);
        prefs.target = match text("target") {
            Some("1440p") => UpscaleTarget::Qhd1440,
            Some("8k") => UpscaleTarget::Uhd8k,
            Some("custom") => {
                let custom = integer("max_width")
                    .and_then(|n| u32::try_from(n).ok())
                    .zip(integer("max_height").and_then(|n| u32::try_from(n).ok()))
                    .map(|(max_width, max_height)| UpscaleTarget::Custom {
                        max_width,
                        max_height,
                    });
                custom
                    .filter(|target| {
                        ::media::upscale::sizing::validate_target_boundary(*target).is_ok()
                    })
                    .unwrap_or(prefs.target)
            }
            _ => prefs.target,
        };
        if text("codec") == Some("h265") {
            prefs.codec = VideoCodec::H265;
        }
        prefs.encoder_settings.set_selection(match text("encoder") {
            Some("cpu") => VideoEncoderSelection::Cpu,
            Some("nvenc") => VideoEncoderSelection::NvidiaNvenc,
            _ => VideoEncoderSelection::Auto,
        });
        for (codec, crf, cq) in [
            (VideoCodec::H264, "h264_crf", "h264_cq"),
            (VideoCodec::H265, "h265_crf", "h265_cq"),
        ] {
            if let Some(quality) = integer(crf)
                .and_then(|n| u8::try_from(n).ok())
                .and_then(CpuQuality::new)
            {
                prefs.encoder_settings.set_cpu_quality(codec, quality);
            }
            if let Some(quality) = integer(cq)
                .and_then(|n| u8::try_from(n).ok())
                .and_then(NvencQuality::new)
            {
                prefs.encoder_settings.set_nvenc_quality(codec, quality);
            }
        }
        Ok(prefs)
    }
}

mod remux {
    use super::*;
    use serde::{Deserializer, Serializer};
    use serde_json::{Value, json};

    pub(super) fn is_default(prefs: &RemuxDefaults) -> bool {
        *prefs == RemuxDefaults::default()
    }

    pub(super) fn serialize<S: Serializer>(
        prefs: &RemuxDefaults,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        json!({"container": prefs.container.extension()}).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<RemuxDefaults, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let mut prefs = RemuxDefaults::default();
        if value.get("container").and_then(Value::as_str) == Some("mp4") {
            prefs.container = MediaContainer::Mp4;
        }
        Ok(prefs)
    }
}

mod audio_extract {
    use super::*;
    use serde::{Deserializer, Serializer};
    use serde_json::{Value, json};

    pub(super) fn is_default(prefs: &AudioExtractDefaults) -> bool {
        *prefs == AudioExtractDefaults::default()
    }

    pub(super) fn serialize<S: Serializer>(
        prefs: &AudioExtractDefaults,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        json!({
            "format": match prefs.format { AudioExtractFormat::Original => "original", AudioExtractFormat::Aac => "aac", AudioExtractFormat::Flac => "flac" },
            "batch_track_policy": match prefs.batch_track_policy { BatchTrackPolicy::ReviewMultiple => "review_multiple", BatchTrackPolicy::First => "first" },
        }).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<AudioExtractDefaults, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(AudioExtractDefaults {
            format: match value.get("format").and_then(Value::as_str) {
                Some("aac") => AudioExtractFormat::Aac,
                Some("flac") => AudioExtractFormat::Flac,
                _ => AudioExtractFormat::Original,
            },
            batch_track_policy: match value.get("batch_track_policy").and_then(Value::as_str) {
                Some("first") => BatchTrackPolicy::First,
                _ => BatchTrackPolicy::ReviewMultiple,
            },
        })
    }
}

mod frame_capture {
    use super::*;
    use serde::{Deserializer, Serializer};
    use serde_json::{Value, json};

    pub(super) fn is_default(prefs: &FrameCaptureDefaults) -> bool {
        *prefs == FrameCaptureDefaults::default()
    }

    pub(super) fn serialize<S: Serializer>(
        prefs: &FrameCaptureDefaults,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        json!({
            "format": match prefs.format { FrameCaptureFormat::Png => "png", FrameCaptureFormat::Jpeg => "jpeg" },
            "step": prefs.step.count(),
        }).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<FrameCaptureDefaults, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let mut prefs = FrameCaptureDefaults::default();
        if value.get("format").and_then(Value::as_str) == Some("jpeg") {
            prefs.format = FrameCaptureFormat::Jpeg;
        }
        if let Some(step) = value
            .get("step")
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
            .and_then(FrameStep::from_count)
        {
            prefs.step = step;
        }
        Ok(prefs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::AppSettings;

    #[test]
    fn defaults_migrate_and_recover_invalid_fields_independently() {
        let old: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.operations, OperationDefaults::default());
        let mut prefs: AppSettings = serde_json::from_str(r#"{"operations":{"audio_mix":{"track_policy":"first","gain_tenths_db":9999,"normalization_enabled":true,"integrated_loudness_tenths":-205,"maximum_true_peak_tenths":"bad","loudness_range_tenths":75,"container":"mkv"}}}"#).unwrap();
        let mix = prefs.operations.audio_mix;
        assert_eq!(mix.track_policy, TrackPolicy::First);
        assert_eq!(mix.gain, TrackGain::ZERO);
        assert!(mix.normalization_enabled);
        assert_eq!(mix.targets, LoudnessTargets::from_tenths(-205, -15, 75));
        assert_eq!(mix.container, OutputContainer::Mkv);
        prefs.operations.audio_mix.gain = TrackGain::from_tenths_db(-35);
        let restored: AppSettings =
            serde_json::from_value(serde_json::to_value(&prefs).unwrap()).unwrap();
        assert_eq!(restored, prefs);
        let mut reset = restored;
        reset.operations.audio_mix = AudioMixDefaults::default();
        assert!(reset.operations.is_default());
        assert!(
            serde_json::to_value(reset)
                .unwrap()
                .get("operations")
                .is_none()
        );
    }

    #[test]
    fn upscale_defaults_recover_invalid_fields_and_reset_independently() {
        let mut settings: AppSettings = serde_json::from_str(r#"{"operations":{"audio_mix":{"track_policy":"first"},"upscale":{"target":"custom","max_width":3001,"max_height":2000,"codec":"h265","encoder":"nvenc","h264_crf":12,"h265_crf":52,"h264_cq":0,"h265_cq":31}}}"#).unwrap();
        let prefs = settings.operations.upscale;
        assert_eq!(prefs.target, UpscaleTarget::Uhd4k);
        assert_eq!(prefs.codec, VideoCodec::H265);
        assert_eq!(
            prefs.encoder_settings.selection(),
            VideoEncoderSelection::NvidiaNvenc
        );
        assert_eq!(
            prefs.encoder_settings.cpu_quality(VideoCodec::H264).value(),
            12
        );
        assert_eq!(
            prefs.encoder_settings.cpu_quality(VideoCodec::H265),
            CpuQuality::H265_DEFAULT
        );
        assert_eq!(
            prefs.encoder_settings.nvenc_quality(VideoCodec::H264),
            NvencQuality::DEFAULT
        );
        assert_eq!(
            prefs
                .encoder_settings
                .nvenc_quality(VideoCodec::H265)
                .value(),
            31
        );
        settings.operations.upscale.target = UpscaleTarget::Custom {
            max_width: 3000,
            max_height: 2000,
        };
        let restored: AppSettings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        settings.operations.upscale = UpscaleDefaults::default();
        assert_eq!(
            settings.operations.audio_mix.track_policy,
            TrackPolicy::First
        );
        assert!(
            serde_json::to_value(&settings).unwrap()["operations"]
                .get("upscale")
                .is_none()
        );
    }
    #[test]
    fn remux_and_extract_defaults_round_trip_and_reset_independently() {
        let mut settings: AppSettings = serde_json::from_str(r#"{"operations":{"audio_mix":{"track_policy":"first"},"remux":{"container":"mp4"},"audio_extract":{"format":"flac","batch_track_policy":"first"}}}"#).unwrap();
        assert_eq!(settings.operations.remux.container, MediaContainer::Mp4);
        assert_eq!(
            settings.operations.audio_extract.format,
            AudioExtractFormat::Flac
        );
        assert_eq!(
            settings.operations.audio_extract.batch_track_policy,
            BatchTrackPolicy::First
        );
        let restored: AppSettings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        settings.operations.remux = RemuxDefaults::default();
        assert_eq!(
            settings.operations.audio_extract,
            restored.operations.audio_extract
        );
        settings.operations.audio_extract = AudioExtractDefaults::default();
        assert_eq!(
            settings.operations.audio_mix.track_policy,
            TrackPolicy::First
        );
        let json = serde_json::to_value(&settings).unwrap();
        assert!(json["operations"].get("remux").is_none());
        assert!(json["operations"].get("audio_extract").is_none());
        let malformed: AppSettings = serde_json::from_str(r#"{"operations":{"remux":{"container":42},"audio_extract":{"format":"aac","batch_track_policy":"unknown"}}}"#).unwrap();
        assert_eq!(malformed.operations.remux, RemuxDefaults::default());
        assert_eq!(
            malformed.operations.audio_extract.format,
            AudioExtractFormat::Aac
        );
        assert_eq!(
            malformed.operations.audio_extract.batch_track_policy,
            BatchTrackPolicy::ReviewMultiple
        );
    }
    #[test]
    fn frame_capture_defaults_validate_round_trip_and_reset_independently() {
        let mut settings: AppSettings = serde_json::from_str(r#"{"operations":{"remux":{"container":"mp4"},"frame_capture":{"format":"jpeg","step":37}}}"#).unwrap();
        assert_eq!(
            settings.operations.frame_capture.format,
            FrameCaptureFormat::Jpeg
        );
        assert_eq!(
            settings.operations.frame_capture.step,
            FrameStep::custom(37).unwrap()
        );
        let restored: AppSettings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        for invalid in [
            serde_json::json!(0),
            serde_json::json!(101),
            serde_json::json!("5"),
            serde_json::json!(-1),
        ] {
            let parsed: AppSettings = serde_json::from_value(serde_json::json!({"operations":{"frame_capture":{"format":"jpeg","step":invalid}}})).unwrap();
            assert_eq!(
                parsed.operations.frame_capture.format,
                FrameCaptureFormat::Jpeg
            );
            assert_eq!(parsed.operations.frame_capture.step, FrameStep::One);
        }
        let parsed: AppSettings = serde_json::from_str(
            r#"{"operations":{"frame_capture":{"format":"unsupported","step":10}}}"#,
        )
        .unwrap();
        assert_eq!(
            parsed.operations.frame_capture.format,
            FrameCaptureFormat::Png
        );
        assert_eq!(parsed.operations.frame_capture.step, FrameStep::Ten);
        let maximum: AppSettings =
            serde_json::from_str(r#"{"operations":{"frame_capture":{"step":100}}}"#).unwrap();
        assert_eq!(
            maximum.operations.frame_capture.step,
            FrameStep::custom(100).unwrap()
        );
        settings.operations.frame_capture = FrameCaptureDefaults::default();
        assert_eq!(settings.operations.remux.container, MediaContainer::Mp4);
        assert!(
            serde_json::to_value(settings).unwrap()["operations"]
                .get("frame_capture")
                .is_none()
        );
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use crate::settings::AppSettings;

    #[test]
    fn output_preferences_round_trip_fallback_and_reset_preserve_history() {
        let root = tempfile::tempdir().unwrap();
        let custom = root.path().join("custom");
        let last = root.path().join("last");
        std::fs::create_dir(&custom).unwrap();
        std::fs::create_dir(&last).unwrap();
        let mut settings = AppSettings::default();
        settings.remember_output(&last.join("clip.mkv"));
        assert_eq!(settings.output_seed(), None);
        settings.output_defaults.destination = OutputDestination::LastOutput;
        assert_eq!(settings.output_seed(), Some(last.clone()));
        assert!(!settings.choose_output_directory(PathBuf::from("relative")));
        assert!(!settings.choose_output_directory(root.path().join("missing")));
        assert_eq!(
            settings.output_defaults.destination,
            OutputDestination::LastOutput
        );
        assert!(settings.choose_output_directory(custom.clone()));
        let restored: AppSettings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        assert_eq!(restored.output_seed(), Some(custom.clone()));
        std::fs::remove_dir(&custom).unwrap();
        assert_eq!(restored.output_seed(), None);
        settings.operations.remux.container = MediaContainer::Mp4;
        settings.reset_operation_defaults();
        assert!(settings.operations.is_default());
        assert!(settings.output_defaults.is_default());
        assert_eq!(settings.output_directory(root.path()), Some(last));
        let malformed: AppSettings = serde_json::from_str(r#"{"output_defaults":{"destination":"custom","custom_directory":12},"operations":{"remux":{"container":"mp4"}}}"#).unwrap();
        assert_eq!(malformed.output_seed(), None);
        assert_eq!(malformed.operations.remux.container, MediaContainer::Mp4);
    }
}

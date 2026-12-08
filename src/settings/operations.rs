//! Typed defaults for future operation drafts, never admitted requests.
use crate::audio_mix::model::{
    AudioMixDefaults, LoudnessTargets, OutputContainer, TrackGain, TrackPolicy,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct OperationDefaults {
    #[serde(default, with = "audio_mix")]
    pub(crate) audio_mix: AudioMixDefaults,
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
}

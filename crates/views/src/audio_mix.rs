use ::media::{
    audio_mix::{
        model::{LoudnessTargets, TrackGain},
        validation::AudioMixValidationError,
    },
    media::{
        model::{AudioStream, MediaFile},
        output::MediaOutputError,
    },
};
use ::ui::number::NumberSpec;
use std::collections::HashMap;
const UNTITLED_AUDIO: &str = "Untitled audio";
const MAXIMUM_TRUE_PEAK_LABEL: &str = "Maximum true peak";
const LOUDNESS_RANGE_LABEL: &str = "Loudness range";
const INTEGRATED_LOUDNESS_LABEL: &str = "Integrated loudness";
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioMixPresentation {
    pub(super) tracks: Vec<TrackPresentation>,
}

#[cfg(windows)]
impl AudioMixPresentation {
    pub fn new(media: &MediaFile) -> Self {
        Self {
            tracks: track_presentations(media),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TrackPresentation {
    pub(super) stream_index: u32,
    pub(super) title: String,
    pub(super) metadata: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrackIdentity {
    stream_index: u32,
    title: String,
    channel: Option<String>,
    language: Option<String>,
    codec: Option<String>,
}

#[cfg(any(windows, test))]
pub(super) const GAIN_SPEC: NumberSpec = NumberSpec {
    minimum: TrackGain::MIN.tenths_db(),
    maximum: TrackGain::MAX.tenths_db(),
    step: 5,
    unit: "dB",
    whole_units: false,
};
#[cfg(any(windows, test))]
pub(super) fn parse_track_gain(text: &str) -> Option<TrackGain> {
    GAIN_SPEC.parse(text).map(TrackGain::from_tenths_db)
}
#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
pub(super) struct TargetField {
    pub label: &'static str,
    pub spec: NumberSpec,
    pub value: fn(LoudnessTargets) -> i16,
}
#[cfg(any(windows, test))]
pub(super) const TARGET_FIELDS: [TargetField; 3] = [
    TargetField {
        label: INTEGRATED_LOUDNESS_LABEL,
        spec: NumberSpec {
            minimum: LoudnessTargets::MIN_INTEGRATED_LOUDNESS_TENTHS,
            maximum: LoudnessTargets::MAX_INTEGRATED_LOUDNESS_TENTHS,
            step: 5,
            unit: "LUFS",
            whole_units: false,
        },
        value: LoudnessTargets::integrated_loudness_tenths,
    },
    TargetField {
        label: MAXIMUM_TRUE_PEAK_LABEL,
        spec: NumberSpec {
            minimum: LoudnessTargets::MIN_MAXIMUM_TRUE_PEAK_TENTHS,
            maximum: LoudnessTargets::MAX_MAXIMUM_TRUE_PEAK_TENTHS,
            step: 1,
            unit: "dBTP",
            whole_units: false,
        },
        value: LoudnessTargets::maximum_true_peak_tenths,
    },
    TargetField {
        label: LOUDNESS_RANGE_LABEL,
        spec: NumberSpec {
            minimum: LoudnessTargets::MIN_LOUDNESS_RANGE_TENTHS,
            maximum: LoudnessTargets::MAX_LOUDNESS_RANGE_TENTHS,
            step: 5,
            unit: "LU",
            whole_units: false,
        },
        value: LoudnessTargets::loudness_range_tenths,
    },
];

pub(super) fn audio_mix_ready_feedback(error: &AudioMixValidationError) -> Option<&'static str> {
    match error {
        AudioMixValidationError::OutputExtensionMismatch { actual: None, .. }
        | AudioMixValidationError::Output(MediaOutputError::InvalidOutputPath(_)) => {
            Some("Enter a usable output filename.")
        }
        AudioMixValidationError::OutputExtensionMismatch { .. } => {
            Some("Output filename must match the selected container.")
        }
        AudioMixValidationError::UnsupportedChannelLayout { .. } => {
            Some("Audio Mix currently supports mono and stereo tracks only.")
        }
        _ => None,
    }
}

fn track_presentations(media: &MediaFile) -> Vec<TrackPresentation> {
    let identities = media
        .audio_streams
        .iter()
        .map(|stream| TrackIdentity {
            stream_index: stream.stream_index,
            title: track_title(stream),
            channel: channel_description(stream),
            language: nonempty(stream.language.as_deref()).map(str::to_owned),
            codec: nonempty(stream.codec.as_deref()).map(str::to_owned),
        })
        .collect::<Vec<_>>();

    let mut title_channel_groups: HashMap<(String, Option<String>), Vec<usize>> = HashMap::new();
    for (index, identity) in identities.iter().enumerate() {
        title_channel_groups
            .entry((
                identity.title.clone(),
                normalized_key(identity.channel.as_deref()),
            ))
            .or_default()
            .push(index);
    }

    let mut show_language = vec![false; identities.len()];
    for indexes in title_channel_groups
        .values()
        .filter(|indexes| indexes.len() > 1)
    {
        if group_values_differ(indexes, |index| {
            normalized_key(identities[index].language.as_deref())
        }) {
            for &index in indexes {
                show_language[index] = true;
            }
        }
    }

    let mut residual_groups: HashMap<(String, Option<String>, Option<String>), Vec<usize>> =
        HashMap::new();
    for (index, identity) in identities.iter().enumerate() {
        residual_groups
            .entry((
                identity.title.clone(),
                normalized_key(identity.channel.as_deref()),
                show_language[index]
                    .then(|| normalized_key(identity.language.as_deref()))
                    .flatten(),
            ))
            .or_default()
            .push(index);
    }

    let mut show_codec = vec![false; identities.len()];
    for indexes in residual_groups.values().filter(|indexes| indexes.len() > 1) {
        if group_values_differ(indexes, |index| {
            normalized_key(identities[index].codec.as_deref())
        }) {
            for &index in indexes {
                show_codec[index] = true;
            }
        }
    }

    identities
        .into_iter()
        .enumerate()
        .map(|(index, identity)| {
            let metadata = track_metadata(&identity, show_language[index], show_codec[index]);
            TrackPresentation {
                stream_index: identity.stream_index,
                title: identity.title,
                metadata,
            }
        })
        .collect()
}

fn track_title(stream: &AudioStream) -> String {
    stream
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or(UNTITLED_AUDIO)
        .to_owned()
}

fn track_metadata(
    identity: &TrackIdentity,
    show_language: bool,
    show_codec: bool,
) -> Option<String> {
    let mut parts = Vec::new();

    if let Some(channel) = &identity.channel {
        parts.push(channel.clone());
    }

    if show_language && let Some(language) = &identity.language {
        parts.push(language.clone());
    }
    if show_codec && let Some(codec) = &identity.codec {
        parts.push(codec.clone());
    }

    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn group_values_differ(
    indexes: &[usize],
    mut value_for: impl FnMut(usize) -> Option<String>,
) -> bool {
    let Some((&first, rest)) = indexes.split_first() else {
        return false;
    };
    let first_value = value_for(first);

    rest.iter().any(|&index| value_for(index) != first_value)
}

fn normalized_key(value: Option<&str>) -> Option<String> {
    nonempty(value).map(|value| value.to_ascii_lowercase())
}

fn channel_description(stream: &AudioStream) -> Option<String> {
    if let Some(layout) = nonempty(stream.channel_layout.as_deref()) {
        return Some(match layout.to_ascii_lowercase().as_str() {
            "mono" => "Mono".to_owned(),
            "stereo" => "Stereo".to_owned(),
            _ => layout.to_owned(),
        });
    }

    stream.channels.map(|channels| match channels {
        1 => "Mono".to_owned(),
        2 => "Stereo".to_owned(),
        channels => format!("{channels} ch"),
    })
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

#[cfg(windows)]
pub(super) const TRACK_GAIN_CONTROL_WIDTH: f32 = 86.0;

#[cfg(windows)]
pub(super) const FORMATS: [::media::audio_mix::model::OutputContainer; 2] = [
    ::media::audio_mix::model::OutputContainer::Mp4,
    ::media::audio_mix::model::OutputContainer::Mkv,
];
#[cfg(windows)]
pub(super) const FORMAT_OPTIONS: [&str; 2] = ["MP4", "MKV"];

#[cfg(windows)]
pub(super) fn format_index(container: ::media::audio_mix::model::OutputContainer) -> usize {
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
    core.edit_audio_mix(
        session,
        app_core::app::audio_mix::MixerAction::Container(container),
    );
    true
}

#[cfg(windows)]
pub(super) fn output_snapshot(
    core: &mut app_core::app::Application,
) -> Option<crate::output::OutputSnapshot> {
    let mixer_validation = core.audio_mix_validation();
    core.audio_mix_context().map(|(session, _, draft)| {
        let feedback = mixer_validation.and_then(Result::err).map(|error| {
            audio_mix_ready_feedback(&error)
                .map(str::to_owned)
                .unwrap_or_else(|| error.to_string())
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
    #[test]
    fn gain_hint_uses_decibels_not_tenths() {
        assert_eq!(super::GAIN_SPEC.range_hint(), "(−60–12 dB)");
    }

    #[test]
    fn gain_input_uses_the_same_fixed_precision_values_as_the_draft() {
        use super::{GAIN_SPEC, parse_track_gain};
        for (text, tenths) in [
            ("-60 dB", -600),
            ("-1.3", -15),
            ("0", 0),
            ("12", 120),
            ("99", 120),
        ] {
            let parsed = parse_track_gain(text).unwrap();
            assert_eq!(parsed.tenths_db(), tenths);
            assert_eq!(
                parse_track_gain(&GAIN_SPEC.format(parsed.tenths_db())),
                Some(parsed)
            );
        }
        assert_eq!(parse_track_gain("NaN"), None);
    }

    use std::ffi::OsString;

    use super::{UNTITLED_AUDIO, audio_mix_ready_feedback, track_presentations};
    use ::media::audio_mix::draft::AudioMixDraft;
    use ::media::audio_mix::model::{LoudnessTargets, TrackGain};
    use ::media::audio_mix::validation::AudioMixValidationError;

    use crate::test_fixtures::audio_mix::media;

    #[test]
    fn normalization_fields_use_domain_bounds_steps_and_units() {
        use super::TARGET_FIELDS;
        let defaults = LoudnessTargets::default();
        for (field, (label, value, step, unit)) in TARGET_FIELDS.iter().zip([
            ("Integrated loudness", -160, 5, "LUFS"),
            ("Maximum true peak", -15, 1, "dBTP"),
            ("Loudness range", 110, 5, "LU"),
        ]) {
            assert_eq!(field.label, label);
            assert_eq!((field.value)(defaults), value);
            assert_eq!(field.spec.step, step);
            assert_eq!(field.spec.unit, unit);
            assert_eq!(field.spec.parse("NaN"), None);
            assert_eq!(field.spec.parse("-9999"), Some(field.spec.minimum));
            assert_eq!(field.spec.parse("9999"), Some(field.spec.maximum));
            assert_eq!(
                field
                    .spec
                    .parse(&format!("{} {unit}", f64::from(value) / 10.)),
                Some(value)
            );
            assert_eq!(field.spec.step_value(value + step), value + step);
        }
    }

    #[test]
    fn unsupported_channel_layout_has_ready_state_feedback() {
        let error = AudioMixValidationError::UnsupportedChannelLayout {
            stream_index: 8,
            channels: Some(6),
            channel_layout: Some("5.1".to_owned()),
        };

        assert_eq!(
            audio_mix_ready_feedback(&error),
            Some("Audio Mix currently supports mono and stereo tracks only.")
        );
    }

    #[test]
    fn missing_or_blank_title_falls_back_without_stream_numbers() {
        let mut media = media();
        media.audio_streams[0].title = Some("   ".to_owned());
        let rows = track_presentations(&media);

        assert_eq!(rows[0].title, UNTITLED_AUDIO);
        assert_eq!(rows[2].title, UNTITLED_AUDIO);
        assert!(!rows[0].title.contains('1'));
        assert!(!rows[2].title.contains('9'));
    }

    #[test]
    fn unique_titles_do_not_add_codec_or_language_metadata() {
        let rows = track_presentations(&media());

        assert_eq!(rows[0].metadata.as_deref(), Some("Stereo"));
        assert_eq!(rows[1].metadata.as_deref(), Some("Mono"));
        assert_eq!(rows[2].metadata.as_deref(), Some("Stereo"));
    }

    #[test]
    fn duplicate_titles_distinguished_by_channel_do_not_add_codec_or_language() {
        let mut media = media();
        media.audio_streams[0].title = Some("Commentary".to_owned());
        media.audio_streams[1].title = Some("Commentary".to_owned());
        let rows = track_presentations(&media);

        assert_eq!(rows[0].metadata.as_deref(), Some("Stereo"));
        assert_eq!(rows[1].metadata.as_deref(), Some("Mono"));
        assert_eq!(rows[2].metadata.as_deref(), Some("Stereo"));
    }

    #[test]
    fn duplicate_title_and_channel_use_language_when_it_distinguishes() {
        let mut media = media();
        media.audio_streams[0].title = Some("Commentary".to_owned());
        media.audio_streams[1].title = Some("Commentary".to_owned());
        media.audio_streams[1].channel_layout = Some("stereo".to_owned());
        media.audio_streams[1].channels = Some(2);
        media.audio_streams[1].language = Some("jpn".to_owned());
        let rows = track_presentations(&media);

        assert_eq!(rows[0].metadata.as_deref(), Some("Stereo · eng"));
        assert_eq!(rows[1].metadata.as_deref(), Some("Stereo · jpn"));
    }

    #[test]
    fn duplicate_title_channel_and_language_use_codec_when_it_distinguishes() {
        let mut media = media();
        media.audio_streams[0].title = Some("Commentary".to_owned());
        media.audio_streams[1].title = Some("Commentary".to_owned());
        media.audio_streams[1].channel_layout = Some("stereo".to_owned());
        media.audio_streams[1].channels = Some(2);
        media.audio_streams[1].language = Some("eng".to_owned());
        media.audio_streams[1].codec = Some("opus".to_owned());
        let rows = track_presentations(&media);

        assert_eq!(rows[0].metadata.as_deref(), Some("Stereo · aac"));
        assert_eq!(rows[1].metadata.as_deref(), Some("Stereo · opus"));
    }

    #[test]
    fn identical_language_and_codec_are_not_redundantly_appended() {
        let mut media = media();
        media.audio_streams[0].title = Some("Commentary".to_owned());
        media.audio_streams[1].title = Some("Commentary".to_owned());
        media.audio_streams[1].channel_layout = Some("stereo".to_owned());
        media.audio_streams[1].channels = Some(2);
        media.audio_streams[1].language = Some("eng".to_owned());
        media.audio_streams[1].codec = Some("aac".to_owned());
        let rows = track_presentations(&media);

        assert_eq!(rows[0].metadata.as_deref(), Some("Stereo"));
        assert_eq!(rows[1].metadata.as_deref(), Some("Stereo"));
    }

    #[test]
    fn missing_disambiguation_metadata_remains_safe_and_does_not_use_stream_numbers() {
        let mut media = media();
        for stream in &mut media.audio_streams[..2] {
            stream.title = None;
            stream.channel_layout = None;
            stream.channels = None;
            stream.language = None;
            stream.codec = None;
        }
        let rows = track_presentations(&media);

        assert_eq!(rows[0].title, UNTITLED_AUDIO);
        assert_eq!(rows[1].title, UNTITLED_AUDIO);
        assert_eq!(rows[0].metadata, None);
        assert_eq!(rows[1].metadata, None);
        assert!(!rows[0].title.contains('1'));
        assert!(!rows[1].title.contains('4'));
    }

    #[test]
    fn typed_gain_rejects_incomplete_and_nonfinite_text_and_clamps_to_half_db() {
        for text in ["", "-", ".", "abc", "NaN", "inf", "-inf"] {
            assert_eq!(super::parse_track_gain(text), None, "{text}");
        }
        for (text, expected) in [
            ("-1000", -600),
            ("1000", 120),
            ("-6.3 dB", -65),
            ("11.7", 115),
            ("0", 0),
        ] {
            assert_eq!(
                super::parse_track_gain(text),
                Some(TrackGain::from_tenths_db(expected)),
                "{text}"
            );
        }
    }

    #[test]
    fn normalization_ui_steps_and_clamps_each_target_range() {
        assert_eq!(super::TARGET_FIELDS[0].spec.step_value(-703), -700);
        assert_eq!(super::TARGET_FIELDS[0].spec.step_value(-52), -50);
        assert_eq!(super::TARGET_FIELDS[1].spec.step_value(-16), -16);
        assert_eq!(super::TARGET_FIELDS[1].spec.step_value(1), 0);
        assert_eq!(super::TARGET_FIELDS[2].spec.step_value(12), 10);
        assert_eq!(super::TARGET_FIELDS[2].spec.step_value(498), 500);
    }
    #[test]
    fn empty_or_unusable_filename_stem_disables_mix_and_invalidates_request_output() {
        let media = media();
        let mut state = AudioMixDraft::new(&media);

        for stem in ["", "   ", "../escape", "bad\\name"] {
            state.set_output_filename_stem(OsString::from(stem));
            assert!(!state.can_mix(&media), "{stem:?} should not be runnable");
            assert!(state.request(&media).output.as_os_str().is_empty());
            let error = state.validation(&media).as_ref().unwrap_err();
            assert_eq!(
                audio_mix_ready_feedback(error),
                Some("Enter a usable output filename.")
            );
        }
    }
    #[test]
    fn clear_all_disables_primary_action() {
        let media = media();
        let mut state = AudioMixDraft::new(&media);

        state.clear();

        assert_eq!(state.selected_count(), 0);
        assert!(!state.can_mix(&media));
        assert_eq!(
            state
                .validation(&media)
                .as_ref()
                .err()
                .and_then(|error| audio_mix_ready_feedback(error)),
            None
        );
    }
}

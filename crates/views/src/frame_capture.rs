use ::media::frame_capture::frame_index::FrameStep;
#[cfg(windows)]
use ::media::frame_capture::model::FrameCaptureFormat;
use std::time::Duration;
#[cfg(any(windows, test))]
pub(super) fn parse_custom_step(text: &str) -> Option<FrameStep> {
    FrameStep::custom(text.trim().parse().ok()?)
}

pub(super) fn scrubber_maximum(duration: Duration) -> Option<i64> {
    let last_nanosecond = duration.as_nanos().checked_sub(1)?;
    i64::try_from(last_nanosecond / 1_000_000).ok()
}

#[cfg(windows)]
pub(super) fn format_label(format: FrameCaptureFormat) -> &'static str {
    match format {
        FrameCaptureFormat::Png => "PNG",
        FrameCaptureFormat::Jpeg => "JPEG",
    }
}

pub(super) fn format_duration(duration: Duration) -> String {
    let total_milliseconds = duration.as_millis();
    let hours = total_milliseconds / 3_600_000;
    let minutes = total_milliseconds % 3_600_000 / 60_000;
    let seconds = total_milliseconds % 60_000 / 1_000;
    let milliseconds = total_milliseconds % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{milliseconds:03}")
}

#[cfg(windows)]
pub(super) const FORMAT_OPTIONS: [&str; 2] = ["PNG", "JPEG"];

#[cfg(windows)]
pub(super) const FRAME_FORMATS: [::media::frame_capture::model::FrameCaptureFormat; 2] = [
    ::media::frame_capture::model::FrameCaptureFormat::Png,
    ::media::frame_capture::model::FrameCaptureFormat::Jpeg,
];

#[cfg(windows)]
pub(super) fn select_format(
    core: &mut app_core::app::Application,
    session: u64,
    index: usize,
) -> bool {
    if let Some(&format) = FRAME_FORMATS.get(index)
        && let Some(draft) = core.frame_draft_mut(session)
    {
        draft.set_format(format);
        true
    } else {
        false
    }
}

#[cfg(windows)]
pub(super) fn output_snapshot(
    core: &app_core::app::Application,
) -> Option<crate::output::OutputSnapshot> {
    core.frame_context().map(|(media, editor)| {
        use ::media::frame_capture::draft::FrameCaptureReadyError;
        let feedback = editor
            .selection
            .validation(media)
            .err()
            .map(|error| match error {
                FrameCaptureReadyError::Timestamp(error) => error.to_string(),
                FrameCaptureReadyError::Request(error) => error.to_string(),
            });
        (
            editor.session_id,
            usize::from(editor.selection.format() == FRAME_FORMATS[1]),
            editor.selection.output_directory().to_path_buf(),
            editor
                .selection
                .output_filename_stem()
                .to_string_lossy()
                .into_owned(),
            editor.selection.output_filename_stem().to_str().is_some(),
            feedback,
        )
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn custom_frame_step_rejects_invalid_or_unbounded_input() {
        for text in ["", "0", "-1", "1.5", "101", "999999", "abc"] {
            assert!(super::parse_custom_step(text).is_none());
        }
        for (text, expected) in [("1", 1), (" 3 ", 3), ("100", 100)] {
            let step = super::parse_custom_step(text).unwrap();
            assert_eq!(step.count(), expected);
            assert_eq!(step.tenfold().unwrap().count(), expected * 10);
        }
    }

    use super::{format_duration, scrubber_maximum};
    use std::time::Duration;
    #[test]
    fn scrubber_range_uses_the_last_valid_millisecond_before_duration() {
        assert_eq!(scrubber_maximum(Duration::from_secs(10)), Some(9_999));
        assert_eq!(
            scrubber_maximum(Duration::from_nanos(10_000_500_000)),
            Some(10_000)
        );
        assert_eq!(scrubber_maximum(Duration::ZERO), None);
    }

    #[test]
    fn duration_format_preserves_millisecond_precision() {
        assert_eq!(
            format_duration(Duration::from_millis(3_723_004)),
            "01:02:03.004"
        );
    }
}

//! Numeric field policies for application preferences.
use ::ui::number::NumberSpec;

#[cfg(any(windows, test))]
pub(super) const FONT_SIZE_SPEC: NumberSpec = NumberSpec {
    minimum: app_core::settings::MIN_FONT_SIZE as i16,
    maximum: app_core::settings::MAX_FONT_SIZE as i16,
    step: 1,
    unit: "px",
    whole_units: true,
};
#[cfg(any(windows, test))]
pub(super) const UI_ZOOM_SPEC: NumberSpec = NumberSpec {
    minimum: app_core::settings::MIN_UI_ZOOM as i16,
    maximum: app_core::settings::MAX_UI_ZOOM as i16,
    step: app_core::settings::UI_ZOOM_STEP as i16,
    unit: "%",
    whole_units: true,
};
#[cfg(any(windows, test))]
pub(super) const WINDOW_OPACITY_SPEC: NumberSpec = NumberSpec {
    minimum: app_core::settings::MIN_WINDOW_OPACITY as i16,
    maximum: app_core::settings::MAX_WINDOW_OPACITY as i16,
    step: 1,
    unit: "%",
    whole_units: true,
};
#[cfg(any(windows, test))]
pub(super) const CONTRAST_SPEC: NumberSpec = NumberSpec {
    minimum: 0,
    maximum: 100,
    step: 1,
    unit: "%",
    whole_units: true,
};
#[cfg(any(windows, test))]
pub(super) const CORNER_RADIUS_SPEC: NumberSpec = NumberSpec {
    minimum: app_core::settings::MIN_CORNER_RADIUS as i16,
    maximum: app_core::settings::MAX_CORNER_RADIUS as i16,
    step: 1,
    unit: "px",
    whole_units: true,
};
#[cfg(windows)]
pub(super) const WINDOW_WIDTH_SPEC: NumberSpec = NumberSpec {
    minimum: app_core::settings::window::MIN_WIDTH as i16,
    maximum: app_core::settings::window::MAX_DIMENSION as i16,
    step: 1,
    unit: "px",
    whole_units: true,
};
#[cfg(windows)]
pub(super) const WINDOW_HEIGHT_SPEC: NumberSpec = NumberSpec {
    minimum: app_core::settings::window::MIN_HEIGHT as i16,
    ..WINDOW_WIDTH_SPEC
};

#[cfg(test)]
mod tests {
    use super::{
        CONTRAST_SPEC, CORNER_RADIUS_SPEC, FONT_SIZE_SPEC, UI_ZOOM_SPEC, WINDOW_OPACITY_SPEC,
    };

    #[test]
    fn range_hints_use_display_units_not_internal_tenths() {
        assert_eq!(FONT_SIZE_SPEC.range_hint(), "(6–72 px)");
        assert_eq!(UI_ZOOM_SPEC.range_hint(), "(80–150%)");
    }

    #[test]
    fn appearance_percentage_edits_clamp_and_reject_invalid_drafts() {
        for (spec, min, max) in [(WINDOW_OPACITY_SPEC, 60, 95), (CONTRAST_SPEC, 0, 100)] {
            assert_eq!(spec.parse_committed("-1"), Some(min));
            assert_eq!(spec.parse_committed("999%"), Some(max));
            assert_eq!(spec.parse_committed("85%"), Some(85));
            for text in ["", "-", "NaN", "75.5", "invalid"] {
                assert_eq!(spec.parse_committed(text), None);
            }
        }
    }

    #[test]
    fn radius_edits_accept_square_corners_and_clamp_to_supported_bounds() {
        for (text, value) in [
            ("0", 0),
            ("4 px", 4),
            ("12", 12),
            ("-1", 0),
            ("24", 24),
            ("99", 24),
        ] {
            assert_eq!(CORNER_RADIUS_SPEC.parse_committed(text), Some(value));
        }
        assert_eq!(CORNER_RADIUS_SPEC.parse_committed("3.5"), None);
        assert_eq!(CORNER_RADIUS_SPEC.parse("25"), None);
        assert_eq!(CORNER_RADIUS_SPEC.step_value(-1), 0);
        assert_eq!(CORNER_RADIUS_SPEC.step_value(25), 24);
    }

    #[test]
    fn zoom_edits_snap_to_supported_steps_and_clamp() {
        for (text, value) in [
            ("80%", 80),
            ("102", 100),
            ("103", 105),
            ("0", 80),
            ("999", 150),
        ] {
            assert_eq!(UI_ZOOM_SPEC.parse_committed(text), Some(value));
        }
        assert_eq!(UI_ZOOM_SPEC.parse("103"), None);
        assert_eq!(UI_ZOOM_SPEC.parse("125%"), Some(125));
        assert_eq!(UI_ZOOM_SPEC.parse_committed("abc"), None);
    }
    #[test]
    fn font_size_numeric_input_rejects_partial_and_out_of_range_values() {
        for text in ["", "1", "5", "73", "14.5", "20.0", "NaN"] {
            assert_eq!(FONT_SIZE_SPEC.parse(text), None);
        }
        for size in 6..=72 {
            assert_eq!(FONT_SIZE_SPEC.parse(&format!("{size} px")), Some(size));
        }
        assert_eq!(FONT_SIZE_SPEC.step_value(5), 6);
        assert_eq!(FONT_SIZE_SPEC.step_value(73), 72);
    }

    #[test]
    fn completed_font_size_edits_clamp_but_invalid_text_is_rejected() {
        for (text, expected) in [
            ("6", 6),
            ("24 px", 24),
            ("72", 72),
            ("0", 6),
            ("-10", 6),
            ("10000", 72),
        ] {
            assert_eq!(FONT_SIZE_SPEC.parse_committed(text), Some(expected));
        }
        for text in ["", "-", "NaN", "14.5", "1e3"] {
            assert_eq!(FONT_SIZE_SPEC.parse_committed(text), None);
        }
    }
}

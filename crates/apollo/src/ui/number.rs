//! Shared numeric input validation and stepping.
/// Shared numeric field contract for whole-unit and fixed-precision controls.
#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
pub(super) struct NumberSpec {
    pub minimum: i16,
    pub maximum: i16,
    pub step: i16,
    pub unit: &'static str,
    pub whole_units: bool,
}
#[cfg(any(windows, test))]
impl NumberSpec {
    pub fn step_value(self, value: i16) -> i16 {
        stepped_tenths(value, self.step, self.minimum, self.maximum)
    }
    #[cfg(windows)]
    pub fn format(self, value: i16) -> String {
        if self.whole_units {
            value.to_string()
        } else {
            format!("{:.1}", f64::from(value) / 10.)
        }
    }
    /// Compact range text for settings labels, using the same bounds as validation.
    pub fn range_hint(self) -> String {
        let bound = |value: i16| {
            let text = if self.whole_units {
                value.to_string()
            } else if value % 10 == 0 {
                (value / 10).to_string()
            } else {
                format!("{:.1}", f64::from(value) / 10.)
            };
            text.replace('-', "−")
        };
        let gap = if self.unit == "%" { "" } else { " " };
        format!(
            "({}–{}{}{})",
            bound(self.minimum),
            bound(self.maximum),
            gap,
            self.unit
        )
    }

    /// Clamp a complete whole-unit edit at commit, not while the user types.
    pub fn parse_committed(self, text: &str) -> Option<i16> {
        if !self.whole_units {
            return self.parse(text);
        }
        let text = text.trim();
        let text = text.strip_suffix(self.unit).unwrap_or(text).trim();
        let value = text.parse::<i64>().ok()?;
        Some(self.step_value(value.clamp(i64::from(self.minimum), i64::from(self.maximum)) as i16))
    }
    pub fn parse(self, text: &str) -> Option<i16> {
        let text = text.trim();
        let text = text.strip_suffix(self.unit).unwrap_or(text).trim();
        if self.whole_units {
            let value = text.parse::<i16>().ok()?;
            return ((self.minimum..=self.maximum).contains(&value)
                && self.step_value(value) == value)
                .then_some(value);
        }
        let value = text.parse::<f64>().ok()?;
        if !value.is_finite() {
            return None;
        }
        Some(
            self.step_value(
                (value * 10.)
                    .clamp(f64::from(self.minimum), f64::from(self.maximum))
                    .round() as i16,
            ),
        )
    }
}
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
pub(super) fn stepped_tenths(value: i16, step: i16, minimum: i16, maximum: i16) -> i16 {
    ((f64::from(value) / f64::from(step)).round() as i16 * step).clamp(minimum, maximum)
}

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

#[cfg(test)]
mod tests {
    use super::{
        CONTRAST_SPEC, CORNER_RADIUS_SPEC, FONT_SIZE_SPEC, UI_ZOOM_SPEC, WINDOW_OPACITY_SPEC,
    };

    #[test]
    fn range_hints_use_display_units_not_internal_tenths() {
        assert_eq!(FONT_SIZE_SPEC.range_hint(), "(6–72 px)");
        assert_eq!(UI_ZOOM_SPEC.range_hint(), "(80–150%)");
        assert_eq!(crate::ui::audio_mix::GAIN_SPEC.range_hint(), "(−60–12 dB)");
        let fractional = super::NumberSpec {
            minimum: -15,
            maximum: 5,
            step: 1,
            unit: "dB",
            whole_units: false,
        };
        assert_eq!(fractional.range_hint(), "(−1.5–0.5 dB)");
    }

    #[test]
    fn dimension_steps_preserve_positive_even_bounds_without_overflow() {
        use super::step_even_dimension;
        assert_eq!(step_even_dimension(3840, true), Some(3842));
        assert_eq!(step_even_dimension(3840, false), Some(3838));
        assert_eq!(step_even_dimension(2, false), None);
        assert_eq!(step_even_dimension(u32::MAX - 1, true), None);
        assert_eq!(step_even_dimension(3841, true), None);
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

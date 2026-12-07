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
    minimum: crate::settings::MIN_FONT_SIZE as i16,
    maximum: crate::settings::MAX_FONT_SIZE as i16,
    step: 1,
    unit: "px",
    whole_units: true,
};
pub(super) fn stepped_tenths(value: i16, step: i16, minimum: i16, maximum: i16) -> i16 {
    ((f64::from(value) / f64::from(step)).round() as i16 * step).clamp(minimum, maximum)
}

#[cfg(test)]
mod tests {
    use super::FONT_SIZE_SPEC;
    #[test]
    fn font_size_numeric_input_rejects_partial_and_out_of_range_values() {
        for text in ["", "1", "11", "21", "14.5", "20.0", "NaN"] {
            assert_eq!(FONT_SIZE_SPEC.parse(text), None);
        }
        for size in 12..=20 {
            assert_eq!(FONT_SIZE_SPEC.parse(&format!("{size} px")), Some(size));
        }
        assert_eq!(FONT_SIZE_SPEC.step_value(11), 12);
        assert_eq!(FONT_SIZE_SPEC.step_value(21), 20);
    }
}

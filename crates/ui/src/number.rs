//! Shared numeric input validation and stepping.
/// Shared numeric field contract for whole-unit and fixed-precision controls.
#[derive(Clone, Copy)]
pub struct NumberSpec {
    pub minimum: i16,
    pub maximum: i16,
    pub step: i16,
    pub unit: &'static str,
    pub whole_units: bool,
}
impl NumberSpec {
    pub fn step_value(self, value: i16) -> i16 {
        stepped_tenths(value, self.step, self.minimum, self.maximum)
    }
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
fn stepped_tenths(value: i16, step: i16, minimum: i16, maximum: i16) -> i16 {
    ((f64::from(value) / f64::from(step)).round() as i16 * step).clamp(minimum, maximum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_fields_format_range_and_parse_with_clamping() {
        let spec = NumberSpec {
            minimum: -15,
            maximum: 5,
            step: 1,
            unit: "dB",
            whole_units: false,
        };
        assert_eq!(spec.range_hint(), "(−1.5–0.5 dB)");
        assert_eq!(spec.parse_committed("-1.3 dB"), Some(-13));
        assert_eq!(spec.parse_committed("-5"), Some(-15));
        assert_eq!(spec.parse_committed("NaN"), None);
    }
}

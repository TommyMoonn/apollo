//! Window preferences and display-relative restoration policy (logical pixels).
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WindowSizePreset {
    Compact,
    #[default]
    Standard,
    Large,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WindowPreferences {
    #[serde(deserialize_with = "super::deserialize_default")]
    pub(crate) remember_geometry: bool,
    #[serde(deserialize_with = "super::deserialize_default")]
    pub(crate) size: WindowSizePreset,
    #[serde(deserialize_with = "width")]
    pub(crate) custom_width: u16,
    #[serde(deserialize_with = "height")]
    pub(crate) custom_height: u16,
    #[serde(deserialize_with = "super::deserialize_default")]
    pub(crate) always_on_top: bool,
}

pub(crate) const MIN_WIDTH: u16 = 400;
pub(crate) const MIN_HEIGHT: u16 = 260;
pub(crate) const MAX_DIMENSION: u16 = 8192;
const DEFAULT_WIDTH: u16 = 1024;
const DEFAULT_HEIGHT: u16 = 640;

fn dimension<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
    minimum: u16,
    default: u16,
) -> Result<u16, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|n| (minimum..=MAX_DIMENSION).contains(n))
        .unwrap_or(default))
}
fn width<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    dimension(d, MIN_WIDTH, DEFAULT_WIDTH)
}
fn height<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    dimension(d, MIN_HEIGHT, DEFAULT_HEIGHT)
}

impl Default for WindowPreferences {
    fn default() -> Self {
        Self {
            remember_geometry: false,
            size: WindowSizePreset::Standard,
            custom_width: DEFAULT_WIDTH,
            custom_height: DEFAULT_HEIGHT,
            always_on_top: false,
        }
    }
}

#[cfg(any(windows, test))]
impl WindowPreferences {
    /// Workspace size excludes the existing fixed-height caption.
    pub(crate) fn dimensions(self) -> (u16, u16) {
        match self.size {
            WindowSizePreset::Compact => (800, 540),
            WindowSizePreset::Standard => (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            WindowSizePreset::Large => (1280, 800),
            WindowSizePreset::Custom => (self.custom_width, self.custom_height),
        }
    }
}

/// Normal client bounds relative to a display's work area, not global desktop pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RememberedWindow {
    pub(crate) display: String,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u16,
    pub(crate) height: u16,
}

#[cfg(any(windows, test))]
impl RememberedWindow {
    pub(super) fn valid(&self) -> bool {
        !self.display.is_empty()
            && self.display.len() <= 64
            && (MIN_WIDTH..=MAX_DIMENSION).contains(&self.width)
            && (MIN_HEIGHT..=MAX_DIMENSION).contains(&self.height)
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placement {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

/// Fit the entire drawable area into the current work area with room for native
/// resize borders. Missing displays use the configured default, centered.
#[cfg(any(windows, test))]
pub(crate) fn placement(
    preferences: WindowPreferences,
    remembered: Option<&RememberedWindow>,
    display: &str,
    work_width: f32,
    work_height: f32,
    caption: f32,
) -> Placement {
    let saved =
        remembered.filter(|g| preferences.remember_geometry && g.valid() && g.display == display);
    let (width, height) = saved.map_or_else(|| preferences.dimensions(), |g| (g.width, g.height));
    // A normal Win32 frame extends a few logical pixels outside the client rect.
    let margin_x = 16_f32.min(work_width / 4.);
    let margin_y = 16_f32.min(work_height / 4.);
    let width = f32::from(width).min(work_width - 2. * margin_x);
    let height = (f32::from(height) + caption).min(work_height - 2. * margin_y);
    let x = saved
        .map_or((work_width - width) / 2., |g| g.x as f32)
        .clamp(margin_x, (work_width - width - margin_x).max(margin_x));
    let y = saved
        .map_or((work_height - height) / 2., |g| g.y as f32)
        .clamp(margin_y, (work_height - height - margin_y).max(margin_y));
    Placement {
        x,
        y,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_custom_geometry_preserve_workspace_dimensions() {
        let default = WindowPreferences::default();
        assert_eq!(default.dimensions(), (1024, 640));
        assert_eq!((default.custom_width, default.custom_height), (1024, 640));
        let custom: WindowPreferences =
            serde_json::from_str(r#"{"size":"custom","custom_width":400,"custom_height":260}"#)
                .unwrap();
        assert_eq!(custom.dimensions(), (400, 260));
        assert_eq!(
            placement(custom, None, "primary", 1920., 1080., 32.),
            Placement {
                x: 760.,
                y: 394.,
                width: 400.,
                height: 292.
            }
        );
        let invalid: WindowPreferences =
            serde_json::from_str(r#"{"size":"custom","custom_width":399,"custom_height":259}"#)
                .unwrap();
        assert_eq!(invalid.dimensions(), (1024, 640));
    }

    fn saved() -> RememberedWindow {
        RememberedWindow {
            display: "secondary".into(),
            x: 900,
            y: -200,
            width: 1200,
            height: 800,
        }
    }

    #[test]
    fn restores_on_same_display_and_clamps_to_changed_work_area() {
        let prefs = WindowPreferences {
            remember_geometry: true,
            ..Default::default()
        };
        let original = placement(prefs, Some(&saved()), "secondary", 2560., 1440., 32.);
        assert_eq!(
            original,
            Placement {
                x: 900.,
                y: 16.,
                width: 1200.,
                height: 832.
            }
        );
        let smaller = placement(prefs, Some(&saved()), "secondary", 800., 600., 32.);
        assert_eq!(
            smaller,
            Placement {
                x: 16.,
                y: 16.,
                width: 768.,
                height: 568.
            }
        );
    }

    #[test]
    fn missing_display_or_disabled_persistence_uses_configured_default() {
        let mut prefs = WindowPreferences {
            remember_geometry: true,
            size: WindowSizePreset::Custom,
            custom_width: 900,
            custom_height: 600,
            ..Default::default()
        };
        let fallback = placement(prefs, Some(&saved()), "primary", 1920., 1080., 32.);
        assert_eq!(
            fallback,
            Placement {
                x: 510.,
                y: 224.,
                width: 900.,
                height: 632.
            }
        );
        prefs.remember_geometry = false;
        assert_eq!(
            placement(prefs, Some(&saved()), "secondary", 1920., 1080., 32.),
            fallback
        );
    }
}

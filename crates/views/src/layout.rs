//! Shared preview geometry for the native surface.
#[cfg(windows)]
pub const DIAGNOSTIC_MAX_HEIGHT: f32 = 80.0;

/// Live Frame Capture previews stay subordinate to the operation form at every window size.
pub const LIVE_PREVIEW_MAX_WIDTH: f32 = 720.0;
pub const LIVE_PREVIEW_MAX_HEIGHT: f32 = 360.0;

/// Stable width for the editable current position beside right-aligned source duration.
#[cfg(windows)]
pub const FRAME_POSITION_EDITOR_WIDTH: f32 = 150.0;

/// Preview metadata and transport groups remain legible for small or portrait sources.
#[cfg(windows)]
pub const FRAME_PREVIEW_MIN_STAGE_SIZE: [f32; 2] = [280., 120.];
#[cfg(windows)]
pub const FRAME_TRANSPORT_MAX_WIDTH: f32 = 960.;
#[cfg(windows)]
pub const FRAME_TRANSPORT_INLINE_MIN_WIDTH: f32 = 760.;
/// Fit a preview inside the operation column while preserving its source aspect ratio.
///
/// Preview images are never enlarged beyond their decoded dimensions. The explicit caps keep
/// landscape, portrait, and ultrawide sources from dominating the source-first operation surface.
pub fn live_preview_size(available_width: f32, image_size: [usize; 2]) -> [f32; 2] {
    let available_width = safe_dimension(available_width).min(LIVE_PREVIEW_MAX_WIDTH);
    let image_width = image_size[0] as f32;
    let image_height = image_size[1] as f32;
    if available_width <= 0.0
        || !image_width.is_finite()
        || !image_height.is_finite()
        || image_width <= 0.0
        || image_height <= 0.0
    {
        return [0.0, 0.0];
    }

    let scale = (available_width / image_width)
        .min(LIVE_PREVIEW_MAX_HEIGHT / image_height)
        .min(1.0);
    [image_width * scale, image_height * scale]
}

fn safe_dimension(value: f32) -> f32 {
    if value.is_nan() || value <= 0.0 {
        0.0
    } else if value.is_infinite() {
        f32::MAX
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_preview_preserves_aspect_and_respects_narrow_and_wide_bounds() {
        let narrow = live_preview_size(344.0, [1920, 1080]);
        assert_eq!(narrow, [344.0, 193.5]);

        let wide = live_preview_size(1200.0, [1920, 1080]);
        assert_eq!(wide, [640.0, 360.0]);
        assert!(wide[0] <= LIVE_PREVIEW_MAX_WIDTH);
        assert!(wide[1] <= LIVE_PREVIEW_MAX_HEIGHT);
        assert!((wide[0] / wide[1] - 16.0 / 9.0).abs() < 0.001);
    }

    #[test]
    fn live_preview_bounds_portrait_and_ultrawide_sources_without_upscaling() {
        assert_eq!(live_preview_size(674.0, [1080, 1920]), [202.5, 360.0]);

        let ultrawide = live_preview_size(674.0, [3440, 1440]);
        assert_eq!(ultrawide[0], 674.0);
        assert!((ultrawide[0] / ultrawide[1] - 3440.0 / 1440.0).abs() < 0.001);

        assert_eq!(live_preview_size(674.0, [320, 180]), [320.0, 180.0]);
        assert_eq!(live_preview_size(f32::NAN, [320, 180]), [0.0, 0.0]);
        assert_eq!(live_preview_size(674.0, [0, 180]), [0.0, 0.0]);
    }
}

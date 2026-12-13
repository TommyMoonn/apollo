//! Presentation of accepted preview pixels; extraction and caching remain in the core.
use ::media::frame_capture::preview::{FramePreview, PreviewImage, PreviewState};

pub(super) fn loading(preview: &FramePreview<PreviewImage>) -> bool {
    preview.retained_image().is_none()
        && matches!(
            preview.state(),
            PreviewState::Loading { .. } | PreviewState::Debouncing { .. }
        )
}

// The timestamp badge already identifies retained pixels. Only terminal errors
// need additional feedback; loading is handled by the single overlay.
fn preview_error(preview: &FramePreview<PreviewImage>) -> Option<&'static str> {
    matches!(preview.state(), PreviewState::Failed { .. })
        .then_some("Preview unavailable; seek to retry")
}

// GPUI's static decoder uses straight-alpha BGRA, preserving row order.
fn bgra_pixels(image: &PreviewImage) -> image::RgbaImage {
    let [width, height] = image.size();
    let pixels = image.bgra().to_vec();
    image::RgbaImage::from_raw(width as u32, height as u32, pixels)
        .expect("PreviewImage validates dimensions and pixel length")
}

#[cfg(windows)]
pub(super) mod view {
    use super::*;
    use ::media::frame_capture::model::FramePosition;
    use ::ui::{
        components,
        design::{METRICS as M, Palette, TextRole, radius_px, ui_px},
    };
    use gpui::{RenderImage, Window, div, img, prelude::*, rgba};
    use std::{collections::VecDeque, sync::Arc};

    pub(crate) struct PreviewOverlay<'a> {
        pub dimensions: Option<(u32, u32)>,
        pub busy: Option<&'a str>,
        pub empty_message: Option<&'a str>,
    }

    // Keep recently used atlas entries warm for back-and-forth stepping. Only
    // accepted images enter this cache, and all entries belong to one editor.
    const RENDER_HISTORY: usize = 8;
    type Presentation = (u64, PreviewImage, Arc<RenderImage>);

    #[derive(Default)]
    pub(crate) struct PreviewSurface {
        images: VecDeque<Presentation>,
    }

    impl PreviewSurface {
        pub(crate) fn sync(&mut self, accepted: Option<(u64, &PreviewImage)>, window: &mut Window) {
            for retired in self.replace(accepted) {
                let _ = window.drop_image(retired);
            }
        }

        fn replace(&mut self, accepted: Option<(u64, &PreviewImage)>) -> Vec<Arc<RenderImage>> {
            let mut retired = Vec::new();
            let Some((session, pixels)) = accepted else {
                retired.extend(self.images.drain(..).map(|(_, _, handle)| handle));
                return retired;
            };
            if self
                .images
                .back()
                .is_some_and(|(owner, _, _)| *owner != session)
            {
                retired.extend(self.images.drain(..).map(|(_, _, handle)| handle));
            }
            if let Some(index) = self
                .images
                .iter()
                .position(|(_, previous, _)| previous.shares_pixels(pixels))
            {
                if index + 1 != self.images.len() {
                    let existing = self.images.remove(index).expect("located render image");
                    self.images.push_back(existing);
                }
                return retired;
            }
            let handle = Arc::new(RenderImage::new([image::Frame::new(bgra_pixels(pixels))]));
            self.images.push_back((session, pixels.clone(), handle));
            if self.images.len() > RENDER_HISTORY
                && let Some((_, _, handle)) = self.images.pop_front()
            {
                retired.push(handle);
            }
            retired
        }

        pub(crate) fn clear(&mut self, window: &mut Window) {
            self.sync(None, window);
        }

        pub(crate) fn render(
            &self,
            preview: &FramePreview<PreviewImage>,
            selected: Option<FramePosition>,
            bounds: [f32; 2],
            overlay: PreviewOverlay<'_>,
            palette: Palette,
        ) -> gpui::Div {
            let mut region = div()
                .relative()
                .w(ui_px(bounds[0]))
                .h(ui_px(bounds[1]))
                .flex_shrink_0()
                .border(ui_px(M.rule))
                .border_color(rgba(palette.separator()))
                .rounded(radius_px())
                .overflow_hidden()
                .bg(rgba(palette.background))
                .flex()
                .items_center()
                .justify_center();
            if let Some((_, _, image)) = self.images.back() {
                region = region.child(
                    img(image.clone())
                        .w_full()
                        .h_full()
                        .rounded((radius_px() - ui_px(M.rule)).max(ui_px(0.)))
                        .object_fit(gpui::ObjectFit::Contain),
                );
                if let Some((position, _)) = preview.retained_image() {
                    region = region.child(
                        TextRole::Secondary
                            .apply(div())
                            .absolute()
                            .bottom(ui_px(M.compact))
                            .left(ui_px(M.compact))
                            .bg(rgba(palette.background))
                            .rounded(radius_px())
                            .p(ui_px(M.tight))
                            .text_color(rgba(palette.foreground))
                            .child(position.to_string()),
                    );
                }
                if let Some((width, height)) = overlay.dimensions {
                    region = region.child(
                        TextRole::Secondary
                            .apply(div())
                            .absolute()
                            .bottom(ui_px(M.compact))
                            .right(ui_px(M.compact))
                            .bg(rgba(palette.background))
                            .rounded(radius_px())
                            .p(ui_px(M.tight))
                            .text_color(rgba(palette.secondary()))
                            .child(format!("{width}×{height}")),
                    );
                }
            } else if overlay.busy.is_none() {
                let message = overlay
                    .empty_message
                    .or_else(|| preview_error(preview))
                    .unwrap_or(if selected.is_none() {
                        "Enter a valid timestamp"
                    } else {
                        "No preview"
                    });
                region = region.child(components::inline_message(message, palette).text_center());
            }
            let status = overlay
                .busy
                .or_else(|| self.images.back().and(preview_error(preview)));
            if let Some(message) = status {
                let feedback = if overlay.busy.is_some() {
                    components::spinner("frame-work", message, palette).into_any_element()
                } else {
                    components::inline_message(message, palette).into_any_element()
                };
                region = region.child(
                    div()
                        .id("frame-work-status")
                        .absolute()
                        .top(ui_px(M.compact))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .bg(rgba(palette.background))
                                .rounded(radius_px())
                                .p(ui_px(M.tight))
                                .child(feedback),
                        ),
                );
            }
            div()
                .flex()
                .flex_col()
                .items_center()
                .w_full()
                .child(region)
        }
    }

    #[cfg(test)]
    #[test]
    fn frame_capture_render_handles_are_reused_and_retired_by_editor() {
        let mut surface = PreviewSurface::default();
        let first = PreviewImage::from_rgba([1, 1], vec![255, 0, 0, 255]).unwrap();
        let second = PreviewImage::from_rgba([1, 1], vec![0, 0, 255, 255]).unwrap();
        assert!(surface.replace(Some((1, &first))).is_empty());
        let first_handle = surface.images.back().unwrap().2.clone();
        assert!(surface.replace(Some((1, &second))).is_empty());
        assert!(surface.replace(Some((1, &first))).is_empty());
        assert!(Arc::ptr_eq(
            &first_handle,
            &surface.images.back().unwrap().2
        ));
        for value in 0..RENDER_HISTORY {
            let pixels = PreviewImage::from_rgba([1, 1], vec![value as u8, 0, 0, 255]).unwrap();
            surface.replace(Some((1, &pixels)));
        }
        assert_eq!(surface.images.len(), RENDER_HISTORY);
        assert!(
            !surface
                .images
                .iter()
                .any(|(_, _, handle)| Arc::ptr_eq(handle, &first_handle))
        );
        assert_eq!(surface.replace(Some((2, &second))).len(), RENDER_HISTORY);
        assert_eq!(surface.replace(None).len(), 1);
        assert!(surface.images.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::media::frame_capture::model::FrameTimestamp;
    use ::media::media::{intake::SourceIdentity, probe::parse_ffprobe_json};
    use std::time::Instant;

    #[test]
    fn frame_capture_preview_conversion_preserves_alpha_and_pixel_order() {
        let rgba = vec![255, 0, 0, 128, 0, 255, 0, 255, 0, 0, 255, 64, 1, 2, 3, 0];
        let image = PreviewImage::from_rgba([2, 2], rgba).unwrap();
        let converted = bgra_pixels(&image);
        assert_eq!(converted.dimensions(), (2, 2));
        assert_eq!(
            converted.as_raw(),
            &[0, 0, 255, 128, 0, 255, 0, 255, 255, 0, 0, 64, 3, 2, 1, 0]
        );
    }

    #[test]
    fn frame_capture_retained_preview_is_attributed_through_failure_and_recovery() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/ffprobe/complete_inventory.json");
        let source = SourceIdentity::read(&path).unwrap();
        let media = parse_ffprobe_json(
            &path,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/ffprobe/complete_inventory.json"
            )),
        )
        .unwrap();
        let now = Instant::now();
        let first = FrameTimestamp::ZERO.into();
        let second = FrameTimestamp::from_milliseconds(100).into();
        let mut preview = FramePreview::default();
        preview
            .schedule_position_immediately(&source, &media, first, now)
            .unwrap();
        let request = preview.take_due_request(now).unwrap();
        assert!(loading(&preview));
        let image = PreviewImage::from_rgba([1, 1], vec![255, 0, 0, 255]).unwrap();
        assert!(preview.settle(request.clone(), Ok(image.clone())));
        assert_eq!(preview_error(&preview), None);
        preview
            .schedule_position_immediately(&source, &media, second, now)
            .unwrap();
        let next = preview.take_due_request(now).unwrap();
        assert!(!loading(&preview));
        assert_eq!(preview_error(&preview), None);
        assert_eq!(preview.retained_image().unwrap().0, first);
        assert!(!preview.settle(request, Ok(image.clone())));
        assert!(preview.settle(
            next,
            Err(::media::frame_capture::preview::PreviewExtractionError::Cancelled)
        ));
        assert!(!loading(&preview));
        assert!(preview_error(&preview).is_some());
        assert_eq!(preview.retained_image().unwrap().0, first);
        preview.invalidate();
        assert_eq!(preview_error(&preview), None);
        preview
            .schedule_position_immediately(&source, &media, first, now)
            .unwrap();
        assert!(preview.take_due_request(now).is_none());
        assert!(preview.retained_image().unwrap().1.shares_pixels(&image));
        assert_eq!(preview_error(&preview), None);
    }
}

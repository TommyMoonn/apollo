//! Presentation of accepted preview pixels; extraction and caching remain in the core.
use crate::frame_capture::{
    model::FramePosition,
    preview::{FramePreview, PreviewImage, PreviewState},
};

pub(super) fn loading(preview: &FramePreview<PreviewImage>) -> bool {
    matches!(
        preview.state(),
        PreviewState::Debouncing { .. } | PreviewState::Loading { .. }
    )
}

fn caption(preview: &FramePreview<PreviewImage>, selected: Option<FramePosition>) -> String {
    let failed = matches!(preview.state(), PreviewState::Failed { .. });
    match preview.retained_image() {
        Some((position, _)) => {
            let timestamp = if selected.is_some_and(|selected| {
                selected != position && selected.display_timestamp() == position.display_timestamp()
            }) {
                position.ffmpeg_timestamp()
            } else {
                position.to_string()
            };
            if failed {
                format!("Showing {timestamp} · Preview unavailable; seek to retry")
            } else if selected != Some(position) {
                format!("Showing {timestamp} · Previous preview")
            } else {
                format!("Preview at {timestamp}")
            }
        }
        None if failed => "Preview unavailable · Seek to try again".to_owned(),
        None if !loading(preview) && selected.is_none() => "Enter a valid timestamp".to_owned(),
        None => String::new(),
    }
}

// GPUI's static decoder uses straight-alpha BGRA, preserving row order.
fn bgra_pixels(image: &PreviewImage) -> image::RgbaImage {
    let [width, height] = image.size();
    let mut pixels = image.rgba().to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image::RgbaImage::from_raw(width as u32, height as u32, pixels)
        .expect("PreviewImage validates dimensions and pixel length")
}

#[cfg(windows)]
pub(super) mod view {
    use super::*;
    use crate::ui::{
        components,
        design::{METRICS as M, Palette, TextRole},
    };
    use gpui::{RenderImage, Window, div, img, prelude::*, px, rgba};
    use std::sync::Arc;

    pub(crate) struct PreviewOverlay<'a> {
        pub dimensions: Option<(u32, u32)>,
        pub busy: Option<&'a str>,
    }

    /// One presentation resource, never a second preview cache.
    #[derive(Default)]
    pub(crate) struct PreviewSurface {
        image: Option<(u64, PreviewImage, Arc<RenderImage>)>,
    }

    impl PreviewSurface {
        pub(crate) fn sync(&mut self, accepted: Option<(u64, &PreviewImage)>, window: &mut Window) {
            if let Some(retired) = self.replace(accepted) {
                let _ = window.drop_image(retired);
            }
        }

        fn replace(&mut self, accepted: Option<(u64, &PreviewImage)>) -> Option<Arc<RenderImage>> {
            if let Some((session, pixels)) = accepted
                && self.image.as_ref().is_some_and(|(owner, previous, _)| {
                    *owner == session && previous.shares_pixels(pixels)
                })
            {
                return None;
            }
            let next = accepted.map(|(session, pixels)| {
                let handle = Arc::new(RenderImage::new([image::Frame::new(bgra_pixels(pixels))]));
                (session, pixels.clone(), handle)
            });
            std::mem::replace(&mut self.image, next).map(|(_, _, image)| image)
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
            animate: bool,
        ) -> gpui::Div {
            let [minimum_width, minimum_height] = crate::ui::layout::FRAME_PREVIEW_MIN_STAGE_SIZE;
            let mut region = div()
                .relative()
                .w(px(bounds[0].max(minimum_width)))
                .h(px(bounds[1].max(minimum_height)))
                .flex_shrink_0()
                .border(px(M.rule))
                .border_color(rgba(palette.separator()))
                .rounded(px(M.radius))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center();
            if let Some((_, _, image)) = &self.image {
                region = region.child(
                    img(image.clone())
                        .w(px(bounds[0]))
                        .h(px(bounds[1]))
                        .object_fit(gpui::ObjectFit::Contain),
                );
                if let Some((position, _)) = preview.retained_image() {
                    region = region.child(
                        TextRole::Secondary
                            .apply(div())
                            .absolute()
                            .bottom(px(M.compact))
                            .left(px(M.compact))
                            .bg(rgba(palette.background))
                            .rounded(px(M.radius))
                            .p(px(M.tight))
                            .text_color(rgba(palette.foreground))
                            .child(position.to_string()),
                    );
                }
                if let Some((width, height)) = overlay.dimensions {
                    region = region.child(
                        TextRole::Secondary
                            .apply(div())
                            .absolute()
                            .bottom(px(M.compact))
                            .right(px(M.compact))
                            .bg(rgba(palette.background))
                            .rounded(px(M.radius))
                            .p(px(M.tight))
                            .text_color(rgba(palette.foreground))
                            .child(format!("{width}×{height}")),
                    );
                }
            } else if overlay.busy.is_none() {
                let message = caption(preview, selected);
                region = region.child(
                    components::inline_message(
                        if message.is_empty() {
                            "No preview".to_owned()
                        } else {
                            message
                        },
                        palette,
                    )
                    .text_center(),
                );
            }
            if let Some(message) = overlay.busy {
                region = region.child(
                    div()
                        .id("frame-work-status")
                        .absolute()
                        .top(px(M.compact))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .bg(rgba(palette.background))
                                .rounded(px(M.radius))
                                .p(px(M.tight))
                                .child(components::spinner(
                                    "frame-work",
                                    message,
                                    palette,
                                    animate,
                                )),
                        ),
                );
            }
            // Reserve the caption even during initial loading to keep controls stable.
            div()
                .flex()
                .flex_col()
                .items_center()
                .w_full()
                .gap(px(M.tight))
                .child(region)
                .child(
                    TextRole::Secondary
                        .apply(div())
                        .w_full()
                        .h(px(TextRole::Secondary.resolve().line_height))
                        .text_color(rgba(palette.secondary()))
                        .text_center()
                        .truncate()
                        .child(
                            if self.image.is_some()
                                && (matches!(preview.state(), PreviewState::Failed { .. })
                                    || preview
                                        .retained_image()
                                        .is_some_and(|(position, _)| selected != Some(position)))
                            {
                                caption(preview, selected)
                            } else {
                                String::new()
                            },
                        ),
                )
        }
    }

    #[cfg(test)]
    #[test]
    fn frame_capture_render_handle_is_reused_and_retired_by_editor() {
        let mut surface = PreviewSurface::default();
        let first = PreviewImage::from_rgba([1, 1], vec![255, 0, 0, 255]).unwrap();
        let second = PreviewImage::from_rgba([1, 1], vec![0, 0, 255, 255]).unwrap();
        assert!(surface.replace(Some((1, &first))).is_none());
        let handle = surface.image.as_ref().unwrap().2.clone();
        assert!(surface.replace(Some((1, &first.clone()))).is_none());
        assert!(Arc::ptr_eq(&handle, &surface.image.as_ref().unwrap().2));
        assert!(Arc::ptr_eq(
            &handle,
            &surface.replace(Some((1, &second))).unwrap()
        ));
        let second_handle = surface.image.as_ref().unwrap().2.clone();
        assert!(Arc::ptr_eq(
            &second_handle,
            &surface.replace(Some((2, &second))).unwrap()
        ));
        let replacement = surface.image.as_ref().unwrap().2.clone();
        assert!(Arc::ptr_eq(&replacement, &surface.replace(None).unwrap()));
        assert!(surface.image.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_capture::model::FrameTimestamp;
    use crate::media::{intake::SourceIdentity, probe::parse_ffprobe_json};
    use std::time::Instant;

    #[test]
    fn frame_capture_preview_conversion_preserves_alpha_and_pixel_order() {
        let rgba = vec![255, 0, 0, 128, 0, 255, 0, 255, 0, 0, 255, 64, 1, 2, 3, 0];
        let image = PreviewImage::from_rgba([2, 2], rgba.clone()).unwrap();
        let converted = bgra_pixels(&image);
        assert_eq!(converted.dimensions(), (2, 2));
        assert_eq!(
            converted.as_raw(),
            &[0, 0, 255, 128, 0, 255, 0, 255, 255, 0, 0, 64, 3, 2, 1, 0]
        );
        assert_eq!(image.rgba(), rgba);
    }

    #[test]
    fn frame_capture_retained_preview_is_attributed_through_failure_and_recovery() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/ffprobe/complete_inventory.json");
        let source = SourceIdentity::read(&path).unwrap();
        let media = parse_ffprobe_json(
            &path,
            include_bytes!("../../tests/fixtures/ffprobe/complete_inventory.json"),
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
        assert_eq!(caption(&preview, Some(first)), "Preview at 00:00:00.000");
        preview
            .schedule_position_immediately(&source, &media, second, now)
            .unwrap();
        let next = preview.take_due_request(now).unwrap();
        assert!(loading(&preview));
        assert!(caption(&preview, Some(second)).contains("Previous preview"));
        assert!(!preview.settle(request, Ok(image.clone())));
        assert!(preview.settle(
            next,
            Err(crate::frame_capture::preview::PreviewExtractionError::Cancelled)
        ));
        assert!(!loading(&preview));
        assert!(caption(&preview, Some(second)).contains("Showing 00:00:00.000"));
        preview.invalidate();
        assert!(caption(&preview, None).contains("Previous preview"));
        preview
            .schedule_position_immediately(&source, &media, first, now)
            .unwrap();
        assert!(preview.take_due_request(now).is_none());
        assert!(preview.retained_image().unwrap().1.shares_pixels(&image));
        assert_eq!(caption(&preview, Some(first)), "Preview at 00:00:00.000");
    }
}

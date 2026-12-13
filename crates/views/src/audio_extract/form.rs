//! Native Audio Extract track selection for source editors.
use super::ApolloRoot;
use crate::audio_extract::AudioExtractPresentation;
use ::ui::{
    components,
    design::{Palette, ui_px},
};
use gpui::{Context, Div, div, prelude::*, rgba};

impl ApolloRoot {
    fn extract_tracks(&mut self, palette: Palette, cx: &mut Context<Self>) -> gpui::Div {
        let Some((session, media, draft)) = self.core.audio_extract_context() else {
            return div();
        };
        let enabled = self.operation_editing_enabled() && !self.output_composing(session, cx);
        let selected = draft.selected_stream_index();
        let Some(media) = media else {
            return div()
                .flex()
                .flex_col()
                .gap(ui_px(::ui::design::density_metrics().row_gap))
                .child(components::section_header("Audio track", []))
                .child(components::inline_message(
                    "Audio tracks pending inspection.",
                    palette,
                ));
        };
        let presentation = AudioExtractPresentation::new(media);
        div()
            .flex()
            .flex_col()
            .gap(ui_px(::ui::design::density_metrics().row_gap))
            .w_full()
            .min_w_0()
            .child(components::section_header("Audio track", []))
            .children(presentation.tracks.into_iter().map(|track| {
                let id = track.stream_index;
                let checked = selected == Some(id);
                components::track_choice(
                    ("extract-track", id as usize),
                    components::TrackChoice::Single,
                    track.title,
                    track.metadata,
                    checked,
                    palette,
                    if enabled {
                        Some(Box::new(cx.listener(move |root, _, _, cx| {
                            if !root.can_navigate() || root.output_composing(session, cx) {
                                return;
                            }
                            if let Some((Some(media), draft)) =
                                root.core.audio_extract_draft_mut(session)
                                && draft.select_stream(media, id)
                            {
                                cx.notify();
                            }
                        })))
                    } else {
                        None
                    },
                )
                .w_full()
                .when(checked, |row| row.bg(rgba(palette.hover())))
                .when(enabled, |row| {
                    row.hover(move |style| style.bg(rgba(palette.hover())))
                })
            }))
    }

    pub(super) fn extract_sections(
        &mut self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> [Div; 2] {
        [
            self.extract_tracks(palette, cx),
            components::separator(palette),
        ]
    }
}

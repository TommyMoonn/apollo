//! Native Audio Extract track selection for source and shared defaults.
use super::{ApolloRoot, settings_view::preference_row};
use crate::audio_extract::{AudioExtractPresentation, EXTRACT_TRACK_POLICIES};
use ::ui::{
    components,
    design::{Palette, ui_px},
};
use gpui::{Context, Div, Window, div, prelude::*, rgba};

impl ApolloRoot {
    fn extract_tracks(&mut self, palette: Palette, cx: &mut Context<Self>) -> gpui::Div {
        let Some((session, media, draft)) = self.core.audio_extract_context() else {
            return div();
        };
        let enabled = self.operation_editing_enabled() && !self.output_composing(session, cx);
        let selected = draft.selected_stream_index();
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
                            if let Some((media, draft)) = root.core.audio_extract_draft_mut(session)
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

    pub(super) fn shared_extract_track_defaults(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(edit) = self.core.shared_defaults_editor() else {
            return div();
        };
        let session = edit.session_id;
        let tracks = self.operation_default_choices(
            "batch-extract-tracks",
            EXTRACT_TRACK_POLICIES,
            edit.extract_batch_track_policy,
            move |root, value, cx| {
                if root.can_navigate() && root.core.set_shared_extract_track_policy(session, value)
                {
                    cx.notify();
                }
            },
            (palette, window),
            cx,
        );
        preference_row("Track selection", None, tracks, palette)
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

//! Native Audio Mix controls, subscriptions and session-scoped form.
use super::{
    ApolloRoot,
    settings_view::{preference_row, section},
};
use crate::{
    audio_mix::{GAIN_SPEC, TARGET_FIELDS},
    shell,
};
use ::media::audio_mix::model::TrackPolicy;
use ::ui::{
    components::{self, ActionState, Button, Tone},
    design::{METRICS as M, Palette, TextRole, radius_px, ui_px},
};
use gpui::{App, Context, Div, Window, div, prelude::*, rgba};

struct MixerTrackControl {
    presentation: crate::audio_mix::TrackPresentation,
    metadata: String,
    gain: gpui::Entity<::ui::text_input::TextInput>,
    _subscription: gpui::Subscription,
}
pub(super) struct MixerControls {
    session: u64,
    tracks: Vec<MixerTrackControl>,
    shared_gain: Option<(
        gpui::Entity<::ui::text_input::TextInput>,
        gpui::Subscription,
    )>,
    targets: Vec<(
        gpui::Entity<::ui::text_input::TextInput>,
        gpui::Subscription,
    )>,
}

impl ApolloRoot {
    fn ensure_mixer_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::audio_mix::{AudioMixPresentation, parse_track_gain};
        use ::ui::text_input::{Changed, TextInput};
        use app_core::app::audio_mix::MixerAction;
        let Some((session, media, draft)) = self.core.audio_mix_context() else {
            return;
        };
        if self
            .mixer_controls
            .as_ref()
            .is_none_or(|controls| controls.session != session)
        {
            let tracks = AudioMixPresentation::new(media)
                .tracks
                .into_iter()
                .map(|presentation| {
                    let id = presentation.stream_index;
                    let label = format!("{} (stream {id}) gain", presentation.title);
                    let gain = cx.new(|cx| {
                        TextInput::new_number(
                            draft.track_gain(id).unwrap_or_default().tenths_db(),
                            label,
                            GAIN_SPEC,
                            window,
                            cx,
                        )
                    });
                    let subscription = cx.subscribe(&gain, move |root, _, change: &Changed, cx| {
                        if root.can_navigate()
                            && let Some(value) = parse_track_gain(&change.0)
                            && root
                                .core
                                .edit_audio_mix(session, MixerAction::Gain(id, value))
                        {
                            cx.notify();
                        }
                    });
                    let metadata = match &presentation.metadata {
                        Some(metadata) => format!("Stream {id} · {metadata}"),
                        None => format!("Stream {id}"),
                    };
                    MixerTrackControl {
                        presentation,
                        metadata,
                        gain,
                        _subscription: subscription,
                    }
                })
                .collect();
            let targets = TARGET_FIELDS
                .iter()
                .copied()
                .enumerate()
                .map(|(index, field)| {
                    let value = (field.value)(draft.normalization_targets());
                    let input = cx.new(|cx| {
                        TextInput::new_number(value, field.label.to_owned(), field.spec, window, cx)
                    });
                    let subscription =
                        cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                            if !root.can_navigate() {
                                return;
                            }
                            let Some((id, _, draft)) = root.core.audio_mix_context() else {
                                return;
                            };
                            if id != session || !draft.normalization_enabled() {
                                return;
                            }
                            if let Some(value) = field.spec.parse(&change.0) {
                                let mut values = TARGET_FIELDS
                                    .map(|field| (field.value)(draft.normalization_targets()));
                                values[index] = value;
                                if root.core.edit_audio_mix(
                                    session,
                                    MixerAction::Targets(
                                        ::media::audio_mix::model::LoudnessTargets::from_tenths(
                                            values[0], values[1], values[2],
                                        ),
                                    ),
                                ) {
                                    cx.notify();
                                }
                            }
                        });
                    (input, subscription)
                })
                .collect();
            let shared_gain = self.core.shared_defaults_editor().map(|edit| {
                let gain = cx.new(|cx| {
                    TextInput::new_number(
                        edit.mix_gain.tenths_db(),
                        "Default track gain".into(),
                        GAIN_SPEC,
                        window,
                        cx,
                    )
                });
                let subscription = cx.subscribe(&gain, move |root, _, change: &Changed, cx| {
                    if root.can_navigate()
                        && let Some(value) = parse_track_gain(&change.0)
                        && root.core.set_shared_mix_gain(session, value)
                    {
                        cx.notify();
                    }
                });
                (gain, subscription)
            });
            self.mixer_controls = Some(MixerControls {
                session,
                tracks,
                shared_gain,
                targets,
            });
        }
    }

    fn mixer_tracks(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use app_core::app::audio_mix::MixerAction;
        self.ensure_mixer_controls(window, cx);
        let Some((session, _, draft)) = self.core.audio_mix_context() else {
            return components::inline_message("The source is no longer available.", palette);
        };
        let enabled = self.operation_editing_enabled();
        let controls = self
            .mixer_controls
            .as_ref()
            .expect("controls for current source");
        let action = |id, label, action, allowed: bool| {
            let mut button = Button::new(id, label, Tone::Quiet);
            if enabled && allowed {
                button.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, _, cx| {
                        if root.can_navigate() && root.core.edit_audio_mix(session, action) {
                            cx.notify();
                        }
                    })));
            }
            button.render(palette, window)
        };
        let selected_count = draft.selected_count();
        let header = components::section_header(
            "Audio tracks",
            [
                action(
                    "select-all-tracks",
                    "Select all",
                    MixerAction::SelectAll,
                    selected_count < controls.tracks.len(),
                ),
                action(
                    "clear-tracks",
                    "Clear",
                    MixerAction::Clear,
                    selected_count > 0,
                ),
            ],
        );
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(ui_px(M.compact))
            .child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child(format!("{selected_count} selected")),
            )
            .child(action(
                "reset-track-gains",
                "Reset gains",
                MixerAction::ResetGains,
                !controls.tracks.is_empty(),
            ));
        let gain_width = ui_px(crate::audio_mix::TRACK_GAIN_CONTROL_WIDTH).max(
            components::text_width(window.text_system(), TextRole::Control, "-60.0")
                + components::text_width(window.text_system(), TextRole::Secondary, "dB")
                + ui_px(2. * (M.compact + M.rule) + M.tight),
        );
        let narrow = shell::content_width(window)
            < (ui_px(480. - 2. * M.inset) + gain_width
                - ui_px(crate::audio_mix::TRACK_GAIN_CONTROL_WIDTH));
        let rows = controls
            .tracks
            .iter()
            .map(|track| {
                let info = &track.presentation;
                let id = info.stream_index;
                let selected = draft.is_selected(id);
                track.gain.update(cx, |field, _| {
                    field.sync_number(
                        draft.track_gain(id).unwrap_or_default().tenths_db(),
                        enabled,
                        palette,
                        window,
                    )
                });
                let identity = components::track_choice(
                    ("select-track", id as usize),
                    components::TrackChoice::Multiple,
                    info.title.clone(),
                    track.metadata.clone(),
                    selected,
                    palette,
                    if enabled {
                        Some(Box::new(cx.listener(move |root, _, _, cx| {
                            if root.can_navigate()
                                && root.core.edit_audio_mix(session, MixerAction::Toggle(id))
                            {
                                cx.notify();
                            }
                        })))
                    } else {
                        None
                    },
                )
                .flex_1()
                .when(narrow, |row| row.w_full());
                let gain = div()
                    .flex()
                    .items_center()
                    .gap(ui_px(M.tight))
                    .w(gain_width)
                    .flex_shrink_0()
                    .child(div().flex_1().min_w_0().child(track.gain.clone()))
                    .child(
                        TextRole::Secondary
                            .apply(div())
                            .text_color(rgba(palette.secondary()))
                            .flex_shrink_0()
                            .child("dB"),
                    );
                div()
                    .id(("audio-track", id as usize))
                    .flex()
                    .gap(ui_px(M.compact))
                    .pr(ui_px(M.tight))
                    .rounded(radius_px())
                    .when(selected, |row| row.bg(rgba(palette.hover())))
                    .when(enabled, |row| {
                        row.hover(move |style| style.bg(rgba(palette.hover())))
                    })
                    .when(narrow, |row| {
                        row.flex_col().items_start().pb(ui_px(M.tight))
                    })
                    .when(!narrow, |row| row.items_center())
                    .child(identity)
                    .child(gain.when(narrow, |gain| gain.ml(ui_px(M.compact))))
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(ui_px(::ui::design::density_metrics().row_gap))
            .w_full()
            .min_w_0()
            .child(header)
            .when(rows.is_empty(), |body| {
                body.child(components::inline_message("No audio tracks.", palette))
            })
            .children(rows)
            .child(footer)
    }

    pub(super) fn mixer_normalization(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use app_core::app::audio_mix::MixerAction;
        self.ensure_mixer_controls(window, cx);
        let Some((session, _, draft)) = self.core.audio_mix_context() else {
            return div();
        };
        let enabled = self.operation_editing_enabled();
        let on = draft.normalization_enabled();
        let targets = draft.normalization_targets();
        let toggle = components::toggle_switch(
            "normalize-output",
            "Loudness normalization",
            on,
            if enabled {
                Some(Box::new(cx.listener(move |root, _, _, cx| {
                    if root.can_navigate()
                        && root
                            .core
                            .edit_audio_mix(session, MixerAction::Normalize(!on))
                    {
                        cx.notify();
                    }
                })))
            } else {
                None
            },
            palette,
        );
        let mut reset = Button::new("reset-normalization", "Reset targets", Tone::Quiet);
        if enabled && on {
            reset.state = ActionState::Enabled(Box::new(cx.listener(move |root, _, _, cx| {
                if root.can_navigate()
                    && root.core.edit_audio_mix(session, MixerAction::ResetTargets)
                {
                    cx.notify();
                }
            })));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(ui_px(M.compact))
            .w_full()
            .child(components::section_header(
                "Loudness normalization",
                [toggle],
            ));
        let controls = self
            .mixer_controls
            .as_ref()
            .expect("mixer controls initialized");
        for (field, (input, _)) in TARGET_FIELDS.iter().zip(&controls.targets) {
            input.update(cx, |input, _| {
                input.sync_number((field.value)(targets), enabled && on, palette, window)
            });
            if on {
                body = body.child(
                    div()
                        .id(field.label)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(ui_px(M.compact))
                        .child(TextRole::Control.apply(div()).child(field.label))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(ui_px(M.tight))
                                .child(
                                    div()
                                        .w(ui_px(70.).max(
                                            components::text_width(
                                                window.text_system(),
                                                TextRole::Control,
                                                "-70.0",
                                            ) + ui_px(2. * (M.compact + M.rule)),
                                        ))
                                        .child(input.clone()),
                                )
                                .child(
                                    TextRole::Control
                                        .apply(div())
                                        .w(ui_px(38.).max(
                                            ["LUFS", "dBTP", "LU"]
                                                .into_iter()
                                                .map(|unit| {
                                                    components::text_width(
                                                        window.text_system(),
                                                        TextRole::Control,
                                                        unit,
                                                    )
                                                })
                                                .fold(ui_px(0.), |a, b| a.max(b)),
                                        ))
                                        .text_color(rgba(palette.secondary()))
                                        .child(field.spec.unit),
                                ),
                        ),
                );
            }
        }
        if on {
            body = body.child(
                div()
                    .flex()
                    .justify_end()
                    .child(reset.render(palette, window)),
            );
        }
        body
    }

    pub(super) fn shared_mix_track_defaults(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_mixer_controls(window, cx);
        let Some(edit) = self.core.shared_defaults_editor() else {
            return div();
        };
        let session = edit.session_id;
        let gain = edit.mix_gain;
        let tracks = self.operation_default_choices(
            "batch-mix-tracks",
            [
                (TrackPolicy::All, "All tracks"),
                (TrackPolicy::First, "First track"),
            ],
            edit.mix_track_policy,
            move |root, value, cx| {
                if root.can_navigate() && root.core.set_shared_mix_track_policy(session, value) {
                    cx.notify();
                }
            },
            (palette, window),
            cx,
        );
        let enabled = self.can_navigate();
        let Some((input, _)) = self
            .mixer_controls
            .as_ref()
            .and_then(|controls| controls.shared_gain.as_ref())
        else {
            return div();
        };
        input.update(cx, |input, _| {
            input.sync_number(gain.tenths_db(), enabled, palette, window)
        });
        section("Audio tracks")
            .child(preference_row("Track selection", None, tracks, palette))
            .child(preference_row(
                "Default track gain",
                None,
                components::number_with_unit(
                    div()
                        .w(ui_px(70.).max(components::number_editor_width(window)))
                        .child(input.clone()),
                    GAIN_SPEC.unit,
                    palette,
                    window,
                ),
                palette,
            ))
    }

    pub(super) fn mixer_sections(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Div; 4] {
        [
            self.mixer_tracks(palette, window, cx),
            components::separator(palette),
            self.mixer_normalization(palette, window, cx),
            components::separator(palette),
        ]
    }

    pub(super) fn retire_mixer_controls(&mut self) {
        if self.mixer_controls.as_ref().is_some_and(|controls| {
            self.core.audio_mix_context().map(|context| context.0) != Some(controls.session)
        }) {
            self.mixer_controls = None;
        }
    }

    pub(super) fn shared_mixer_fields_ready(
        &self,
        session: u64,
        normalization_enabled: bool,
        cx: &App,
    ) -> bool {
        self.mixer_controls.as_ref().is_some_and(|controls| {
            controls.session == session
                && controls
                    .shared_gain
                    .as_ref()
                    .is_some_and(|(input, _)| !input.read(cx).composing())
                && (!normalization_enabled
                    || controls
                        .targets
                        .iter()
                        .all(|(input, _)| !input.read(cx).composing()))
        })
    }
}

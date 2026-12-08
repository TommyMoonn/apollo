//! Source-independent operation preference controls.
use gpui::{Context, Div, Entity, Subscription, Window, div, prelude::*, rgba};

use crate::{
    app::NavigationState,
    audio_mix::model::{
        AudioMixDefaults, LoudnessTargets, OutputContainer, TrackGain, TrackPolicy,
    },
    ui::{
        audio_mix::{GAIN_SPEC, TARGET_FIELDS},
        components::{self, ActionState, Button, Tone},
        design::{METRICS as M, Palette, TextRole, ui_px},
        number::NumberSpec,
        text_input::{Changed, TextInput},
    },
};

use super::{
    ApolloRoot,
    settings_view::{SettingsPage, preference_row, section},
};

pub(super) struct OperationDefaultsControls {
    numbers: [(Entity<TextInput>, Subscription); 4],
}

fn number_fields(prefs: AudioMixDefaults) -> [(&'static str, NumberSpec, i16); 4] {
    [
        ("Track gain", GAIN_SPEC, prefs.gain.tenths_db()),
        (
            TARGET_FIELDS[0].label,
            TARGET_FIELDS[0].spec,
            (TARGET_FIELDS[0].value)(prefs.targets),
        ),
        (
            TARGET_FIELDS[1].label,
            TARGET_FIELDS[1].spec,
            (TARGET_FIELDS[1].value)(prefs.targets),
        ),
        (
            TARGET_FIELDS[2].label,
            TARGET_FIELDS[2].spec,
            (TARGET_FIELDS[2].value)(prefs.targets),
        ),
    ]
}

fn numeric_control(
    input: Entity<TextInput>,
    unit: &'static str,
    palette: Palette,
    window: &Window,
) -> Div {
    let text = window.text_system();
    let input_width = ui_px(70.).max(
        components::text_width(text, TextRole::Control, "-70.0") + ui_px(2. * (M.compact + M.rule)),
    );
    div()
        .flex()
        .items_center()
        .gap(ui_px(M.tight))
        .child(div().w(input_width).child(input))
        .child(
            TextRole::Control
                .apply(div())
                .text_color(rgba(palette.secondary()))
                .child(unit),
        )
}

impl ApolloRoot {
    fn change_mix_defaults(
        &mut self,
        change: impl FnOnce(&mut AudioMixDefaults),
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || !matches!(self.core.navigation(), NavigationState::Settings { .. })
            || self.settings_page != SettingsPage::Operations
        {
            return;
        }
        let before = self.core.settings.clone();
        change(&mut self.core.settings.operations.audio_mix);
        self.persist_changed_settings(&before);
        cx.notify();
    }

    fn ensure_operation_defaults_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operation_defaults_controls.is_some() {
            return;
        }
        let fields = number_fields(self.core.settings.operations.audio_mix);
        let numbers = std::array::from_fn(|index| {
            let (label, spec, value) = fields[index];
            let input =
                cx.new(|cx| TextInput::new_committed_number(value, label.into(), spec, window, cx));
            let subscription = cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                let Some(value) = spec.parse(&change.0) else {
                    return;
                };
                root.change_mix_defaults(
                    |prefs| {
                        if index == 0 {
                            prefs.gain = TrackGain::from_tenths_db(value);
                        } else {
                            let mut values =
                                TARGET_FIELDS.map(|field| (field.value)(prefs.targets));
                            values[index - 1] = value;
                            prefs.targets =
                                LoudnessTargets::from_tenths(values[0], values[1], values[2]);
                        }
                    },
                    cx,
                );
            });
            (input, subscription)
        });
        self.operation_defaults_controls = Some(OperationDefaultsControls { numbers });
    }

    fn mix_default_choices<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        choices: [(T, &'static str); 2],
        selected: T,
        change: impl Fn(&mut Self, T, &mut Context<Self>) + Copy + 'static,
        (palette, window): (Palette, &Window),
        cx: &mut Context<Self>,
    ) -> Div {
        components::segmented_selector(
            choices
                .into_iter()
                .enumerate()
                .map(|(index, (value, label))| {
                    let mut button = Button::new((id, index as u64), label, Tone::Quiet);
                    if self.can_navigate() {
                        let click =
                            Box::new(cx.listener(move |root, _, _, cx| change(root, value, cx)));
                        button.state = if selected == value {
                            ActionState::Selected(click)
                        } else {
                            ActionState::Enabled(click)
                        };
                    }
                    button
                        .render(palette, window)
                        .role(gpui::Role::RadioButton)
                        .aria_toggled(if selected == value {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                }),
            palette,
        )
    }

    pub(super) fn operation_defaults_surface(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_operation_defaults_controls(window, cx);
        let prefs = self.core.settings.operations.audio_mix;
        let tracks = self.mix_default_choices(
            "default-mix-tracks",
            [
                (TrackPolicy::All, "All tracks"),
                (TrackPolicy::First, "First track"),
            ],
            prefs.track_policy,
            |root, value, cx| root.change_mix_defaults(|p| p.track_policy = value, cx),
            (palette, window),
            cx,
        );
        let container = self.mix_default_choices(
            "default-mix-container",
            [(OutputContainer::Mp4, "MP4"), (OutputContainer::Mkv, "MKV")],
            prefs.container,
            |root, value, cx| root.change_mix_defaults(|p| p.container = value, cx),
            (palette, window),
            cx,
        );
        let toggle = components::toggle_switch(
            "default-mix-normalization",
            "Loudness normalization",
            prefs.normalization_enabled,
            self.can_navigate().then(|| {
                Box::new(cx.listener(|root, _, _, cx| {
                    root.change_mix_defaults(
                        |p| p.normalization_enabled = !p.normalization_enabled,
                        cx,
                    )
                })) as _
            }),
            palette,
        );
        let mut reset = Button::new("reset-mix-defaults", "Reset Audio Mix", Tone::Standard);
        if self.can_navigate() && prefs != AudioMixDefaults::default() {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, _, cx| {
                root.change_mix_defaults(|p| *p = AudioMixDefaults::default(), cx)
            })));
        }
        let enabled = self.can_navigate();
        let controls = self
            .operation_defaults_controls
            .as_ref()
            .expect("operation defaults controls initialized");
        let fields = number_fields(prefs);
        for (index, ((input, _), (_, _, value))) in controls.numbers.iter().zip(fields).enumerate()
        {
            input.update(cx, |input, _| {
                input.sync_number(
                    value,
                    enabled && (index == 0 || prefs.normalization_enabled),
                    palette,
                    window,
                )
            });
        }
        let mut body = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(components::section_header(
                "Audio Mix",
                [reset.render(palette, window)],
            ))
            .child(preference_row("Track selection", None, tracks, palette))
            .child(preference_row(
                fields[0].0,
                None,
                numeric_control(
                    controls.numbers[0].0.clone(),
                    fields[0].1.unit,
                    palette,
                    window,
                ),
                palette,
            ))
            .child(preference_row("Output container", None, container, palette))
            .child(preference_row(
                "Loudness normalization",
                None,
                toggle,
                palette,
            ));
        if prefs.normalization_enabled {
            for (index, (label, spec, _)) in fields.into_iter().enumerate().skip(1) {
                body = body.child(preference_row(
                    label,
                    None,
                    numeric_control(
                        controls.numbers[index].0.clone(),
                        spec.unit,
                        palette,
                        window,
                    ),
                    palette,
                ));
            }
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
        let tracks = self.mix_default_choices(
            "batch-mix-tracks",
            [
                (TrackPolicy::All, "All tracks"),
                (TrackPolicy::First, "First track"),
            ],
            edit.mix_track_policy,
            move |root, value, cx| {
                if root.can_navigate()
                    && let Some(edit) = root.core.shared_defaults_editor_mut(session)
                {
                    edit.mix_track_policy = value;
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
            input.sync_gain(gain, enabled, palette, window)
        });
        section("Audio tracks")
            .child(preference_row("Track selection", None, tracks, palette))
            .child(preference_row(
                "Default track gain",
                None,
                numeric_control(input.clone(), GAIN_SPEC.unit, palette, window),
                palette,
            ))
    }
}

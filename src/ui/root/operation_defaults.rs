//! Source-independent operation preference controls.
use gpui::{Context, Div, Entity, Subscription, Window, div, prelude::*, rgba};

use crate::{
    app::{
        NavigationState,
        dialogs::{DialogOutcome, FileDialogRequest},
    },
    audio_extract::model::{AudioExtractDefaults, AudioExtractFormat, BatchTrackPolicy},
    audio_mix::model::{
        AudioMixDefaults, LoudnessTargets, OutputContainer, TrackGain, TrackPolicy,
    },
    frame_capture::{
        frame_index::FrameStep,
        model::{FrameCaptureDefaults, FrameCaptureFormat},
    },
    media::container::MediaContainer,
    remux::model::RemuxDefaults,
    settings::operations::OutputDestination,
    ui::{
        audio_mix::{GAIN_SPEC, TARGET_FIELDS},
        components::{self, ActionState, Button, Tone},
        design::{METRICS as M, Palette, TextRole, ui_px},
        number::NumberSpec,
        text_input::{Changed, Settled, TextInput},
        upscale::{codec_label, encoder_option_label, target_label},
    },
    upscale::{
        model::{
            CpuQuality, NvencQuality, UpscaleDefaults, UpscaleTarget, VideoCodec,
            VideoEncoderSelection, capability_for_codec,
        },
        sizing::validate_target_boundary,
    },
};

use super::{
    ApolloRoot,
    settings_view::{SettingsPage, preference_row, section},
};

pub(super) struct OperationDefaultsControls {
    numbers: [(Entity<TextInput>, Subscription); 4],
    upscale_quality: [(Entity<TextInput>, Subscription); 4],
    upscale_dimensions: [(Entity<TextInput>, Subscription); 2],
    dimension_error: Option<usize>,
    frame_step: (Entity<TextInput>, Subscription),
}

const QUALITY_FIELDS: [(VideoCodec, bool); 4] = [
    (VideoCodec::H264, false),
    (VideoCodec::H264, true),
    (VideoCodec::H265, false),
    (VideoCodec::H265, true),
];
const EXTRACT_TRACK_POLICIES: [(BatchTrackPolicy, &str); 2] = [
    (BatchTrackPolicy::ReviewMultiple, "Review multiple"),
    (BatchTrackPolicy::First, "First track"),
];
const FRAME_STEP_SPEC: NumberSpec = NumberSpec {
    minimum: 1,
    maximum: FrameStep::MAX_CUSTOM as i16,
    step: 1,
    unit: "frames",
    whole_units: true,
};

const DIMENSION_LABELS: [&str; 2] = ["Maximum width", "Maximum height"];

fn quality_spec(nvenc: bool) -> NumberSpec {
    let (minimum, maximum, unit) = if nvenc {
        (NvencQuality::MIN, NvencQuality::MAX, "CQ")
    } else {
        (CpuQuality::MIN, CpuQuality::MAX, "CRF")
    };
    NumberSpec {
        minimum: i16::from(minimum),
        maximum: i16::from(maximum),
        step: 1,
        unit,
        whole_units: true,
    }
}

fn quality_value(prefs: UpscaleDefaults, codec: VideoCodec, nvenc: bool) -> i16 {
    i16::from(if nvenc {
        prefs.encoder_settings.nvenc_quality(codec).value()
    } else {
        prefs.encoder_settings.cpu_quality(codec).value()
    })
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
    fn change_operation_defaults(
        &mut self,
        change: impl FnOnce(&mut crate::settings::operations::OperationDefaults),
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || !matches!(self.core.navigation(), NavigationState::Settings { .. })
            || self.settings_page != SettingsPage::Operations
        {
            return;
        }
        let before = self.core.settings.clone();
        change(&mut self.core.settings.operations);
        self.persist_changed_settings(&before);
        cx.notify();
    }

    fn change_mix_defaults(
        &mut self,
        change: impl FnOnce(&mut AudioMixDefaults),
        cx: &mut Context<Self>,
    ) {
        self.change_operation_defaults(|prefs| change(&mut prefs.audio_mix), cx);
    }

    fn change_upscale_defaults(
        &mut self,
        change: impl FnOnce(&mut UpscaleDefaults),
        cx: &mut Context<Self>,
    ) {
        self.change_operation_defaults(|prefs| change(&mut prefs.upscale), cx);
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
        let prefs = self.core.settings.operations.upscale;
        let upscale_quality = std::array::from_fn(|index| {
            let (codec, nvenc) = QUALITY_FIELDS[index];
            let spec = quality_spec(nvenc);
            let label = if nvenc {
                "NVENC quality"
            } else {
                "CPU quality"
            };
            let input = cx.new(|cx| {
                TextInput::new_committed_number(
                    quality_value(prefs, codec, nvenc),
                    label.into(),
                    spec,
                    window,
                    cx,
                )
            });
            let subscription = cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                let Some(value) = spec.parse(&change.0).and_then(|n| u8::try_from(n).ok()) else {
                    return;
                };
                root.change_upscale_defaults(
                    |prefs| {
                        if nvenc {
                            if let Some(quality) = NvencQuality::new(value) {
                                prefs.encoder_settings.set_nvenc_quality(codec, quality);
                            }
                        } else if let Some(quality) = CpuQuality::new(value) {
                            prefs.encoder_settings.set_cpu_quality(codec, quality);
                        }
                    },
                    cx,
                );
            });
            (input, subscription)
        });
        let (width, height) = prefs.target.boundary();
        let upscale_dimensions = std::array::from_fn(|index| {
            let input = cx.new(|cx| {
                TextInput::new_settled_text(
                    [width, height][index].to_string(),
                    DIMENSION_LABELS[index],
                    window,
                    cx,
                )
            });
            let subscription = cx.subscribe(&input, move |root, input, _: &Settled, cx| {
                let target = root.core.settings.operations.upscale.target;
                if !target.is_custom() {
                    return;
                }
                let (width, height) = target.boundary();
                let mut dimensions = [width, height];
                let valid = input
                    .read(cx)
                    .text()
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .and_then(|value| {
                        dimensions[index] = value;
                        let target = UpscaleTarget::Custom {
                            max_width: dimensions[0],
                            max_height: dimensions[1],
                        };
                        validate_target_boundary(target).ok().map(|_| target)
                    });
                if let Some(target) = valid {
                    root.change_upscale_defaults(|prefs| prefs.target = target, cx);
                }
                if let Some(controls) = root.operation_defaults_controls.as_mut() {
                    controls.dimension_error = valid.is_none().then_some(index);
                }
                let (width, height) = root.core.settings.operations.upscale.target.boundary();
                input.update(cx, |field, cx| {
                    field.restore_text(&[width, height][index].to_string());
                    cx.notify();
                });
                cx.notify();
            });
            (input, subscription)
        });
        let frame_step = cx.new(|cx| {
            TextInput::new_committed_number(
                self.core.settings.operations.frame_capture.step.count() as i16,
                "Default frame step".into(),
                FRAME_STEP_SPEC,
                window,
                cx,
            )
        });
        let subscription = cx.subscribe(&frame_step, |root, _, change: &Changed, cx| {
            let Some(step) = FRAME_STEP_SPEC
                .parse(&change.0)
                .and_then(|count| u16::try_from(count).ok())
                .and_then(FrameStep::from_count)
            else {
                return;
            };
            root.change_operation_defaults(|prefs| prefs.frame_capture.step = step, cx);
        });
        self.operation_defaults_controls = Some(OperationDefaultsControls {
            numbers,
            upscale_quality,
            upscale_dimensions,
            dimension_error: None,
            frame_step: (frame_step, subscription),
        });
    }

    fn operation_default_choices<T: Copy + PartialEq + 'static, const N: usize>(
        &self,
        id: &'static str,
        choices: [(T, &'static str); N],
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
        let tracks = self.operation_default_choices(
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
        let container = self.operation_default_choices(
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
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.section))
            .child(self.common_output_surface(palette, window, cx))
            .child(body)
            .child(self.upscale_defaults_surface(palette, window, cx))
            .child(self.remux_defaults_surface(palette, window, cx))
            .child(self.extract_defaults_surface(palette, window, cx))
            .child(self.frame_capture_defaults_surface(palette, window, cx))
            .child(self.operation_reset_action(palette, window, cx))
    }

    fn common_output_surface(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = &self.core.settings.output_defaults;
        let destinations = self.operation_default_choices(
            "default-output-destination",
            [
                (OutputDestination::Source, "Source folder"),
                (OutputDestination::LastOutput, "Last output"),
                (OutputDestination::Custom, "Custom"),
            ],
            prefs.destination,
            |root, destination, cx| {
                if !root.can_navigate()
                    || !matches!(root.core.navigation(), NavigationState::Settings { .. })
                    || root.settings_page != SettingsPage::Operations
                {
                    return;
                }
                let before = root.core.settings.clone();
                root.core.settings.output_defaults.destination = destination;
                root.output_folder_error = None;
                root.resolved_output_folder = root.core.settings.output_seed();
                root.persist_changed_settings(&before);
                cx.notify();
            },
            (palette, window),
            cx,
        );
        let effective = self.resolved_output_folder.as_ref();
        let hint = (prefs.destination != OutputDestination::Source && effective.is_none())
            .then_some("Folder unavailable. New files use their source folder.");
        let mut body = section("Common output").child(preference_row(
            "Destination",
            hint,
            destinations,
            palette,
        ));
        if prefs.destination == OutputDestination::Custom {
            let mut browse = Button::new(
                "choose-default-output-folder",
                "Choose folder",
                Tone::Standard,
            );
            if self.can_navigate() {
                browse.state =
                    ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                        if !root.can_navigate()
                            || !matches!(root.core.navigation(), NavigationState::Settings { .. })
                            || root.settings_page != SettingsPage::Operations
                            || root.core.settings.output_defaults.destination
                                != OutputDestination::Custom
                        {
                            return;
                        }
                        root.start_file_dialog(
                            FileDialogRequest::ChooseOutputFolder {
                                initial_directory: root.core.settings.output_seed(),
                            },
                            window,
                            cx,
                        );
                    })));
            }
            let path = prefs
                .custom_directory
                .as_ref()
                .map(|path| path.display().to_string());
            body = body.child(preference_row(
                "Folder",
                path.as_deref(),
                browse.render(palette, window),
                palette,
            ));
        } else if prefs.destination == OutputDestination::LastOutput
            && let Some(directory) = effective
        {
            body = body.child(preference_row(
                "Last folder",
                Some(&directory.display().to_string()),
                div(),
                palette,
            ));
        }
        if let Some(error) = &self.output_folder_error {
            body = body.child(preference_row(
                "Folder selection failed",
                Some(error),
                div(),
                palette,
            ));
        }
        body
    }

    pub(super) fn settle_output_folder(&mut self, outcome: DialogOutcome) {
        if self.core.is_closing()
            || !matches!(self.core.navigation(), NavigationState::Settings { .. })
            || self.settings_page != SettingsPage::Operations
        {
            return;
        }
        match outcome {
            DialogOutcome::Selected(path) => {
                let before = self.core.settings.clone();
                if self.core.settings.choose_output_directory(path) {
                    self.output_folder_error = None;
                    self.resolved_output_folder = self.core.settings.output_seed();
                    self.persist_changed_settings(&before);
                } else {
                    self.output_folder_error = Some("Choose an existing absolute folder.".into());
                }
            }
            DialogOutcome::Failed(error) => self.output_folder_error = Some(error),
            _ => {}
        }
    }

    fn operation_reset_action(&self, palette: Palette, window: &Window, cx: &Context<Self>) -> Div {
        let mut reset = Button::new(
            "reset-all-operation-defaults",
            "Reset all operation defaults",
            Tone::Standard,
        );
        if self.can_navigate()
            && (!self.core.settings.operations.is_default()
                || !self.core.settings.output_defaults.is_default())
        {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                if !root.can_navigate()
                    || !matches!(root.core.navigation(), NavigationState::Settings { .. })
                    || root.settings_page != SettingsPage::Operations
                {
                    return;
                }
                root.previous_focus = window.focused(cx);
                root.reset_operations_confirming = true;
                root.confirmation_modal.focus_cancel(window, cx);
                cx.notify();
            })));
        }
        div()
            .flex()
            .justify_end()
            .child(reset.render(palette, window))
    }

    pub(super) fn resolve_operation_reset(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.reset_operations_confirming) {
            return;
        }
        if confirmed {
            let before = self.core.settings.clone();
            self.core.settings.reset_operation_defaults();
            self.output_folder_error = None;
            self.resolved_output_folder = None;
            self.persist_changed_settings(&before);
        }
        let focus = self
            .previous_focus
            .take()
            .filter(|_| !confirmed)
            .unwrap_or_else(|| self.focus.clone());
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn operation_reset_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let mut cancel = Button::new("cancel-reset-operations", "Cancel", Tone::Standard);
        cancel.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_operation_reset(false, window, cx)
            })));
        let mut reset = Button::new("confirm-reset-operations", "Reset defaults", Tone::Primary);
        reset.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_operation_reset(true, window, cx)
            })));
        self.confirmation_modal.render("Reset operation defaults?", "Restore factory defaults for new files and batches. Existing drafts and queued jobs stay unchanged.", cancel, reset, palette, window)
    }

    fn upscale_defaults_surface(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.core.settings.operations.upscale;
        let (max_width, max_height) = prefs.target.boundary();
        let target_options = [
            UpscaleTarget::Qhd1440,
            UpscaleTarget::Uhd4k,
            UpscaleTarget::Uhd8k,
            UpscaleTarget::Custom {
                max_width,
                max_height,
            },
        ];
        let targets = self.operation_default_choices(
            "default-upscale-target",
            target_options.map(|target| (target, target_label(target))),
            prefs.target,
            |root, target, cx| {
                root.change_upscale_defaults(
                    |prefs| {
                        prefs.target = if target.is_custom() {
                            let (max_width, max_height) = prefs.target.boundary();
                            UpscaleTarget::Custom {
                                max_width,
                                max_height,
                            }
                        } else {
                            target
                        };
                    },
                    cx,
                );
                if let Some(controls) = root.operation_defaults_controls.as_mut() {
                    controls.dimension_error = None;
                }
            },
            (palette, window),
            cx,
        );
        let codecs = self.operation_default_choices(
            "default-upscale-codec",
            [VideoCodec::H264, VideoCodec::H265].map(|codec| (codec, codec_label(codec))),
            prefs.codec,
            |root, codec, cx| root.change_upscale_defaults(|prefs| prefs.codec = codec, cx),
            (palette, window),
            cx,
        );
        let selection = prefs.encoder_settings.selection();
        let encoders = self.operation_default_choices(
            "default-upscale-encoder",
            [
                VideoEncoderSelection::Auto,
                VideoEncoderSelection::Cpu,
                VideoEncoderSelection::NvidiaNvenc,
            ]
            .map(|selection| (selection, encoder_option_label(selection))),
            selection,
            |root, selection, cx| {
                root.change_upscale_defaults(
                    |prefs| prefs.encoder_settings.set_selection(selection),
                    cx,
                )
            },
            (palette, window),
            cx,
        );
        let reason = self
            .core
            .discovery
            .settled_capabilities()
            .and_then(|caps| capability_for_codec(caps, prefs.codec).unavailable_reason());
        let encoder_hint = match selection {
            VideoEncoderSelection::Auto if reason.is_some() => {
                Some("Auto uses CPU when NVENC is unavailable.".to_owned())
            }
            VideoEncoderSelection::NvidiaNvenc => {
                reason.map(|reason| format!("NVENC unavailable: {reason}"))
            }
            _ => None,
        };
        let mut reset = Button::new("reset-upscale-defaults", "Reset Upscale", Tone::Standard);
        if self.can_navigate() && prefs != UpscaleDefaults::default() {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, _, cx| {
                root.change_upscale_defaults(|prefs| *prefs = UpscaleDefaults::default(), cx);
                if let Some(controls) = root.operation_defaults_controls.as_mut() {
                    controls.dimension_error = None;
                }
            })));
        }
        let controls = self
            .operation_defaults_controls
            .as_ref()
            .expect("operation defaults controls initialized");
        let enabled = self.can_navigate();
        let mut body = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(components::section_header(
                "Upscale",
                [reset.render(palette, window)],
            ))
            .child(preference_row("Target resolution", None, targets, palette));
        for (index, (input, _)) in controls.upscale_dimensions.iter().enumerate() {
            let custom = prefs.target.is_custom();
            input.update(cx, |field, _| {
                field.sync_settled_text(
                    &[max_width, max_height][index].to_string(),
                    enabled && custom,
                    palette,
                    window,
                );
            });
            if custom {
                let hint = (controls.dimension_error == Some(index))
                    .then_some("Enter a positive even number of pixels.");
                body = body.child(preference_row(
                    DIMENSION_LABELS[index],
                    hint,
                    numeric_control(input.clone(), "px", palette, window),
                    palette,
                ));
            }
        }
        body = body
            .child(preference_row("Codec", None, codecs, palette))
            .child(preference_row(
                "Encoder",
                encoder_hint.as_deref(),
                encoders,
                palette,
            ));
        for ((input, _), (codec, nvenc)) in controls.upscale_quality.iter().zip(QUALITY_FIELDS) {
            let visible = codec == prefs.codec
                && match selection {
                    VideoEncoderSelection::Auto => true,
                    VideoEncoderSelection::Cpu => !nvenc,
                    VideoEncoderSelection::NvidiaNvenc => nvenc,
                };
            input.update(cx, |input, _| {
                input.sync_number(
                    quality_value(prefs, codec, nvenc),
                    enabled && visible,
                    palette,
                    window,
                )
            });
            if visible {
                body = body.child(preference_row(
                    if nvenc {
                        "NVENC quality"
                    } else {
                        "CPU quality"
                    },
                    None,
                    numeric_control(input.clone(), quality_spec(nvenc).unit, palette, window),
                    palette,
                ));
            }
        }
        body
    }

    fn remux_defaults_surface(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.core.settings.operations.remux;
        let container = self.operation_default_choices(
            "default-remux-container",
            [MediaContainer::Mp4, MediaContainer::Matroska]
                .map(|container| (container, crate::ui::remux::container_label(container))),
            prefs.container,
            |root, container, cx| {
                root.change_operation_defaults(|prefs| prefs.remux.container = container, cx)
            },
            (palette, window),
            cx,
        );
        let mut reset = Button::new("reset-remux-defaults", "Reset Remux", Tone::Standard);
        if self.can_navigate() && prefs != RemuxDefaults::default() {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, _, cx| {
                root.change_operation_defaults(|prefs| prefs.remux = RemuxDefaults::default(), cx)
            })));
        }
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(components::section_header(
                "Remux",
                [reset.render(palette, window)],
            ))
            .child(preference_row("Output container", None, container, palette))
    }

    fn extract_defaults_surface(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.core.settings.operations.audio_extract;
        let formats = self.operation_default_choices(
            "default-extract-format",
            [
                AudioExtractFormat::Original,
                AudioExtractFormat::Aac,
                AudioExtractFormat::Flac,
            ]
            .map(|format| (format, crate::ui::audio_extract::format_label(format))),
            prefs.format,
            |root, format, cx| {
                root.change_operation_defaults(|prefs| prefs.audio_extract.format = format, cx)
            },
            (palette, window),
            cx,
        );
        let tracks = self.operation_default_choices(
            "default-extract-tracks",
            EXTRACT_TRACK_POLICIES,
            prefs.batch_track_policy,
            |root, policy, cx| {
                root.change_operation_defaults(
                    |prefs| prefs.audio_extract.batch_track_policy = policy,
                    cx,
                )
            },
            (palette, window),
            cx,
        );
        let mut reset = Button::new(
            "reset-extract-defaults",
            "Reset Audio Extract",
            Tone::Standard,
        );
        if self.can_navigate() && prefs != AudioExtractDefaults::default() {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, _, cx| {
                root.change_operation_defaults(
                    |prefs| prefs.audio_extract = AudioExtractDefaults::default(),
                    cx,
                )
            })));
        }
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(components::section_header(
                "Audio Extract",
                [reset.render(palette, window)],
            ))
            .child(preference_row("Output format", None, formats, palette))
            .child(preference_row(
                "Batch track selection",
                Some("Single files select the first track."),
                tracks,
                palette,
            ))
    }

    fn frame_capture_defaults_surface(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.core.settings.operations.frame_capture;
        let formats = self.operation_default_choices(
            "default-frame-format",
            [FrameCaptureFormat::Png, FrameCaptureFormat::Jpeg]
                .map(|format| (format, crate::ui::frame_capture::format_label(format))),
            prefs.format,
            |root, format, cx| {
                root.change_operation_defaults(|prefs| prefs.frame_capture.format = format, cx)
            },
            (palette, window),
            cx,
        );
        let input = self
            .operation_defaults_controls
            .as_ref()
            .expect("operation defaults controls initialized")
            .frame_step
            .0
            .clone();
        input.update(cx, |input, _| {
            input.sync_number(
                prefs.step.count() as i16,
                self.can_navigate(),
                palette,
                window,
            )
        });
        let mut reset = Button::new(
            "reset-frame-defaults",
            "Reset Frame Capture",
            Tone::Standard,
        );
        if self.can_navigate() && prefs != FrameCaptureDefaults::default() {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, _, cx| {
                root.change_operation_defaults(
                    |prefs| prefs.frame_capture = FrameCaptureDefaults::default(),
                    cx,
                )
            })));
        }
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(components::section_header(
                "Frame Capture",
                [reset.render(palette, window)],
            ))
            .child(preference_row("Output format", None, formats, palette))
            .child(preference_row(
                "Default frame step",
                None,
                numeric_control(input, FRAME_STEP_SPEC.unit, palette, window),
                palette,
            ))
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
                if root.can_navigate()
                    && let Some(edit) = root.core.shared_defaults_editor_mut(session)
                {
                    edit.extract_batch_track_policy = value;
                    cx.notify();
                }
            },
            (palette, window),
            cx,
        );
        preference_row("Track selection", None, tracks, palette)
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

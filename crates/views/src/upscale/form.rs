//! Native Upscale controls, subscriptions and session-scoped form.
use super::ApolloRoot;
use crate::shell;
use ::ui::{
    components::{self, ActionState, Button, Tone},
    design::{METRICS as M, Palette, TextRole, ui_px},
};
use gpui::{App, Context, Window, div, prelude::*, rgba};

struct UpscaleControls {
    session: u64,
    values: [String; 2],
    inputs: [gpui::Entity<::ui::text_input::TextInput>; 2],
    _subscriptions: [gpui::Subscription; 2],
    _observations: [gpui::Subscription; 2],
}
struct UpscaleEncodingControls {
    session: u64,
    codec: gpui::Entity<::ui::dropdown::Dropdown>,
    encoder: gpui::Entity<::ui::dropdown::Dropdown>,
    _subscriptions: [gpui::Subscription; 2],
}
struct UpscaleQualityControl {
    session: u64,
    codec: ::media::upscale::model::VideoCodec,
    backend: ::media::upscale::model::VideoEncoderBackend,
    value: String,
    input: gpui::Entity<::ui::text_input::TextInput>,
    _subscription: gpui::Subscription,
    _observation: gpui::Subscription,
}
#[derive(Default)]
pub(super) struct UpscalePresentation {
    dimensions: Option<UpscaleControls>,
    encoding: Option<UpscaleEncodingControls>,
    quality: Option<UpscaleQualityControl>,
}

impl ApolloRoot {
    pub(super) fn upscale_form(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, bool) {
        use crate::upscale::{
            PRESET_TARGETS, parse_custom_dimensions, sizing_preview, target_label,
        };
        use ::media::upscale::model::UpscaleTarget;
        use ::ui::text_input::{Changed, TextInput};
        let Some((session, media, draft)) = self.core.upscale_context() else {
            return (
                components::inline_message("The source is no longer available.", palette),
                false,
            );
        };
        let enabled = self.operation_editing_enabled();
        let target = draft.target();
        let custom = UpscaleTarget::Custom {
            max_width: 0,
            max_height: 0,
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(ui_px(M.related))
            .w_full()
            .child(components::section_header("Resolution", []))
            .child(components::selector(
                PRESET_TARGETS.into_iter().chain([custom]).map(|choice| {
                    let label = target_label(choice);
                    let mut button = Button::new(label, label, Tone::Standard);
                    if enabled && (!choice.is_custom() || media.is_some()) {
                        let action = Box::new(cx.listener(move |root, _, _, cx| {
                            if root.can_navigate()
                                && root.core.select_upscale_target(session, choice)
                            {
                                cx.notify();
                            }
                        }));
                        button.state =
                            if target == choice || (target.is_custom() && choice.is_custom()) {
                                ActionState::Selected(action)
                            } else {
                                ActionState::Enabled(action)
                            };
                    }
                    let button = button.render(palette, window);
                    if choice.is_custom() {
                        button
                    } else {
                        let (values, error) = media.map_or_else(
                            || {
                                (
                                    [
                                        "Pending".into(),
                                        format!(
                                            "{} × {}",
                                            choice.boundary().0,
                                            choice.boundary().1
                                        ),
                                        "Pending".into(),
                                    ],
                                    None,
                                )
                            },
                            |media| sizing_preview(media, choice, None),
                        );
                        let mut detail = format!("Target boundary: {}", values[1]);
                        if let Some(error) = error {
                            detail.push_str(". ");
                            detail.push_str(&error);
                            components::with_tooltip(button, detail, palette)
                        } else {
                            components::with_help_tooltip(button, detail, false, palette)
                        }
                    }
                }),
            ));
        let narrow = shell::content_width(window) < ui_px(480. - 2. * M.inset);
        let mut text_error = None;
        if target.is_custom() {
            if self
                .upscale_ui
                .dimensions
                .as_ref()
                .is_none_or(|controls| controls.session != session)
            {
                let (width, height) = target.boundary();
                let values = [width.to_string(), height.to_string()];
                let labels = ["Maximum width (px)", "Maximum height (px)"];
                let inputs = std::array::from_fn(|index| {
                    cx.new(|cx| TextInput::new_labeled(values[index].clone(), labels[index], cx))
                });
                let subscriptions = std::array::from_fn(|index| {
                    cx.subscribe(&inputs[index], move |root, _, change: &Changed, cx| {
                        if !root.can_navigate()
                            || !root.operation_editing_enabled()
                            || !root.core.upscale_context().is_some_and(|(id, _, draft)| {
                                id == session && draft.target().is_custom()
                            })
                        {
                            return;
                        }
                        let Some(controls) = root
                            .upscale_ui
                            .dimensions
                            .as_mut()
                            .filter(|controls| controls.session == session)
                        else {
                            return;
                        };
                        controls.values[index] = change.0.clone();
                        if let Ok((width, height)) = parse_custom_dimensions(&controls.values) {
                            root.core.set_upscale_boundary(session, width, height);
                        }
                        cx.notify();
                    })
                });
                let observations =
                    std::array::from_fn(|index| cx.observe(&inputs[index], |_, _, cx| cx.notify()));
                self.upscale_ui.dimensions = Some(UpscaleControls {
                    session,
                    values,
                    inputs,
                    _subscriptions: subscriptions,
                    _observations: observations,
                });
            }
            let controls = self
                .upscale_ui
                .dimensions
                .as_ref()
                .expect("custom controls for source");
            text_error = parse_custom_dimensions(&controls.values).err();
            body = body.child(
                div()
                    .flex()
                    .gap(ui_px(M.related))
                    .when(narrow, |row| row.flex_col())
                    .children(
                        ["Maximum width (px)", "Maximum height (px)"]
                            .into_iter()
                            .enumerate()
                            .map(|(index, label)| {
                                let input = controls.inputs[index].clone();
                                input.update(cx, |field, _| {
                                    field.sync(
                                        &controls.values[index],
                                        enabled && media.is_some(),
                                        palette,
                                    )
                                });
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(ui_px(M.tight))
                                    .flex_1()
                                    .min_w_0()
                                    .child(TextRole::Control.apply(div()).child(label))
                                    .child(input)
                            }),
                    ),
            );
        }
        let ([source, boundary, output], message) = media.map_or_else(
            || {
                (
                    [
                        "Pending inspection".into(),
                        "Pending inspection".into(),
                        "Pending inspection".into(),
                    ],
                    None,
                )
            },
            |media| sizing_preview(media, target, text_error),
        );
        let (encoding, ready) = self.upscale_encoding(palette, window, cx, message.is_none());
        let body = body
            .child(
                div()
                    .flex()
                    .gap(ui_px(M.related))
                    .when(narrow, |row| row.flex_col())
                    .children(
                        [
                            ("Source", source),
                            ("Target boundary", boundary),
                            ("Actual output", output),
                        ]
                        .into_iter()
                        .map(|(label, value)| {
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(ui_px(M.tight))
                                .child(
                                    TextRole::Secondary
                                        .apply(div())
                                        .text_color(rgba(palette.secondary()))
                                        .child(label),
                                )
                                .child(TextRole::Control.apply(div()).child(value))
                        }),
                    ),
            )
            .children(message.map(|message| components::inline_message(message, palette)))
            .child(components::separator(palette))
            .child(encoding)
            .child(components::separator(palette));
        (body, ready)
    }

    fn upscale_encoding(
        &mut self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
        sizing_valid: bool,
    ) -> (gpui::Div, bool) {
        use crate::upscale::{
            CODEC_OPTIONS, ENCODER_OPTIONS, EncodingState, configuration_ready,
            encoding_format_error, encoding_state, parse_quality, quality_range,
            recommended_encoder,
        };
        use ::media::upscale::model::{EncoderQuality, VideoCodec, VideoEncoderSelection};
        use ::ui::{
            dropdown::{Dropdown, Selected},
            text_input::{Changed, TextInput},
        };
        let Some((session, media, draft)) = self.core.upscale_context() else {
            return (div(), false);
        };
        let capabilities = self
            .core
            .discovery()
            .upscale_capabilities()
            .unwrap_or(::media::upscale::draft::UpscaleEncoderCapabilities::Checking);
        const CODECS: [VideoCodec; 2] = [VideoCodec::H264, VideoCodec::H265];
        const ENCODERS: [VideoEncoderSelection; 3] = [
            VideoEncoderSelection::Auto,
            VideoEncoderSelection::NvidiaNvenc,
            VideoEncoderSelection::Cpu,
        ];
        let codec = draft.codec();
        let selection = draft.encoder_selection();
        let domain_ready = media
            .is_some_and(|media| configuration_ready(media, draft, capabilities, sizing_valid));
        let state = encoding_state(draft, capabilities);
        let format_error =
            media.and_then(|media| encoding_format_error(media, codec, selection, &state));
        let enabled = self.operation_editing_enabled();

        let recommendation =
            media.and_then(|media| recommended_encoder(media, codec, capabilities));
        let codec_index = usize::from(codec == VideoCodec::H265);
        let encoder_index = match selection {
            VideoEncoderSelection::Auto => 0,
            VideoEncoderSelection::NvidiaNvenc => 1,
            VideoEncoderSelection::Cpu => 2,
        };
        if self
            .upscale_ui
            .encoding
            .as_ref()
            .is_none_or(|controls| controls.session != session)
        {
            let codec = cx.new(|cx| Dropdown::new("Codec", &CODEC_OPTIONS, codec_index, cx));
            let encoder =
                cx.new(|cx| Dropdown::new("Encoder", &ENCODER_OPTIONS, encoder_index, cx));
            let codec_subscription = cx.subscribe(&codec, move |root, _, choice: &Selected, cx| {
                if let Some(&codec) = CODECS.get(choice.0)
                    && root.can_navigate()
                    && root.core.select_upscale_codec(session, codec)
                {
                    cx.notify();
                }
            });
            let encoder_subscription =
                cx.subscribe(&encoder, move |root, _, choice: &Selected, cx| {
                    if let Some(&encoder) = ENCODERS.get(choice.0)
                        && root.can_navigate()
                        && root.core.select_upscale_encoder(session, encoder)
                    {
                        cx.notify();
                    }
                });
            self.upscale_ui.encoding = Some(UpscaleEncodingControls {
                session,
                codec,
                encoder,
                _subscriptions: [codec_subscription, encoder_subscription],
            });
        }
        let controls = self
            .upscale_ui
            .encoding
            .as_ref()
            .expect("encoding controls initialized");
        let codec_dropdown = controls.codec.clone();
        let encoder_dropdown = controls.encoder.clone();
        codec_dropdown.update(cx, |dropdown, cx| {
            dropdown.sync(codec_index, enabled, palette, cx)
        });
        encoder_dropdown.update(cx, |dropdown, cx| {
            dropdown.sync(encoder_index, enabled, palette, cx)
        });

        let mut quality = div()
            .flex()
            .items_center()
            .gap(ui_px(M.compact))
            .min_h(ui_px(M.compact_height));
        let mut quality_error = None;
        let mut quality_label = div()
            .flex()
            .items_center()
            .gap(ui_px(M.compact))
            .child(TextRole::Control.apply(div()).child("Quality"));
        if let EncodingState::Ready(encoder) = &state {
            let backend = encoder.backend;
            let (unit, min, max) = quality_range(backend);
            let value = match encoder.quality {
                EncoderQuality::Cpu(value) => value.value(),
                EncoderQuality::NvidiaNvenc(value) => value.value(),
            };
            if self.upscale_ui.quality.as_ref().is_none_or(|field| {
                field.session != session || field.codec != codec || field.backend != backend
            }) {
                let value = value.to_string();
                let label = format!("Quality ({unit}, {min} to {max})");
                let input = cx.new(|cx| TextInput::new_labeled(value.clone(), &label, cx));
                let subscription = cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                    if !root.can_navigate()
                        || !root.operation_editing_enabled()
                        || !root
                            .core
                            .upscale_context()
                            .is_some_and(|(id, _, draft)| id == session && draft.codec() == codec)
                    {
                        return;
                    }
                    let Some(field) = root.upscale_ui.quality.as_mut().filter(|field| {
                        field.session == session && field.codec == codec && field.backend == backend
                    }) else {
                        return;
                    };
                    field.value = change.0.clone();
                    if let Some(value) = parse_quality(backend, &change.0) {
                        root.core.set_upscale_quality(session, codec, value);
                    }
                    cx.notify();
                });
                let observation = cx.observe(&input, |_, _, cx| cx.notify());
                self.upscale_ui.quality = Some(UpscaleQualityControl {
                    session,
                    codec,
                    backend,
                    value,
                    input,
                    _subscription: subscription,
                    _observation: observation,
                });
            }
            let field = self
                .upscale_ui
                .quality
                .as_ref()
                .expect("quality control initialized");
            if parse_quality(backend, &field.value).is_none() {
                quality_error = Some(format!("Enter a whole number from {min} to {max}."));
            }
            field
                .input
                .update(cx, |input, _| input.sync(&field.value, enabled, palette));
            quality_label = quality_label.child(components::with_help_tooltip(
                div().id("upscale-quality-range").child(
                    TextRole::Secondary
                        .apply(div())
                        .text_color(rgba(palette.secondary()))
                        .child(format!("({min}–{max})")),
                ),
                "Lower values favor quality and generally produce larger files.",
                false,
                palette,
            ));
            quality = quality
                .child(div().w(ui_px(70.)).child(field.input.clone()))
                .child(
                    TextRole::Control
                        .apply(div())
                        .w(ui_px(30.).max(components::text_width(
                            window.text_system(),
                            TextRole::Control,
                            unit,
                        )))
                        .text_color(rgba(palette.secondary()))
                        .child(unit),
                );
        } else {
            self.upscale_ui.quality = None;
            quality = quality.child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child(if matches!(state, EncodingState::Checking) {
                        "Pending encoder discovery"
                    } else {
                        "Unavailable"
                    }),
            );
        }
        let encoder_label = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(ui_px(M.compact))
            .min_w_0()
            .child(TextRole::Control.apply(div()).child("Encoder"))
            .children(recommendation.map(|backend| {
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child(format!("Recommended: {backend}"))
            }))
            .when(self.core.discovery().is_pending(), |label| {
                label.child(
                    components::spinner("upscale-encoder-check", "Checking encoders", palette)
                        .flex_shrink_0(),
                )
            });
        let row = || {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(ui_px(M.compact))
                .min_h(ui_px(M.compact_height))
                .flex_wrap()
        };
        let ready = domain_ready && quality_error.is_none();
        let body = div()
            .flex()
            .flex_col()
            .gap(ui_px(M.compact))
            .w_full()
            .min_w_0()
            .child(components::section_header("Encoding", []))
            .child(
                row()
                    .child(TextRole::Control.apply(div()).child("Codec"))
                    .child(codec_dropdown),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(ui_px(M.rule))
                    .child(row().child(encoder_label).child(encoder_dropdown))
                    .children(match state {
                        EncodingState::Unavailable(reason) => Some(components::inline_message(
                            format!("NVIDIA NVENC is unavailable: {reason}"),
                            palette,
                        )),
                        _ => None,
                    }),
            )
            .child(row().child(quality_label).child(quality))
            .children(quality_error.map(|message| components::inline_message(message, palette)))
            .children(format_error.map(|message| components::inline_message(message, palette)));
        (body, ready)
    }

    pub(super) fn upscale_fields_valid(&self, session: u64, cx: &App) -> bool {
        use crate::upscale::{parse_custom_dimensions, parse_quality};
        let Some((id, media, draft)) = self.core.upscale_context() else {
            return false;
        };
        if id != session || media.is_none() {
            return false;
        }
        if draft.target().is_custom()
            && !self.upscale_ui.dimensions.as_ref().is_some_and(|controls| {
                controls.session == session
                    && parse_custom_dimensions(&controls.values).ok()
                        == Some(draft.target().boundary())
                    && controls
                        .inputs
                        .iter()
                        .all(|input| !input.read(cx).composing())
            })
        {
            return false;
        }
        let Some(capabilities) = self.core.discovery().upscale_capabilities() else {
            return false;
        };
        let encoder = draft.encoder_state(Some(capabilities)).and_then(Result::ok);
        let Some(encoder) = encoder else {
            return false;
        };
        self.upscale_ui.quality.as_ref().is_some_and(|field| {
            field.session == session
                && field.codec == draft.codec()
                && field.backend == encoder.backend
                && parse_quality(field.backend, &field.value) == Some(encoder.quality)
                && !field.input.read(cx).composing()
        })
    }

    pub(super) fn retire_upscale_controls(&mut self) {
        if self.upscale_ui.dimensions.as_ref().is_some_and(|controls| {
            self.core.source_workspace_session_id() != Some(controls.session)
                && self.core.upscale_context().map(|context| context.0) != Some(controls.session)
        }) {
            self.upscale_ui.dimensions = None;
        }
        if self.upscale_ui.encoding.as_ref().is_some_and(|controls| {
            self.core.upscale_context().map(|context| context.0) != Some(controls.session)
        }) {
            self.upscale_ui.encoding = None;
        }
        if self.upscale_ui.quality.as_ref().is_some_and(|field| {
            self.core.source_workspace_session_id() != Some(field.session)
                && self.core.upscale_context().map(|context| context.0) != Some(field.session)
        }) {
            self.upscale_ui.quality = None;
        }
    }
}

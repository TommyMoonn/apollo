//! GPUI application root, feature composition and native window startup.

mod appearance;
mod intake;
mod lifecycle;
mod navigation;
mod operation_defaults;
mod queue_view;
mod settings_view;
mod shortcut_editor;
mod theme_gallery;

use crate::settings_file::SettingsFile;
use crate::surface::{LandingContent, SurfaceKey, landing_content};
use appearance::AppearanceState;
use intake::IntakeState;
use lifecycle::{ExitState, ForegroundLifecycle};
use navigation::ShellState;
use queue_view::{QueuePresentation, queue_progress_state};
use settings_view::SettingsPresentation;

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{
    App, Bounds, Context, ExternalPaths, FocusHandle, Task, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, prelude::*, px, rgba, size,
};

use crate::platform::native::{self, WindowOwner};
use ::media::media::container::MediaContainer;
use app_core::app::{
    Application, NavigationState, Operation, QueueAction, background, queue::QueueEffect,
};
use app_core::settings::shortcuts::Command;
use app_core::settings::{self, AppSettings};

use super::{file_intake, shell, title_bar};
use ::ui::{
    components::{self, ActionState, Button, ConfirmationModal, ProgressState, Tone},
    design::{METRICS as M, Palette, TextRole, radius_px, ui_px},
    motion::SmoothScroll,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum BulkEditConfirmation {
    Discard,
    ReplaceOverrides,
}

const FRAME_FORMATS: [::media::frame_capture::model::FrameCaptureFormat; 2] = [
    ::media::frame_capture::model::FrameCaptureFormat::Png,
    ::media::frame_capture::model::FrameCaptureFormat::Jpeg,
];

const REMUX_FORMATS: [MediaContainer; 2] = [MediaContainer::Mp4, MediaContainer::Matroska];

struct OutputControls {
    operation: Operation,
    session: u64,
    input: gpui::Entity<::ui::text_input::TextInput>,
    _subscription: gpui::Subscription,
    _observation: gpui::Subscription,
}

struct FormatControl {
    session: u64,
    operation: Operation,
    input: gpui::Entity<::ui::dropdown::Dropdown>,
    _subscription: gpui::Subscription,
}
struct SharedTimestampControl {
    session: u64,
    input: gpui::Entity<::ui::text_input::TextInput>,
    _subscription: gpui::Subscription,
    _observation: gpui::Subscription,
}
struct MixerTrackControl {
    presentation: super::audio_mix::TrackPresentation,
    metadata: String,
    gain: gpui::Entity<::ui::text_input::TextInput>,
    _subscription: gpui::Subscription,
}
struct MixerControls {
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
struct FramePositionControls {
    session: u64,
    input: gpui::Entity<::ui::text_input::TextInput>,
    scrubber: gpui::Entity<super::frame_position::Scrubber>,
    step: gpui::Entity<::ui::dropdown::Dropdown>,
    custom_step: gpui::Entity<::ui::text_input::TextInput>,
    custom_text: String,
    _subscriptions: [gpui::Subscription; 7],
}
struct ApolloRoot {
    core: Application,
    settings_ui: SettingsPresentation,
    appearance: AppearanceState,
    settings_file: SettingsFile,
    shell_state: ShellState,
    focus: FocusHandle,
    whole_page_scroll: Rc<Cell<bool>>,
    dialog_focus: FocusHandle,
    retry_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    queue_ui: QueuePresentation,
    bulk_edit_confirmation: Option<BulkEditConfirmation>,
    open_focus: FocusHandle,
    output_controls: Option<OutputControls>,
    format_control: Option<FormatControl>,
    shared_timestamp: Option<SharedTimestampControl>,
    confirmation_modal: ConfirmationModal,
    page_scroll: SmoothScroll,
    mixer_controls: Option<MixerControls>,
    upscale_controls: Option<UpscaleControls>,
    upscale_encoding_controls: Option<UpscaleEncodingControls>,
    upscale_quality: Option<UpscaleQualityControl>,
    frame_controls: Option<FramePositionControls>,
    frame_preview: super::frame_preview::view::PreviewSurface,
    frame_deadline: Option<(Instant, Task<()>)>,
    browse_focus: FocusHandle,
    intake: IntakeState,
    lifecycle: ForegroundLifecycle,
}

impl ApolloRoot {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings_file: SettingsFile,
        preferences: AppSettings,
    ) -> Self {
        let lifecycle = ForegroundLifecycle::new(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let appearance = AppearanceState::new(&preferences, settings_file.path(), cx);
        let settings_ui =
            SettingsPresentation::new(&preferences, appearance.capabilities(), window, cx);
        let core = Application::with_settings(preferences);
        let intake = IntakeState::new(&lifecycle.wake, window, cx);
        let mut root = Self {
            core,
            settings_ui,
            appearance,
            settings_file,
            lifecycle,
            intake,
            shell_state: ShellState::default(),
            open_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            output_controls: None,
            format_control: None,
            shared_timestamp: None,
            confirmation_modal: ConfirmationModal::new(cx),
            page_scroll: SmoothScroll::vertical(cx.entity_id()),
            mixer_controls: None,
            upscale_controls: None,
            upscale_encoding_controls: None,
            upscale_quality: None,
            frame_preview: Default::default(),
            frame_controls: None,
            frame_deadline: None,
            browse_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            focus,
            whole_page_scroll: Rc::new(Cell::new(true)),
            dialog_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            retry_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            previous_focus: None,
            queue_ui: QueuePresentation::new(cx),
            bulk_edit_confirmation: None,
        };
        root.install_appearance_observers(window, cx);
        root.install_window_geometry_observer(window, cx);
        root.retry_discovery();
        Self::install_close_handler(window, cx);
        root
    }

    fn ensure_mixer_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use super::audio_mix::{AudioMixPresentation, parse_track_gain};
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
                            super::audio_mix::GAIN_SPEC,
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
            let targets = super::audio_mix::TARGET_FIELDS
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
                                let mut values = super::audio_mix::TARGET_FIELDS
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
                        super::audio_mix::GAIN_SPEC,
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
        let gain_width = ui_px(super::audio_mix::TRACK_GAIN_CONTROL_WIDTH).max(
            components::text_width(window.text_system(), TextRole::Control, "-60.0")
                + components::text_width(window.text_system(), TextRole::Secondary, "dB")
                + ui_px(2. * (M.compact + M.rule) + M.tight),
        );
        let narrow = shell::content_width(window)
            < (ui_px(480. - 2. * M.inset) + gain_width
                - ui_px(super::audio_mix::TRACK_GAIN_CONTROL_WIDTH));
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

    fn extract_tracks(&mut self, palette: Palette, cx: &mut Context<Self>) -> gpui::Div {
        let Some((session, media, draft)) = self.core.audio_extract_context() else {
            return div();
        };
        let enabled = self.operation_editing_enabled() && !self.output_composing(session, cx);
        let selected = draft.selected_stream_index();
        let presentation = super::audio_extract::AudioExtractPresentation::new(media);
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

    fn operation_session(&self, operation: Operation) -> Option<u64> {
        if let Some(edit) = self.core.shared_defaults_editor() {
            return (edit.active_operation == operation).then_some(edit.session_id);
        }
        match operation {
            Operation::Remux => self.core.remux_context().map(|context| context.0),
            Operation::AudioMix => self.core.audio_mix_context().map(|context| context.0),
            Operation::AudioExtract => self.core.audio_extract_context().map(|context| context.0),
            Operation::VideoUpscale => self.core.upscale_context().map(|context| context.0),
            Operation::FrameCapture => self
                .core
                .frame_context()
                .map(|(_, editor)| editor.session_id),
        }
    }

    fn mixer_normalization(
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
        for (field, (input, _)) in super::audio_mix::TARGET_FIELDS
            .iter()
            .zip(&controls.targets)
        {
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

    fn upscale_form(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, bool) {
        use super::upscale::{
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
        let shared = self.core.shared_defaults_editor().is_some();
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
                    if enabled {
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
                    if choice.is_custom() || shared {
                        button
                    } else {
                        let (values, error) = sizing_preview(media, choice, None);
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
                .upscale_controls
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
                            .upscale_controls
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
                self.upscale_controls = Some(UpscaleControls {
                    session,
                    values,
                    inputs,
                    _subscriptions: subscriptions,
                    _observations: observations,
                });
            }
            let controls = self
                .upscale_controls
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
                                    field.sync(&controls.values[index], enabled, palette)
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
        let ([source, boundary, output], message) = if shared {
            let (width, height) = target.boundary();
            let error = text_error.map(str::to_owned).or_else(|| {
                ::media::upscale::sizing::validate_target_boundary(target)
                    .err()
                    .map(|error| error.to_string())
            });
            (
                [
                    String::new(),
                    format!("{width} × {height} px"),
                    String::new(),
                ],
                error,
            )
        } else {
            sizing_preview(media, target, text_error)
        };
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
                        .filter(|(label, _)| !shared || *label == "Target boundary")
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
        use super::upscale::{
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
        let Some(capabilities) = self.core.discovery().upscale_capabilities() else {
            return (div(), false);
        };
        const CODECS: [VideoCodec; 2] = [VideoCodec::H264, VideoCodec::H265];
        const ENCODERS: [VideoEncoderSelection; 3] = [
            VideoEncoderSelection::Auto,
            VideoEncoderSelection::NvidiaNvenc,
            VideoEncoderSelection::Cpu,
        ];
        let codec = draft.codec();
        let selection = draft.encoder_selection();
        let shared = self.core.shared_defaults_editor().is_some();
        let domain_ready = if shared {
            sizing_valid
        } else {
            configuration_ready(media, draft, capabilities, sizing_valid)
        };
        let state = if shared {
            app_core::app::upscale::shared_quality(draft, capabilities)
                .map_or(EncodingState::Checking, EncodingState::Ready)
        } else {
            encoding_state(media, draft, capabilities)
        };
        let format_error = if shared {
            None
        } else {
            encoding_format_error(media, codec, selection, &state)
        };
        let enabled = self.operation_editing_enabled();

        let recommendation = if shared {
            None
        } else {
            recommended_encoder(media, codec, capabilities)
        };
        let codec_index = usize::from(codec == VideoCodec::H265);
        let encoder_index = match selection {
            VideoEncoderSelection::Auto => 0,
            VideoEncoderSelection::NvidiaNvenc => 1,
            VideoEncoderSelection::Cpu => 2,
        };
        if self
            .upscale_encoding_controls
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
            self.upscale_encoding_controls = Some(UpscaleEncodingControls {
                session,
                codec,
                encoder,
                _subscriptions: [codec_subscription, encoder_subscription],
            });
        }
        let controls = self
            .upscale_encoding_controls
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
            if self.upscale_quality.as_ref().is_none_or(|field| {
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
                    let Some(field) = root.upscale_quality.as_mut().filter(|field| {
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
                self.upscale_quality = Some(UpscaleQualityControl {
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
                .upscale_quality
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
            self.upscale_quality = None;
            quality = quality.child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child("Unavailable"),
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

    fn arm_frame_deadline(&mut self, deadline: Option<Instant>, cx: &mut Context<Self>) {
        let now = Instant::now();
        if deadline.is_some_and(|deadline| {
            deadline > now
                && self
                    .frame_deadline
                    .as_ref()
                    .is_some_and(|(existing, _)| *existing == deadline)
        }) {
            return;
        }
        self.frame_deadline = deadline.and_then(|deadline| {
            if deadline <= now {
                background::notify(&self.lifecycle.wake);
                return None;
            }
            let timer = cx
                .background_executor()
                .timer(deadline.saturating_duration_since(now));
            let wake = self.lifecycle.wake.clone();
            Some((
                deadline,
                cx.spawn(async move |_, _| {
                    timer.await;
                    background::notify(&wake);
                }),
            ))
        });
    }

    fn resume_frame_position(&mut self, cx: &mut Context<Self>) {
        if self.core.frame_context().is_none() {
            self.frame_controls = None;
            self.frame_deadline = None;
            return;
        }
        if let Some(deadline) = self.core.resume_frame_position(Instant::now()) {
            self.arm_frame_deadline(Some(deadline), cx);
        }
    }

    fn frame_form(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use super::{
            frame_capture::{format_duration, parse_custom_step, scrubber_maximum},
            frame_position::{Scrubbed, Scrubber},
        };
        use ::media::frame_capture::{
            frame_index::{FrameDirection, FrameStep},
            model::FramePosition,
        };
        use ::ui::{
            dropdown::{Dropdown, Selected},
            text_input::{Changed, Settled, TextInput},
        };
        use app_core::app::frame_capture::PositionSettle;
        let Some((media, editor)) = self.core.frame_context() else {
            return div();
        };
        let Some(video) = media.video_streams.first() else {
            return components::centered_state(
                components::StateIcon::Unavailable,
                "No video track",
                "Choose a source with a video track to capture a frame.",
                None,
                palette,
            );
        };
        let session = editor.session_id;
        let text = editor.selection.timestamp_text().to_owned();
        let duration = media.duration;
        let value = editor
            .selection
            .displayed_position()
            .display_timestamp()
            .milliseconds();
        let valid = editor.selection.valid_position(media).is_some();
        let feedback = if valid {
            None
        } else {
            Some(
                match text.parse::<::media::frame_capture::model::FrameTimestamp>() {
                    Ok(timestamp) => ::media::frame_capture::validation::validate_frame_position(
                        FramePosition::from(timestamp),
                        duration,
                    )
                    .err()
                    .map(|error| error.to_string())
                    .unwrap_or_else(|| {
                        "The selected frame is outside the source duration.".to_owned()
                    }),
                    Err(error) => error.to_string(),
                },
            )
        };
        let (width, height) = (
            video.width.unwrap_or(640).max(1),
            video.height.unwrap_or(360).max(1),
        );
        let enabled = self.can_navigate() && !self.core.source_workspace_is_inspecting();
        let stepping = editor.pending_step.is_some();
        let playing = self.core.playback_active();
        let playback_error = editor.playback_error.clone();
        let step_error = editor.step_error.as_ref().map(ToString::to_string);
        const STEPS: [FrameStep; 4] = [
            FrameStep::One,
            FrameStep::Two,
            FrameStep::Five,
            FrameStep::Ten,
        ];
        const STEP_LABELS: [&str; 5] = ["1 frame", "2 frames", "5 frames", "10 frames", "Custom"];
        use components::IconRole;
        let step = editor.selection.step();
        let step_index = STEPS.iter().position(|&choice| choice == step).unwrap_or(4);
        let custom_selected = step_index == 4;
        let custom_text = self
            .frame_controls
            .as_ref()
            .filter(|controls| controls.session == session)
            .map(|controls| controls.custom_text.clone())
            .unwrap_or_else(|| step.count().to_string());
        let custom_valid = !custom_selected || parse_custom_step(&custom_text) == Some(step);
        let tools_ready = self.core.discovery().ready().is_some();
        let step_buttons = [
            (
                "frame-previous-quick",
                Command::PreviousFrames,
                IconRole::JumpBackward,
                FrameDirection::Previous,
                step.tenfold(),
            ),
            (
                "frame-previous",
                Command::PreviousFrame,
                IconRole::Previous,
                FrameDirection::Previous,
                Some(step),
            ),
            (
                "frame-next",
                Command::NextFrame,
                IconRole::Next,
                FrameDirection::Next,
                Some(step),
            ),
            (
                "frame-next-quick",
                Command::NextFrames,
                IconRole::JumpForward,
                FrameDirection::Next,
                step.tenfold(),
            ),
        ]
        .map(|(id, command, icon, direction, amount)| {
            let count = amount.map_or(0, FrameStep::count);
            let description = format!(
                "{} {count} {}",
                match direction {
                    FrameDirection::Previous => "Back",
                    FrameDirection::Next => "Forward",
                },
                if count == 1 { "frame" } else { "frames" }
            );
            let reason = if !enabled || !tools_ready || amount.is_none() {
                Some("Frame navigation unavailable")
            } else if !custom_valid {
                Some("Enter a valid custom step")
            } else if !valid {
                Some("Enter a valid timestamp first")
            } else if !editor.has_source_identity() {
                Some("Source identity unavailable")
            } else if !amount.is_some_and(|amount| editor.can_step(media, direction, amount)) {
                Some(if stepping {
                    "Too many pending jumps"
                } else {
                    match direction {
                        FrameDirection::Previous => "Not enough previous frames",
                        FrameDirection::Next => "Not enough following frames",
                    }
                })
            } else {
                None
            };
            let tooltip = reason.map_or_else(
                || description.clone(),
                |reason| format!("{description}: {reason}"),
            );
            let mut button = Button::new(id, &tooltip, Tone::Standard);
            if let Some(amount) = amount.filter(|_| reason.is_none()) {
                button.state =
                    ActionState::Enabled(self.shortcut_click(command, cx, move |root, _, cx| {
                        if !root.can_navigate()
                            || !root.frame_position_committed(session, cx)
                            || !root.frame_step_matches(session, step, cx)
                        {
                            return;
                        }
                        let wake = root.lifecycle.wake.clone();
                        if root.core.request_frame_step(
                            session,
                            direction,
                            amount,
                            Instant::now(),
                            move || background::notify(&wake),
                        ) {
                            background::notify(&root.lifecycle.wake);
                            cx.notify();
                        }
                    }));
            }
            button
                .render_icon(icon, palette, window)
                .aria_label(description)
                .aria_description(tooltip)
        });
        let [previous_quick, previous, next, next_quick] = step_buttons;
        if self
            .frame_controls
            .as_ref()
            .is_none_or(|controls| controls.session != session)
        {
            let input = cx.new(|cx| {
                TextInput::new_settled_text(text.clone(), "Current timestamp", window, cx)
            });
            let scrubber = cx.new(|cx| Scrubber::new(window, cx));
            let step = cx.new(|cx| Dropdown::new("Frame step", &STEP_LABELS, step_index, cx));
            let custom_step = cx.new(|cx| {
                TextInput::new_labeled(custom_text.clone(), "Custom frame step (1–100)", cx)
            });
            let step_changed = cx.subscribe(&step, move |root, _, choice: &Selected, cx| {
                let next = STEPS.get(choice.0).copied().or_else(|| {
                    (choice.0 == 4).then(|| {
                        root.frame_controls
                            .as_ref()
                            .and_then(|controls| parse_custom_step(&controls.custom_text))
                            .unwrap_or_else(|| FrameStep::custom(1).expect("valid default step"))
                    })
                });
                if let Some(next) = next
                    && root.can_navigate()
                    && root.core.select_frame_step(session, next)
                {
                    if matches!(next, FrameStep::Custom(_))
                        && let Some(controls) = root
                            .frame_controls
                            .as_mut()
                            .filter(|controls| controls.session == session)
                    {
                        controls.custom_text = next.count().to_string();
                    }
                    cx.notify();
                }
            });
            let custom_changed =
                cx.subscribe(&custom_step, move |root, _, change: &Changed, cx| {
                    if !root.can_navigate()
                        || !root.core.frame_context().is_some_and(|(_, editor)| {
                            editor.session_id == session
                                && matches!(editor.selection.step(), FrameStep::Custom(_))
                                && editor.pending_step.is_none()
                        })
                    {
                        return;
                    }
                    if let Some(controls) = root
                        .frame_controls
                        .as_mut()
                        .filter(|controls| controls.session == session)
                    {
                        controls.custom_text = change.0.clone();
                    }
                    if let Some(step) = parse_custom_step(&change.0) {
                        root.core.select_frame_step(session, step);
                    }
                    cx.notify();
                });
            let custom_observation = cx.observe(&custom_step, |_, _, cx| cx.notify());
            let changed = cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                if root.can_navigate()
                    && root
                        .core
                        .frame_context()
                        .is_some_and(|(_, editor)| editor.session_id == session)
                {
                    let deadline = root.core.edit_frame_position(
                        session,
                        Some(change.0.clone()),
                        None,
                        PositionSettle::Debounced,
                        Instant::now(),
                    );
                    root.arm_frame_deadline(deadline, cx);
                    cx.notify();
                }
            });
            let settled = cx.subscribe(&input, move |root, _, _: &Settled, cx| {
                if root.can_navigate()
                    && root
                        .core
                        .frame_context()
                        .is_some_and(|(_, editor)| editor.session_id == session)
                {
                    let deadline = root.core.edit_frame_position(
                        session,
                        None,
                        None,
                        PositionSettle::Immediate,
                        Instant::now(),
                    );
                    root.arm_frame_deadline(deadline, cx);
                    cx.notify();
                }
            });
            let scrubbed = cx.subscribe(&scrubber, move |root, _, change: &Scrubbed, cx| {
                if root.can_navigate()
                    && root
                        .core
                        .frame_context()
                        .is_some_and(|(_, editor)| editor.session_id == session)
                {
                    let deadline = root.core.edit_frame_position(
                        session,
                        None,
                        Some(change.0),
                        change.1,
                        Instant::now(),
                    );
                    root.arm_frame_deadline(deadline, cx);
                    cx.notify();
                }
            });
            let observation = cx.observe(&input, |_, _, cx| cx.notify());
            self.frame_controls = Some(FramePositionControls {
                session,
                input,
                scrubber,
                step,
                custom_step,
                custom_text,
                _subscriptions: [
                    changed,
                    settled,
                    scrubbed,
                    step_changed,
                    observation,
                    custom_changed,
                    custom_observation,
                ],
            });
        }
        let controls = self
            .frame_controls
            .as_ref()
            .expect("frame controls initialized");
        controls.input.update(cx, |input, _| {
            input.sync(&text, enabled && !playing, palette)
        });
        controls.step.update(cx, |dropdown, cx| {
            dropdown.sync(step_index, enabled && tools_ready && !stepping, palette, cx)
        });
        controls.custom_step.update(cx, |input, _| {
            input.sync(
                &controls.custom_text,
                enabled && tools_ready && !stepping && custom_selected,
                palette,
            )
        });
        let playback_label = if playing {
            "Pause playback"
        } else if self.core.frame_playback_allowed(session)
            && enabled
            && self.frame_position_committed(session, cx)
        {
            "Play from selected frame"
        } else if stepping {
            "Play: wait for frame navigation"
        } else if !valid {
            "Play: enter a valid timestamp first"
        } else {
            "Play: playback unavailable"
        };
        let mut play = Button::new("frame-play", playback_label, Tone::Standard);
        if enabled
            && (playing
                || (self.core.frame_playback_allowed(session)
                    && self.frame_position_committed(session, cx)))
        {
            play.state = ActionState::Enabled(self.shortcut_click(
                Command::PlayPause,
                cx,
                move |root, _, cx| {
                    if root.can_navigate()
                        && (root.core.playback_active()
                            || root.frame_position_committed(session, cx))
                    {
                        let wake = root.lifecycle.wake.clone();
                        if root
                            .core
                            .toggle_frame_playback(session, Instant::now(), move || {
                                background::notify(&wake)
                            })
                        {
                            background::notify(&root.lifecycle.wake);
                            cx.notify();
                        }
                    }
                },
            ));
        }
        let play = play.render_icon(
            if playing {
                IconRole::Pause
            } else {
                IconRole::Play
            },
            palette,
            window,
        );
        let maximum = duration.and_then(scrubber_maximum).unwrap_or(0);
        controls.scrubber.update(cx, |scrubber, _| {
            scrubber.sync(value, maximum, enabled, palette)
        });
        // Reserve source geometry independently of the accepted image dimensions.
        let preview_width = (f32::from(shell::content_width(window)) / ::ui::design::zoom_scale()
            - M.related)
            .max(1.);
        let preview_size =
            super::layout::live_preview_size(preview_width, [width as usize, height as usize]);
        let busy = if self.core.copy_active() {
            Some(
                if editor.copy_status == app_core::app::frame_capture::FrameCopyStatus::Copying {
                    "Copying frame"
                } else {
                    "Finishing clipboard work"
                },
            )
        } else if editor.preview.retained_image().is_none() && stepping {
            Some("Seeking frame")
        } else if editor.preview.retained_image().is_none() && playing {
            Some("Starting playback")
        } else if super::frame_preview::loading(&editor.preview) {
            Some("Seeking frame")
        } else {
            None
        };
        let [minimum_width, minimum_height] = super::layout::FRAME_PREVIEW_MIN_STAGE_SIZE;
        let preview = self.frame_preview.render(
            &editor.preview,
            editor.selection.valid_position(media),
            [
                preview_size[0].max(minimum_width).min(preview_width),
                preview_size[1].max(minimum_height),
            ],
            super::frame_preview::view::PreviewOverlay {
                dimensions: video.width.zip(video.height),
                busy,
            },
            palette,
        );
        // Equal flexible side columns center transport controls at wide widths. At narrow
        // widths the three groups reflow as separate rows instead of clipping the timestamp.
        let transport_width = preview_width.min(super::layout::FRAME_TRANSPORT_MAX_WIDTH);
        let timestamp_width = ui_px(super::layout::FRAME_POSITION_EDITOR_WIDTH).max(
            components::text_width(window.text_system(), TextRole::Control, "00:00:00.000")
                + ui_px(2. * (M.compact + M.rule)),
        );
        let duration_label = duration.map_or_else(
            || "Duration unknown".to_owned(),
            |duration| format!("/ {}", format_duration(duration)),
        );
        let time_width = timestamp_width
            + ui_px(M.compact)
            + components::text_width(window.text_system(), TextRole::Control, &duration_label);
        let control_height = components::control_height();
        let mut step_button = Button::new(
            "measure-frame-step",
            STEP_LABELS[step_index],
            Tone::Standard,
        );
        step_button.alternate_labels = &STEP_LABELS;
        let step_width = step_button.measured_width(window)
            + ui_px(M.icon_size + M.tight)
            + components::text_width(window.text_system(), TextRole::Secondary, "Step")
            + ui_px(M.compact)
            + if custom_selected {
                ui_px(64. + M.compact)
            } else {
                ui_px(0.)
            };
        let wide = transport_width >= super::layout::FRAME_TRANSPORT_INLINE_MIN_WIDTH
            && ui_px(transport_width)
                >= 2. * time_width.max(step_width) + 5. * control_height + ui_px(6. * M.compact);
        let time = div()
            .flex()
            .when(!wide, |row| row.flex_wrap().justify_center().max_w_full())
            .items_center()
            .gap(ui_px(M.compact))
            .flex_shrink_0()
            .when(wide, |row| row.flex_1().min_w_0())
            .child(
                div()
                    .w(timestamp_width)
                    .flex_shrink_0()
                    .child(controls.input.clone()),
            )
            .child(
                TextRole::Control
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .whitespace_nowrap()
                    .child(duration_label),
            );
        let transport = div()
            .flex()
            .when(!wide, |row| row.flex_wrap().max_w_full())
            .items_center()
            .justify_center()
            .gap(ui_px(M.compact))
            .flex_shrink_0()
            .child(previous_quick)
            .child(previous)
            .child(play)
            .child(next)
            .child(next_quick);
        let selector = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(ui_px(M.compact))
            .flex_shrink_0()
            .when(!wide, |row| row.flex_wrap().justify_center().max_w_full())
            .when(wide, |row| row.flex_1().min_w_0())
            .child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child("Step"),
            )
            .child(controls.step.clone())
            .children(custom_selected.then(|| {
                div()
                    .w(ui_px(64.))
                    .flex_shrink_0()
                    .child(controls.custom_step.clone())
            }));
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(preview)
            .child(
                div().flex().justify_center().w_full().child(
                    div()
                        .w_full()
                        .max_w(ui_px(super::layout::FRAME_TRANSPORT_MAX_WIDTH))
                        .flex()
                        .flex_col()
                        .gap(ui_px(M.compact))
                        .children((maximum > 0).then(|| controls.scrubber.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .when(!wide, |row| row.flex_col().justify_center())
                                .gap(ui_px(M.compact))
                                .child(time)
                                .child(transport)
                                .child(selector),
                        ),
                ),
            )
            .children(feedback.map(|message| components::inline_message(message, palette)))
            .children((!custom_valid).then(|| {
                components::inline_message(
                    "Enter a whole-number step from 1 to 100 frames.",
                    palette,
                )
            }))
            .children(playback_error.map(|error| {
                components::inline_message(format!("Playback stopped: {error}"), palette)
            }))
            .children(step_error.map(|error| {
                components::inline_message(
                    format!("Could not step: {error}. Try a smaller step or seek manually."),
                    palette,
                )
            }))
            .child(components::separator(palette))
    }

    fn frame_step_matches(
        &self,
        session: u64,
        expected: ::media::frame_capture::frame_index::FrameStep,
        cx: &App,
    ) -> bool {
        use ::media::frame_capture::frame_index::FrameStep;
        self.core.frame_context().is_some_and(|(_, editor)| {
            editor.session_id == session && editor.selection.step() == expected
        }) && self.frame_controls.as_ref().is_some_and(|controls| {
            controls.session == session
                && (!matches!(expected, FrameStep::Custom(_))
                    || (!controls.custom_step.read(cx).composing()
                        && super::frame_capture::parse_custom_step(&controls.custom_text)
                            == Some(expected)))
        })
    }

    fn operation_format_control(
        &mut self,
        operation: Operation,
        session: u64,
        format_index: usize,
        enabled: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        use ::ui::dropdown::{Dropdown, Selected};
        let labels: &'static [&'static str] = match operation {
            Operation::AudioExtract => &super::audio_extract::FORMAT_OPTIONS,
            Operation::FrameCapture => &["PNG", "JPEG"],
            Operation::Remux | Operation::AudioMix => &["MP4", "MKV"],
            Operation::VideoUpscale => return None,
        };
        if self
            .format_control
            .as_ref()
            .is_none_or(|control| control.session != session || control.operation != operation)
        {
            let format = cx.new(|cx| Dropdown::new("Output format", labels, format_index, cx));
            let format_subscription =
                cx.subscribe(&format, move |root, _, change: &Selected, cx| {
                    if !root.can_navigate()
                        || !root.operation_editing_enabled()
                        || root.operation_session(operation) != Some(session)
                        || root.output_composing(session, cx)
                    {
                        return;
                    }
                    if operation == Operation::AudioExtract {
                        if let Some(&format) = super::audio_extract::FORMATS.get(change.0)
                            && let Some((_, draft)) = root.core.audio_extract_draft_mut(session)
                        {
                            draft.set_format(format);
                            cx.notify();
                        }
                        return;
                    }
                    if operation == Operation::FrameCapture {
                        if let Some(&format) = FRAME_FORMATS.get(change.0)
                            && let Some(draft) = root.core.frame_draft_mut(session)
                        {
                            draft.set_format(format);
                            cx.notify();
                        }
                        return;
                    }
                    let Some(&container) = REMUX_FORMATS.get(change.0) else {
                        return;
                    };
                    match operation {
                        Operation::Remux => {
                            if let Some(draft) = root.core.remux_draft_mut(session) {
                                draft.set_container(container);
                            }
                        }
                        Operation::AudioMix => {
                            root.core.edit_audio_mix(
                                session,
                                app_core::app::audio_mix::MixerAction::Container(
                                    if change.0 == 0 {
                                        ::media::audio_mix::model::OutputContainer::Mp4
                                    } else {
                                        ::media::audio_mix::model::OutputContainer::Mkv
                                    },
                                ),
                            );
                        }
                        _ => return,
                    }
                    cx.notify();
                });
            self.format_control = Some(FormatControl {
                session,
                operation,
                input: format,
                _subscription: format_subscription,
            });
        }
        let format = self.format_control.as_ref()?.input.clone();
        format.update(cx, |format, cx| {
            format.sync(format_index, enabled, palette, cx)
        });
        Some(div().flex_shrink_0().child(format))
    }

    fn finish_batch_edit(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate() {
            return;
        }
        let Some(summary) = self.core.queue_bulk_edit_summary() else {
            return;
        };
        if !apply && self.core.queue_bulk_edit_dirty() {
            self.request_bulk_edit_confirmation(BulkEditConfirmation::Discard, window, cx);
            return;
        }
        if apply && self.core.queue_bulk_edit_requires_confirmation() {
            self.request_bulk_edit_confirmation(BulkEditConfirmation::ReplaceOverrides, window, cx);
            return;
        }
        let done = if apply {
            self.core.save_batch_edit()
        } else {
            self.core.finish_batch_edit()
        };
        if done {
            self.restore_bulk_focus(summary.operation, window, cx);
        }
        cx.notify();
    }

    fn restore_bulk_focus(
        &mut self,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.invalidate_drag();
        self.resume_frame_position(cx);
        let focus = self.queue_ui.bulk_focus(operation);
        window.focus(focus, cx);
    }

    fn request_bulk_edit_confirmation(
        &mut self,
        confirmation: BulkEditConfirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bulk_edit_confirmation.is_some() {
            return;
        }
        self.invalidate_drag();
        self.previous_focus = window.focused(cx);
        self.bulk_edit_confirmation = Some(confirmation);
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    fn resolve_bulk_edit_confirmation(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(confirmation) = self.bulk_edit_confirmation.take() else {
            return;
        };
        let operation = self
            .core
            .queue_bulk_edit_summary()
            .map(|summary| summary.operation);
        let done = if confirmed {
            match confirmation {
                BulkEditConfirmation::Discard => self.core.discard_queue_bulk_edit(),
                BulkEditConfirmation::ReplaceOverrides => {
                    self.core.confirm_queue_bulk_override_replacement()
                        && self.core.save_batch_edit()
                }
            }
        } else {
            if confirmation == BulkEditConfirmation::ReplaceOverrides {
                self.core.set_queue_bulk_replace_overrides(false);
            }
            false
        };
        let previous = self.previous_focus.take();
        let focus = if done {
            operation
                .map(|operation| self.queue_ui.bulk_focus(operation).clone())
                .unwrap_or_else(|| self.queue_ui.back_focus().clone())
        } else {
            previous.unwrap_or_else(|| self.focus.clone())
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    fn bulk_edit_confirmation_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let confirmation = self
            .bulk_edit_confirmation
            .expect("bulk edit confirmation is visible");
        let summary = self.core.queue_bulk_edit_summary();
        let (title, message, keep_label, confirm_label) = match confirmation {
            BulkEditConfirmation::Discard => {
                let total = summary.map_or(0, |summary| summary.total);
                let withdrawn = summary.map_or(0, |summary| summary.withdrawn);
                let message = if withdrawn > 0 {
                    format!(
                        "Discard unapplied shared settings for {total} files? {withdrawn} waiting jobs will remain in Next start."
                    )
                } else {
                    format!(
                        "Discard unapplied shared settings for {total} files? Queue entries remain unchanged."
                    )
                };
                (
                    "Discard bulk changes?",
                    message,
                    "Keep editing",
                    "Discard changes",
                )
            }
            BulkEditConfirmation::ReplaceOverrides => (
                "Replace custom settings?",
                format!(
                    "Replace individually configured settings on {} files? Their per-file settings will be lost.",
                    summary.map_or(0, |summary| summary.overridden)
                ),
                "Keep custom settings",
                "Replace settings",
            ),
        };
        let mut keep = Button::new("bulk-confirm-keep", keep_label, Tone::Standard);
        keep.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
            root.resolve_bulk_edit_confirmation(false, window, cx);
        })));
        let mut confirm = Button::new("bulk-confirm-action", confirm_label, Tone::Destructive);
        confirm.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
            root.resolve_bulk_edit_confirmation(true, window, cx);
        })));
        self.confirmation_modal
            .render(title, &message, keep, confirm, palette, window)
    }

    fn shared_defaults_ready(&self, session: u64, cx: &App) -> bool {
        let Some(edit) = self
            .core
            .shared_defaults_editor()
            .filter(|edit| edit.session_id == session)
        else {
            return false;
        };
        if !self.core.shared_defaults_valid(session) {
            return false;
        }
        match edit.active_operation {
            Operation::VideoUpscale => self.upscale_fields_valid(session, cx),
            Operation::FrameCapture => self
                .shared_timestamp
                .as_ref()
                .is_some_and(|field| field.session == session && !field.input.read(cx).composing()),
            Operation::AudioMix => self.mixer_controls.as_ref().is_some_and(|controls| {
                controls.session == session
                    && controls
                        .shared_gain
                        .as_ref()
                        .is_some_and(|(input, _)| !input.read(cx).composing())
                    && (!edit.audio_mix.normalization_enabled()
                        || controls
                            .targets
                            .iter()
                            .all(|(input, _)| !input.read(cx).composing()))
            }),
            _ => true,
        }
    }

    fn shared_defaults_form(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Div) {
        use ::ui::text_input::{Changed, TextInput};
        let Some(edit) = self.core.shared_defaults_editor() else {
            return (div(), div());
        };
        let bulk_summary = self.core.queue_bulk_edit_summary();
        let session = edit.session_id;
        let operation = edit.active_operation;
        let enabled = self.can_navigate();
        let format_index = match operation {
            Operation::AudioMix => usize::from(
                edit.audio_mix.container() == ::media::audio_mix::model::OutputContainer::Mkv,
            ),
            Operation::Remux => usize::from(edit.remux.container() == MediaContainer::Matroska),
            Operation::AudioExtract => super::audio_extract::FORMATS
                .iter()
                .position(|format| *format == edit.audio_extract.format())
                .expect("supported format"),
            Operation::FrameCapture => {
                usize::from(edit.frame_capture.selection.format() == FRAME_FORMATS[1])
            }
            Operation::VideoUpscale => 0,
        };
        let timestamp = edit.frame_capture.selection.timestamp_text().to_owned();
        let mut body = div().flex().flex_col().gap(ui_px(M.related)).w_full();
        let mut ready = true;
        if let Some(summary) = bulk_summary {
            let applied = if summary.replace_overrides {
                summary.total
            } else {
                summary.total.saturating_sub(summary.overridden)
            };
            let scope = if summary.overridden > 0 && !summary.replace_overrides {
                format!(
                    "{applied} of {} compatible files · {} custom settings preserved · {} moved to Next start · New imports excluded",
                    summary.total, summary.overridden, summary.withdrawn
                )
            } else if summary.overridden > 0 {
                format!(
                    "All {} compatible files · {} custom settings will be replaced · {} moved to Next start · New imports excluded",
                    summary.total, summary.overridden, summary.withdrawn
                )
            } else {
                format!(
                    "{} compatible files captured · {} moved to Next start · New imports and incompatible files excluded",
                    summary.total, summary.withdrawn
                )
            };
            body = body.child(TextRole::Secondary.apply(div().w_full()).child(scope));
            if summary.overridden > 0 {
                let replace = summary.replace_overrides;
                let mut preserve = Button::new(
                    "preserve-bulk-overrides",
                    "Preserve custom settings",
                    Tone::Standard,
                );
                let click = cx.listener(move |root, _, _, cx| {
                    if root.can_navigate() && root.core.set_queue_bulk_replace_overrides(!replace) {
                        cx.notify();
                    }
                });
                preserve.state = if replace {
                    ActionState::Enabled(Box::new(click))
                } else {
                    ActionState::Selected(Box::new(click))
                };
                body = body.child(components::section_header(
                    "Per-file settings",
                    [preserve
                        .render(palette, window)
                        .aria_description(if replace {
                            "Custom per-file settings will be replaced when Apply is confirmed."
                        } else {
                            "Preserve settings configured individually in each source workspace."
                        })],
                ));
                if applied == 0 {
                    body = body.child(components::inline_message(
                        "All selected files have custom settings. Turn off Preserve custom settings to replace them.",
                        palette,
                    ));
                }
            }
        }
        if let Some(error) = edit.error.as_ref() {
            body = body.child(components::inline_message(error.message(), palette));
        }
        match operation {
            Operation::AudioMix => {
                body = body
                    .child(self.shared_mix_track_defaults(palette, window, cx))
                    .child(components::separator(palette))
                    .child(self.mixer_normalization(palette, window, cx))
                    .child(components::separator(palette));
            }
            Operation::AudioExtract => {
                body = body
                    .child(self.shared_extract_track_defaults(palette, window, cx))
                    .child(components::separator(palette));
            }
            Operation::VideoUpscale => {
                let (form, valid) = self.upscale_form(palette, window, cx);
                body = body.child(form);
                ready = valid;
            }
            Operation::FrameCapture => {
                if self
                    .shared_timestamp
                    .as_ref()
                    .is_none_or(|field| field.session != session)
                {
                    let input = cx.new(|cx| {
                        TextInput::new_labeled(timestamp.clone(), "Timestamp (HH:MM:SS.mmm)", cx)
                    });
                    let subscription =
                        cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                            if root.can_navigate()
                                && root
                                    .core
                                    .set_shared_frame_timestamp(session, change.0.clone())
                            {
                                cx.notify();
                            }
                        });
                    let observation = cx.observe(&input, |_, _, cx| cx.notify());
                    self.shared_timestamp = Some(SharedTimestampControl {
                        session,
                        input,
                        _subscription: subscription,
                        _observation: observation,
                    });
                }
                let field = self.shared_timestamp.as_ref().expect("timestamp control");
                field
                    .input
                    .update(cx, |input, _| input.sync(&timestamp, enabled, palette));
                let feedback =
                    match timestamp.parse::<::media::frame_capture::model::FrameTimestamp>() {
                        Ok(value) => ::media::frame_capture::validation::validate_frame_timestamp(
                            value, None,
                        )
                        .err()
                        .map(|error| error.to_string()),
                        Err(error) => Some(error.to_string()),
                    };
                body = body
                    .child(components::section_header("Timestamp (HH:MM:SS.mmm)", []))
                    .child(div().w_full().child(field.input.clone()))
                    .children(feedback.map(|text| components::inline_message(text, palette)))
                    .child(components::separator(palette));
            }
            _ => {}
        }
        if let Some(format) =
            self.operation_format_control(operation, session, format_index, enabled, palette, cx)
        {
            let label = if matches!(operation, Operation::AudioMix | Operation::Remux) {
                "Container"
            } else {
                "Format"
            };
            body = body
                .child(components::section_header(label, []))
                .child(format);
        }
        let mut cancel = Button::new("cancel-batch-defaults", "Cancel", Tone::Standard);
        let apply_label = bulk_summary.map_or_else(
            || super::APPLY_BATCH_DEFAULTS_LABEL.to_owned(),
            |summary| {
                let count = if summary.replace_overrides {
                    summary.total
                } else {
                    summary.total.saturating_sub(summary.overridden)
                };
                format!("Apply to {count} files")
            },
        );
        let mut apply = Button::new("apply-batch-defaults", &apply_label, Tone::Primary);
        if enabled {
            cancel.state = ActionState::Enabled(Box::new(
                cx.listener(|root, _, window, cx| root.finish_batch_edit(false, window, cx)),
            ));
            let bulk_has_targets = bulk_summary.is_none_or(|summary| {
                summary.replace_overrides || summary.total > summary.overridden
            });
            if ready && bulk_has_targets && self.shared_defaults_ready(session, cx) {
                apply.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                        if root.shared_defaults_ready(session, cx) {
                            root.finish_batch_edit(true, window, cx);
                        }
                    })));
            }
        }
        (
            body,
            components::action_bar(
                palette,
                [
                    cancel.render(palette, window),
                    apply.render(palette, window),
                ],
            ),
        )
    }

    fn operation_form(
        &mut self,
        operation: Operation,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Div) {
        use super::{
            audio_mix::audio_mix_ready_feedback,
            output,
            remux::{RemuxPresentation, remux_ready_feedback},
        };
        use ::ui::text_input::{Changed, TextInput};
        use app_core::app::dialogs::OutputDraft;
        let mixer_sections = if operation == Operation::AudioMix {
            Some([
                self.mixer_tracks(palette, window, cx),
                components::separator(palette),
                self.mixer_normalization(palette, window, cx),
                components::separator(palette),
            ])
        } else {
            None
        };
        let extract_sections = (operation == Operation::AudioExtract).then(|| {
            [
                self.extract_tracks(palette, cx),
                components::separator(palette),
            ]
        });
        let (upscale_sections, upscale_ready) = if operation == Operation::VideoUpscale {
            let (body, ready) = self.upscale_form(palette, window, cx);
            (Some(body), ready)
        } else {
            (None, true)
        };
        let frame_sections = if operation == Operation::FrameCapture {
            let has_video = self
                .core
                .frame_context()
                .is_some_and(|(media, _)| !media.video_streams.is_empty());
            let form = self.frame_form(palette, window, cx);
            if !has_video {
                return (form, div());
            }
            Some(form)
        } else {
            None
        };
        let mixer_validation = if operation == Operation::AudioMix {
            self.core.audio_mix_validation()
        } else {
            None
        };
        let snapshot = match operation {
            Operation::Remux => self.core.remux_context().map(|(session, media, draft)| {
                let feedback = draft.validation(media).err().map(|error| {
                    remux_ready_feedback(&error, &RemuxPresentation::new(media))
                        .unwrap_or_else(|| error.to_string())
                });
                (
                    session,
                    usize::from(draft.container() == MediaContainer::Matroska),
                    draft.output_directory().to_path_buf(),
                    draft.output_filename_stem().to_string_lossy().into_owned(),
                    draft.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
            Operation::AudioMix => self.core.audio_mix_context().map(|(session, _, draft)| {
                let feedback = mixer_validation.and_then(Result::err).map(|error| {
                    audio_mix_ready_feedback(&error)
                        .map(str::to_owned)
                        .unwrap_or_else(|| error.to_string())
                });
                (
                    session,
                    usize::from(draft.container() == ::media::audio_mix::model::OutputContainer::Mkv),
                    draft.output_directory().to_path_buf(),
                    draft.output_filename_stem().to_string_lossy().into_owned(),
                    draft.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
            Operation::AudioExtract => self.core.audio_extract_context().map(|(session, media, draft)| {
                let feedback = draft.validation(media).err().map(|error| {
                    super::audio_extract::ready_feedback(&error)
                        .map(str::to_owned)
                        .unwrap_or_else(|| match error {
                            ::media::audio_extract::draft::AudioExtractReadyError::Request(error) => error.to_string(),
                            ::media::audio_extract::draft::AudioExtractReadyError::NoAudioStreams => super::audio_extract::NO_AUDIO_FEEDBACK.to_owned(),
                            ::media::audio_extract::draft::AudioExtractReadyError::TrackRequired => "Select one audio track.".to_owned(),
                        })
                });
                let format = super::audio_extract::FORMATS.iter().position(|format| *format == draft.format()).expect("supported format");
                (
                    session,
                    format,
                    draft.output_directory().to_path_buf(),
                    draft.output_filename_stem().to_string_lossy().into_owned(),
                    draft.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
            Operation::VideoUpscale => self.core.upscale_context().map(|(session, media, draft)| {
                let feedback = self.core.discovery().upscale_capabilities()
                    .and_then(|capabilities| draft.ready_validation(media, capabilities))
                    .and_then(Result::err)
                    .filter(|error| matches!(error, ::media::upscale::validation::UpscaleValidationError::Output(_)))
                    .map(|error| error.to_string());
                (
                    session,
                    0,
                    draft.output_directory().to_path_buf(),
                    draft.output_filename_stem().to_string_lossy().into_owned(),
                    draft.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
            Operation::FrameCapture => self.core.frame_context().map(|(media, editor)| {
                use ::media::frame_capture::draft::FrameCaptureReadyError;
                let feedback = editor.selection.validation(media).err().map(|error| match error {
                    FrameCaptureReadyError::Timestamp(error) => error.to_string(),
                    FrameCaptureReadyError::Request(error) => error.to_string(),
                });
                (
                    editor.session_id,
                    usize::from(editor.selection.format() == FRAME_FORMATS[1]),
                    editor.selection.output_directory().to_path_buf(),
                    editor.selection.output_filename_stem().to_string_lossy().into_owned(),
                    editor.selection.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
        };
        let Some((session, format_index, directory, stem, editable_name, feedback)) = snapshot
        else {
            return (
                components::centered_state(
                    components::StateIcon::Error,
                    "Source unavailable",
                    "Return to file selection or the queue and choose a source.",
                    None,
                    palette,
                ),
                div(),
            );
        };
        let valid = feedback.is_none() && upscale_ready;
        let extract = operation == Operation::AudioExtract;
        let extract_extensions = super::audio_extract::FORMATS
            .map(::media::audio_extract::model::AudioExtractFormat::extension);
        let video_extensions = REMUX_FORMATS.map(MediaContainer::extension);
        let extensions: &[&str] = if extract {
            &extract_extensions
        } else if operation == Operation::FrameCapture {
            &["png", "jpg"]
        } else if operation == Operation::VideoUpscale {
            &["mp4"]
        } else {
            &video_extensions
        };
        let extension = extensions[format_index];
        let enabled = self.operation_editing_enabled() && self.core.discovery().ready().is_some();
        if self
            .output_controls
            .as_ref()
            .is_none_or(|field| field.session != session || field.operation != operation)
        {
            let input = cx.new(|cx| TextInput::new_labeled(stem.clone(), "Filename stem", cx));
            let subscription = cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                if !root.operation_editing_enabled() {
                    return;
                }
                match operation {
                    Operation::Remux => {
                        if let Some(draft) = root.core.remux_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                    Operation::AudioMix => {
                        if let Some((_, draft)) = root.core.audio_mix_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                    Operation::AudioExtract => {
                        if let Some((_, draft)) = root.core.audio_extract_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                    Operation::VideoUpscale => {
                        if let Some((_, draft)) = root.core.upscale_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                    Operation::FrameCapture => {
                        if let Some(draft) = root.core.frame_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                }
                cx.notify();
            });
            // Composition can change action readiness even before the typed value changes.
            let observation = cx.observe(&input, |_, _, cx| cx.notify());
            self.output_controls = Some(OutputControls {
                operation,
                session,
                input,
                _subscription: subscription,
                _observation: observation,
            });
        }
        let input = self
            .output_controls
            .as_ref()
            .expect("filename for current session")
            .input
            .clone();
        input.update(cx, |input, _| {
            input.sync(&stem, enabled && editable_name, palette)
        });
        let composing = input.read(cx).composing();
        let actions_enabled = enabled && !composing;
        let format = self.operation_format_control(
            operation,
            session,
            format_index,
            actions_enabled,
            palette,
            cx,
        );
        let mut browse = Button::new("browse-output", "Browse", Tone::Standard);
        browse.alternate_labels = &["Browse"];
        if self.intake.is_pending() && self.intake.is_browsing_output() {
            browse.state = ActionState::Busy;
        } else if actions_enabled {
            browse.state =
                ActionState::Enabled(Box::new(cx.listener(move |root, event, window, cx| {
                    if !root.operation_editing_enabled() {
                        return;
                    }
                    if root.output_composing(session, cx) {
                        return;
                    }
                    let request = match operation {
                        Operation::Remux => root
                            .core
                            .remux_context()
                            .filter(|context| context.0 == session)
                            .map(|(id, _, draft)| OutputDraft::Remux(draft).request(id)),
                        Operation::AudioMix => root
                            .core
                            .audio_mix_context()
                            .filter(|context| context.0 == session)
                            .map(|(id, _, draft)| OutputDraft::AudioMix(draft).request(id)),
                        Operation::AudioExtract => root
                            .core
                            .audio_extract_context()
                            .filter(|context| context.0 == session)
                            .map(|(id, _, draft)| OutputDraft::AudioExtract(draft).request(id)),
                        Operation::VideoUpscale => root
                            .core
                            .upscale_context()
                            .filter(|context| context.0 == session)
                            .map(|(id, _, draft)| OutputDraft::Upscale(draft).request(id)),
                        Operation::FrameCapture => root
                            .core
                            .frame_context()
                            .filter(|(_, editor)| editor.session_id == session)
                            .map(|(_, editor)| {
                                OutputDraft::FrameCapture(&editor.selection).request(session)
                            }),
                    };
                    let Some(request) = request else {
                        return;
                    };
                    // Keep keyboard traversal intact, but do not restore a mouse
                    // activation to a focused Browse button after the native dialog.
                    let focus = if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                        &root.browse_focus
                    } else {
                        &root.focus
                    };
                    window.focus(focus, cx);
                    root.start_file_dialog(request, window, cx);
                })));
        }
        let browse_enabled = matches!(&browse.state, ActionState::Enabled(_));
        let browse = browse
            .render(palette, window)
            .when(browse_enabled, |button| {
                button.track_focus(&self.browse_focus)
            });
        let error = self
            .core
            .operation_action_error()
            .filter(|(owner, _)| *owner == operation)
            .map(|(_, error)| error);
        let body = div()
            .flex()
            .flex_col()
            .gap(ui_px(M.related))
            .w_full()
            .min_w_0()
            .children(mixer_sections.into_iter().flatten())
            .children(extract_sections.into_iter().flatten())
            .children(upscale_sections)
            .children(frame_sections)
            .child(
                output::OutputRow {
                    format,
                    filename: input,
                    extension,
                    extensions,
                    directory: &directory,
                    browse,
                }
                .render(palette, window),
            )
            .children((!editable_name).then(|| {
                components::inline_message(
                    "This filename cannot be represented as text. Use Browse to choose a new name.",
                    palette,
                )
            }))
            .children(
                feedback
                    .filter(|_| {
                        operation != Operation::FrameCapture
                            || self.core.frame_context().is_some_and(|(media, editor)| {
                                editor.selection.valid_position(media).is_some()
                            })
                    })
                    .map(|text| components::inline_message(text, palette)),
            )
            .children(error.map(|error| {
                components::inline_message(
                    format!(
                        "{} {} {}",
                        error.message(),
                        error.guidance().unwrap_or_default(),
                        error.diagnostic().unwrap_or_default()
                    ),
                    palette,
                )
            }))
            .children(
                self.core
                    .queue_action_error()
                    .map(|error| components::inline_message(error.clone(), palette)),
            );
        let ready = actions_enabled
            && valid
            && (operation != Operation::VideoUpscale || self.upscale_fields_valid(session, cx))
            && (operation != Operation::FrameCapture || self.frame_fields_ready(session, cx));
        let mut actions = Vec::new();
        if operation == Operation::FrameCapture {
            use app_core::app::frame_capture::FrameCopyStatus;
            let status = self
                .core
                .frame_context()
                .map(|(_, editor)| editor.copy_status)
                .unwrap_or_default();
            let mut copy = Button::new(
                "copy-frame",
                if status == FrameCopyStatus::Copied {
                    "Copied"
                } else {
                    "Copy frame"
                },
                Tone::Standard,
            );
            copy.alternate_labels = &["Copy frame", "Copied"];
            if !self.core.copy_active()
                && self.can_navigate()
                && !self.core.source_workspace_is_inspecting()
                && self.frame_position_committed(session, cx)
                && self.core.frame_copy_allowed(session)
            {
                copy.state = ActionState::Enabled(self.shortcut_click(
                    Command::CopyFrame,
                    cx,
                    move |root, _, cx| {
                        if root.can_navigate() && root.frame_position_committed(session, cx) {
                            let wake = root.lifecycle.wake.clone();
                            root.core.start_frame_copy(
                                session,
                                ::media::media::process::MediaProcessWake::new(move |_| {
                                    background::notify(&wake)
                                }),
                            );
                            cx.notify();
                        }
                    },
                ));
            }
            actions.push(
                copy.render_leading_icon(components::IconRole::Copy, palette, window)
                    .aria_label("Copy frame")
                    .when(status == FrameCopyStatus::Copied, |button| {
                        button.aria_description("Copied")
                    }),
            );
        }
        if self.core.source_workspace_entry_id().is_some()
            && self.core.source_workspace_is_editable()
            && self.core.queue().scheduler().can_edit()
        {
            let blocker = self.core.start_blocker();
            let mut start = Button::new("start-processing", self.core.start_label(), Tone::Primary);
            start.alternate_labels = &["Start processing", "Start queue"];
            if ready && blocker.is_none() {
                start.state = ActionState::Enabled(self.shortcut_click(
                    Command::Start,
                    cx,
                    move |root, window, cx| {
                        root.start_source_workspace(operation, session, window, cx)
                    },
                ));
            }
            let start = start.render(palette, window);
            let tooltip = if !ready {
                Some("Complete the operation settings before processing.".to_owned())
            } else {
                blocker
            };
            actions.push(if let Some(tooltip) = tooltip {
                components::with_tooltip(start, tooltip, palette)
            } else {
                start
            });
        }
        (body, components::action_bar(palette, actions))
    }

    fn upscale_fields_valid(&self, session: u64, cx: &App) -> bool {
        use super::upscale::{parse_custom_dimensions, parse_quality};
        let Some((id, media, draft)) = self.core.upscale_context() else {
            return false;
        };
        if id != session {
            return false;
        }
        if draft.target().is_custom()
            && !self.upscale_controls.as_ref().is_some_and(|controls| {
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
        let shared = self.core.shared_defaults_editor().is_some();
        let encoder = if shared {
            app_core::app::upscale::shared_quality(draft, capabilities)
        } else {
            draft
                .request_for_capabilities(media, capabilities)
                .and_then(|request| request.resolve_video_encoder().ok())
        };
        let Some(encoder) = encoder else {
            return shared;
        };
        self.upscale_quality.as_ref().is_some_and(|field| {
            field.session == session
                && field.codec == draft.codec()
                && field.backend == encoder.backend
                && parse_quality(field.backend, &field.value) == Some(encoder.quality)
                && !field.input.read(cx).composing()
        })
    }

    fn frame_position_committed(&self, session: u64, cx: &App) -> bool {
        self.frame_controls.as_ref().is_some_and(|controls| {
            controls.session == session && !controls.input.read(cx).composing()
        })
    }

    fn frame_fields_ready(&self, session: u64, cx: &App) -> bool {
        self.frame_position_committed(session, cx)
            && self.core.frame_context().is_some_and(|(media, editor)| {
                editor.session_id == session
                    && !self.core.playback_active()
                    && editor.pending_step.is_none()
                    && editor.selection.can_capture(media)
            })
    }

    fn output_composing(&self, session: u64, cx: &App) -> bool {
        self.output_controls
            .as_ref()
            .is_some_and(|field| field.session == session && field.input.read(cx).composing())
    }

    fn start_source_workspace(
        &mut self,
        operation: Operation,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || self.core.source_workspace_entry_id().is_none()
            || !self.core.source_workspace_is_editable()
            || self.operation_session(operation) != Some(session)
            || self.output_composing(session, cx)
            || (operation == Operation::VideoUpscale && !self.upscale_fields_valid(session, cx))
            || (operation == Operation::FrameCapture && !self.frame_fields_ready(session, cx))
        {
            return;
        }
        let progress = &mut self.lifecycle.progress_wake;
        if matches!(
            self.core
                .queue_action(QueueAction::Start, || progress.begin()),
            QueueEffect::Handled(true)
        ) {
            let queue_action_error = self.core.queue_action_error_mut().take();
            if self.core.enter_queue() {
                *self.core.queue_action_error_mut() = queue_action_error;
                self.invalidate_drag();
                self.resume_frame_position(cx);
                window.focus(self.queue_ui.back_focus(), cx);
            } else {
                *self.core.queue_action_error_mut() = queue_action_error;
            }
        }
        cx.notify();
    }

    fn render_operation_button(
        &self,
        button: Button<'_>,
        operation: Operation,
        palette: Palette,
        window: &Window,
    ) -> gpui::Stateful<gpui::Div> {
        if self.core.settings().interface.show_operation_icons {
            button.render_leading_icon(
                super::operation_icons::operation_icon(operation),
                palette,
                window,
            )
        } else {
            button.render(palette, window)
        }
    }
}

impl Render for ApolloRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare_shell();
        self.release_window_backdrop_after_frame(window, cx);
        let (palette, opacity) = self.resolved_appearance(window);
        let accepted = if self.core.is_closing() || self.core.discovery().ready().is_none() {
            None
        } else {
            self.core.frame_context().and_then(|(_, editor)| {
                editor
                    .preview
                    .retained_image()
                    .map(|(_, image)| (editor.session_id, image))
            })
        };
        self.frame_preview.sync(accepted, window);
        if self
            .output_controls
            .as_ref()
            .is_some_and(|field| self.operation_session(field.operation) != Some(field.session))
        {
            self.output_controls = None;
        }
        if self
            .format_control
            .as_ref()
            .is_some_and(|field| self.operation_session(field.operation) != Some(field.session))
        {
            self.format_control = None;
        }
        if self.shared_timestamp.as_ref().is_some_and(|field| {
            self.core
                .shared_defaults_editor()
                .is_none_or(|edit| edit.session_id != field.session)
        }) {
            self.shared_timestamp = None;
        }
        if self.mixer_controls.as_ref().is_some_and(|controls| {
            self.core.audio_mix_context().map(|context| context.0) != Some(controls.session)
        }) {
            self.mixer_controls = None;
        }
        if self.upscale_controls.as_ref().is_some_and(|controls| {
            self.core.source_workspace_session_id() != Some(controls.session)
                && self.core.upscale_context().map(|context| context.0) != Some(controls.session)
        }) {
            self.upscale_controls = None;
        }
        if self
            .upscale_encoding_controls
            .as_ref()
            .is_some_and(|controls| {
                self.core.upscale_context().map(|context| context.0) != Some(controls.session)
            })
        {
            self.upscale_encoding_controls = None;
        }
        if self.upscale_quality.as_ref().is_some_and(|field| {
            self.core.source_workspace_session_id() != Some(field.session)
                && self.core.upscale_context().map(|context| context.0) != Some(field.session)
        }) {
            self.upscale_quality = None;
        }
        self.reset_drop_if_inactive(cx);
        let has_source = matches!(
            self.core.navigation(),
            NavigationState::SourceWorkspace { .. }
        );
        let queue_count = self.core.unfinished_work_count();
        let queue_label = super::queue_count_label(queue_count);
        let mut queue = Button::new("queue", &queue_label, Tone::Standard);
        queue.alternate_labels = &["Queue", "Queue (99)"];
        if self.can_navigate() {
            queue.state = ActionState::Enabled(self.shortcut_click(
                Command::OpenQueue,
                cx,
                |root, window, cx| root.navigate(Application::enter_queue, window, cx),
            ));
        }
        let mut back = Button::new("shell-back", "Back", Tone::Quiet);
        if self.can_navigate() {
            back.state = ActionState::Enabled(self.shortcut_click(
                Command::Back,
                cx,
                |root, window, cx| root.back(window, cx),
            ));
        }
        let route = self.core.navigation();
        self.close_inactive_settings_controls(route, cx);
        let landing = route == NavigationState::NoSource;
        let landing_error = landing
            && landing_content(self.core.discovery().state()) == LandingContent::Ready
            && self.core.source_error().is_some();
        let (header, surface, footer) = match route {
            NavigationState::NoSource => (
                div().flex().justify_center().child(file_intake::wordmark()),
                match landing_content(self.core.discovery().state()) {
                    LandingContent::ToolsUnavailable => self.discovery_view(palette, window, cx),
                    LandingContent::Ready => match self.core.source_error() {
                        Some(error) => components::centered_state(
                            components::StateIcon::Error,
                            "Could not open files",
                            format!(
                                "{} {}",
                                error.message(),
                                error.guidance().unwrap_or_default()
                            ),
                            Some(self.render_open_button(has_source, palette, window, cx)),
                            palette,
                        ),
                        None => file_intake::landing(
                            self.render_open_button(has_source, palette, window, cx),
                            palette,
                        ),
                    },
                },
                div()
                    .flex()
                    .justify_center()
                    .child(queue.render(palette, window)),
            ),
            NavigationState::SourceWorkspace { active_operation } => {
                let close_label = if self.core.source_workspace_return_to().is_some() {
                    "Back to queue"
                } else {
                    "Back to file selection"
                };
                let selector = components::selector(Operation::ALL.map(|operation| {
                    let mut button =
                        Button::new(operation.label(), operation.label(), Tone::Standard);
                    if self.core.source_workspace_is_editable() {
                        let select = self.shortcut_click(
                            Command::for_operation(operation),
                            cx,
                            move |root, _, cx| root.select_operation(operation, cx),
                        );
                        button.state = if operation == active_operation {
                            ActionState::Selected(select)
                        } else {
                            ActionState::Enabled(select)
                        };
                    }
                    self.render_operation_button(button, operation, palette, window)
                }));
                let identity = if let Some(media) = self.core.source_workspace_media() {
                    let presentation = super::workspace::WorkspacePresentation::with_metadata(
                        media,
                        self.core.settings().interface.show_source_metadata,
                    );
                    shell::header_row(
                        Some(self.render_close_source_button(close_label, palette, window, cx)),
                        presentation.file_name,
                        TextRole::SectionHeading,
                        presentation.metadata,
                        None,
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(ui_px(M.action_gap))
                            .child(self.render_open_button(has_source, palette, window, cx))
                            .child(queue.render(palette, window)),
                        palette,
                    )
                } else if let Some(path) = self.core.source_workspace_path() {
                    let title = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned();
                    let subtitle = self
                        .core
                        .source_workspace_is_inspecting()
                        .then(|| "Checking file".to_owned());
                    shell::header_row(
                        Some(self.render_close_source_button(close_label, palette, window, cx)),
                        title,
                        TextRole::SectionHeading,
                        subtitle,
                        None,
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(ui_px(M.action_gap))
                            .child(self.render_open_button(has_source, palette, window, cx))
                            .child(queue.render(palette, window)),
                        palette,
                    )
                } else {
                    shell::header_row(
                        Some(self.render_close_source_button(close_label, palette, window, cx)),
                        "Source",
                        TextRole::SectionHeading,
                        None,
                        None,
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(ui_px(M.action_gap))
                            .child(self.render_open_button(has_source, palette, window, cx))
                            .child(queue.render(palette, window)),
                        palette,
                    )
                };
                let header = shell::header(identity, Some(selector), palette);
                if self.core.source_workspace_is_inspecting() {
                    (
                        header,
                        components::centered_spinner("source-inspection", "Checking file", palette),
                        div(),
                    )
                } else if let Some(error) = self.core.source_workspace_error() {
                    (
                        header,
                        components::centered_state(
                            components::StateIcon::Error,
                            "Could not inspect file",
                            error,
                            None,
                            palette,
                        ),
                        div(),
                    )
                } else if self.core.source_workspace_media().is_none() {
                    (
                        header,
                        components::centered_state(
                            components::StateIcon::Error,
                            "Source unavailable",
                            "Return to file selection or the queue and choose a source.",
                            None,
                            palette,
                        ),
                        div(),
                    )
                } else if self.core.discovery().ready().is_some() {
                    let (body, actions) =
                        self.operation_form(active_operation, palette, window, cx);
                    (header, body, actions)
                } else {
                    (header, self.discovery_view(palette, window, cx), div())
                }
            }
            NavigationState::Queue { .. } => self.render_queue(back, palette, window, cx),
            NavigationState::Settings { .. } => (
                self.settings_header(
                    back.render_icon(components::IconRole::Back, palette, window),
                    palette,
                ),
                self.render_settings_page(palette, window, cx),
                div(),
            ),
            NavigationState::BatchEdit => {
                let summary = self.core.queue_bulk_edit_summary();
                let header = shell::header(
                    shell::header_row(
                        Some(back.render_icon(components::IconRole::Back, palette, window)),
                        "Edit all",
                        TextRole::PageTitle,
                        summary.map(|summary| {
                            format!(
                                "{} compatible files · {}",
                                summary.total,
                                summary.operation.label()
                            )
                        }),
                        None,
                        div(),
                        palette,
                    ),
                    summary
                        .map(|summary| div().child(components::heading(summary.operation.label()))),
                    palette,
                );
                let (body, actions) = self.shared_defaults_form(palette, window, cx);
                (header, body, actions)
            }
        };
        let scheduler = self.core.queue().scheduler();
        let progress = queue_progress_state(
            scheduler.run_state(),
            scheduler.is_running(),
            scheduler.cancellation_pending(),
            scheduler
                .active_progress()
                .and_then(|progress| progress.fraction),
        );
        // Queue owns its actions and progress in the header and job sections.
        // Settings needs no footer when the queue is idle.
        let footer = if matches!(route, NavigationState::Queue { .. })
            || (matches!(route, NavigationState::Settings { .. })
                && progress == ProgressState::Idle)
        {
            None
        } else {
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(ui_px(M.tight))
                    .child(components::progress("queue-progress", progress, palette))
                    .child(footer),
            )
        };
        let body = if matches!(self.lifecycle.exit, ExitState::Open | ExitState::Confirming) {
            let surface = div()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .gap(ui_px(M.related))
                // Centered states grow to fill the body; ready forms and inline
                // feedback retain their intrinsic height in the scroll region.
                .child(surface)
                .children(
                    ((!landing_error && landing)
                        || has_source
                        || matches!(route, NavigationState::Queue { .. }))
                    .then_some(self.core.source_error())
                    .flatten()
                    .map(|error| {
                        let message = format!(
                            "{} {}",
                            error.message(),
                            error.guidance().unwrap_or_default()
                        );
                        components::inline_message(message, palette)
                    }),
                )
                .children(self.settings_feedback(palette, window, cx));
            let entrance = self.shell_state.entrance.sample(
                SurfaceKey::current(&self.core),
                Instant::now(),
                ::ui::design::effective_motion().surface_ms,
            );
            if entrance.running {
                window.request_animation_frame();
            }
            let overlay = matches!(route, NavigationState::Settings { .. })
                .then(|| self.settings_tabs(palette, window, cx));
            shell::page(
                header,
                surface,
                footer,
                match route {
                    NavigationState::Settings { .. } => {
                        self.settings_ui.settings_whole_page_scroll.clone()
                    }
                    _ => self.whole_page_scroll.clone(),
                },
                match route {
                    NavigationState::Settings { .. } => &self.settings_ui.settings_scroll,
                    _ => &self.page_scroll,
                },
                entrance,
                overlay,
            )
        } else {
            self.shell_state.entrance.settle();
            div()
                .id("exit-page")
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .overflow_y_scroll()
                .child(
                    shell::content_column()
                        .min_h_full()
                        .flex_shrink_0()
                        .justify_center()
                        .child(self.exit_view(palette, window, cx)),
                )
        };

        // Settings can cover Queue and its retained shell; editors must still
        // be left through their own Back/Cancel action.
        let settings = if self.can_navigate()
            && matches!(
                route,
                NavigationState::NoSource
                    | NavigationState::SourceWorkspace { .. }
                    | NavigationState::Queue { .. }
            ) {
            ActionState::Enabled(
                self.shortcut_click(Command::Settings, cx, |root, window, cx| {
                    root.navigate(Application::enter_settings, window, cx)
                }),
            )
        } else {
            ActionState::Disabled
        };
        self.register_settings_back(route);
        let queue_drop_target = matches!(route, NavigationState::Queue { .. });
        let valid_drag = self.valid_drop();
        let root = TextRole::Body
            .apply(div())
            .id("apollo-root")
            .tab_group()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgba(palette.workspace_background(opacity)))
            .text_color(rgba(palette.foreground))
            .capture_key_down(cx.listener(|root, event: &gpui::KeyDownEvent, window, cx| {
                root.capture_shell_key_down(event, window, cx);
            }))
            .capture_key_up(cx.listener(|root, event: &gpui::KeyUpEvent, _, cx| {
                root.capture_shell_key_up(event, cx);
            }))
            .on_key_down(cx.listener(|root, event: &gpui::KeyDownEvent, window, cx| {
                root.handle_shell_key_down(event, window, cx);
            }))
            .when(!window.is_fullscreen(), |root| {
                root.child(title_bar::render(palette, window, settings))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(body)
                    .when(queue_drop_target, |surface| {
                        surface
                            .on_drop(cx.listener(|root, paths: &ExternalPaths, window, cx| {
                                root.accept_drop(paths, window, cx);
                            }))
                            .when(valid_drag, |surface| {
                                // Absolute feedback does not change the viewport or row geometry.
                                surface.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                        .border(px(M.rule))
                                        .border_color(gpui::transparent_black())
                                        .drag_over::<ExternalPaths>(move |style, _, _, _| {
                                            style.border_color(rgba(palette.border()))
                                        }),
                                )
                            })
                    })
                    .children(if self.lifecycle.exit == ExitState::Confirming {
                        Some(self.exit_confirmation_view(palette, window, cx))
                    } else if self.bulk_edit_confirmation.is_some() {
                        Some(self.bulk_edit_confirmation_view(palette, window, cx))
                    } else if self.queue_ui.has_removal() {
                        Some(self.queue_removal_view(palette, window, cx))
                    } else if self.queue_ui.has_confirmation() {
                        Some(self.queue_confirmation_view(palette, window, cx))
                    } else if let Some(id) = &self.settings_ui.theme_remove_id {
                        Some(self.theme_removal_view(id, palette, window, cx))
                    } else if self.settings_ui.shortcut_edit.is_some() {
                        self.shortcut_edit_view(palette, window, cx)
                    } else {
                        None
                    }),
            )
            .border(px(M.rule))
            .border_color(rgba(palette.chrome_fill()))
            .on_file_drop_exit(cx.listener(|root, _, _, cx| {
                root.drop_exit(cx);
            }))
            .on_drag_move::<ExternalPaths>(cx.listener(
                |root, event: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                    root.observe_drop(event, cx);
                },
            ))
            // Exactly one drop listener per route. The queue surface, rather than
            // its individual rows, owns drops; other routes retain window intake.
            .when(!queue_drop_target, |root| {
                root.on_drop(cx.listener(|root, paths: &ExternalPaths, window, cx| {
                    root.accept_drop(paths, window, cx);
                }))
            });
        if !queue_drop_target && valid_drag {
            root.drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_color(rgba(palette.border()))
            })
        } else {
            root
        }
    }
}

pub async fn open_root(cx: &mut gpui::AsyncApp) -> Result<(), String> {
    let (opening, display_id, work, placement) = cx.update(|cx| {
        ::ui::icons::register_fonts(cx.text_system())?;
        let (settings_file, preferences) = SettingsFile::load(settings::settings_path());
        let window_preferences = preferences.interface.window;
        let remembered = preferences.remembered_window();
        let display = remembered
            .and_then(|saved| {
                cx.displays().into_iter().find(|display| {
                    display
                        .uuid()
                        .is_ok_and(|id| id.to_string() == saved.display)
                })
            })
            .or_else(|| cx.primary_display())
            .ok_or_else(|| "Could not locate a display for Apollo.".to_owned())?;
        let work = display.visible_bounds();
        let display_id = display.id();
        let placement = settings::window::placement(
            window_preferences,
            remembered,
            &display.uuid().map(|id| id.to_string()).unwrap_or_default(),
            work.size.width.as_f32(),
            work.size.height.as_f32(),
            title_bar::HEIGHT,
        );
        let bounds = Bounds {
            origin: gpui::point(
                work.origin.x + px(placement.x),
                work.origin.y + px(placement.y),
            ),
            size: size(px(placement.width), px(placement.height)),
        };
        let min_width = f32::from(settings::window::MIN_WIDTH);
        let min_height = f32::from(settings::window::MIN_HEIGHT);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                display_id: Some(display_id),
                window_background: WindowBackgroundAppearance::Opaque,
                window_min_size: Some(size(
                    px(min_width.min(placement.width)),
                    px((min_height + title_bar::HEIGHT).min(placement.height)),
                )),
                titlebar: Some(TitlebarOptions {
                    title: Some("Apollo".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| ApolloRoot::new(window, cx, settings_file, preferences)),
        );
        Ok::<_, String>((opening, display_id, work, placement))
    })?;
    let handle = opening
        .await
        .map_err(|error| format!("Could not open Apollo's window: {error:#}"))?;
    let (owner, always_on_top) = handle
        .update(cx, |root, window, _| {
            native::set_application_icon(window)?;
            Ok::<_, String>((
                WindowOwner::from_window(window).ok(),
                root.core.settings().interface.window.always_on_top,
            ))
        })
        .map_err(|error| format!("Could not initialize Apollo's window: {error:#}"))??;
    // Native positioning sends synchronous WM_MOVE/WM_SIZE messages. Run outside
    // the current App borrow so GPUI can settle its viewport and bounds observers.
    if let Some(owner) = owner {
        let placement_error = native::fit_startup_window(
            owner,
            u64::from(display_id),
            work.size.width.as_f32(),
            placement,
        )
        .err();
        let topmost_error = if always_on_top {
            native::set_always_on_top(owner, true).err()
        } else {
            None
        };
        let _ = handle.update(cx, |root, window, cx| {
            root.settle_startup_window_preferences(placement_error, topmost_error, window, cx);
        });
    }
    cx.update(|cx| cx.activate(true));
    Ok(())
}

//! Shared queue-backed operation form, output controls, and Start dispatch.

use super::ApolloRoot;
use ::media::media::container::MediaContainer;
use ::ui::{
    components::{self, ActionState, Button, Tone},
    design::{METRICS as M, Palette, ui_px},
};
use app_core::app::{Operation, QueueAction, background, queue::QueueEffect};
use app_core::settings::shortcuts::Command;
use gpui::{App, Context, FocusHandle, Window, div, prelude::*};

pub(super) const FRAME_FORMATS: [::media::frame_capture::model::FrameCaptureFormat; 2] = [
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

pub(super) struct OperationPresentation {
    output_controls: Option<OutputControls>,
    format_control: Option<FormatControl>,
    browse_focus: FocusHandle,
}

impl OperationPresentation {
    pub(super) fn new(cx: &mut Context<ApolloRoot>) -> Self {
        Self {
            output_controls: None,
            format_control: None,
            browse_focus: cx.focus_handle().tab_stop(true).tab_index(0),
        }
    }
}

impl ApolloRoot {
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

    pub(super) fn operation_format_control(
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
            Operation::AudioExtract => &crate::audio_extract::FORMAT_OPTIONS,
            Operation::FrameCapture => &["PNG", "JPEG"],
            Operation::Remux | Operation::AudioMix => &["MP4", "MKV"],
            Operation::VideoUpscale => return None,
        };
        if self
            .operation_ui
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
                        if let Some(&format) = crate::audio_extract::FORMATS.get(change.0)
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
            self.operation_ui.format_control = Some(FormatControl {
                session,
                operation,
                input: format,
                _subscription: format_subscription,
            });
        }
        let format = self.operation_ui.format_control.as_ref()?.input.clone();
        format.update(cx, |format, cx| {
            format.sync(format_index, enabled, palette, cx)
        });
        Some(div().flex_shrink_0().child(format))
    }

    pub(super) fn operation_form(
        &mut self,
        operation: Operation,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Div) {
        use crate::{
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
                    crate::audio_extract::ready_feedback(&error)
                        .map(str::to_owned)
                        .unwrap_or_else(|| match error {
                            ::media::audio_extract::draft::AudioExtractReadyError::Request(error) => error.to_string(),
                            ::media::audio_extract::draft::AudioExtractReadyError::NoAudioStreams => crate::audio_extract::NO_AUDIO_FEEDBACK.to_owned(),
                            ::media::audio_extract::draft::AudioExtractReadyError::TrackRequired => "Select one audio track.".to_owned(),
                        })
                });
                let format = crate::audio_extract::FORMATS.iter().position(|format| *format == draft.format()).expect("supported format");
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
        let extract_extensions = crate::audio_extract::FORMATS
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
            .operation_ui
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
            self.operation_ui.output_controls = Some(OutputControls {
                operation,
                session,
                input,
                _subscription: subscription,
                _observation: observation,
            });
        }
        let input = self
            .operation_ui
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
                        &root.operation_ui.browse_focus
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
                button.track_focus(&self.operation_ui.browse_focus)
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

    pub(super) fn output_composing(&self, session: u64, cx: &App) -> bool {
        self.operation_ui
            .output_controls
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

    pub(super) fn retire_operation_controls(&mut self) {
        if self
            .operation_ui
            .output_controls
            .as_ref()
            .is_some_and(|field| self.operation_session(field.operation) != Some(field.session))
        {
            self.operation_ui.output_controls = None;
        }
        if self
            .operation_ui
            .format_control
            .as_ref()
            .is_some_and(|field| self.operation_session(field.operation) != Some(field.session))
        {
            self.operation_ui.format_control = None;
        }
    }
}

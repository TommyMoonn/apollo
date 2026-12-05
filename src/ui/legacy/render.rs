//! Root surface dispatch and egui rendering.
use crate::app::frame_capture::frame_navigation_availability;

use super::dialogs::editor_output_dialog_request;
use std::time::Instant;

use egui::{CentralPanel, Ui};

use crate::app::{NavigationState, Operation};
use crate::media::error::MediaError;
use crate::ui::audio_extract::AudioExtractSelectionAction;
use crate::ui::audio_mix::AudioMixSelectionAction;
use crate::ui::frame_capture::{FrameCapturePositionSurface, FrameCaptureSelectionAction};
use crate::ui::remux::RemuxSelectionAction;
use crate::ui::upscale::UpscaleSelectionAction;
use crate::ui::{
    OperationSurfaceMode, audio_extract as audio_extract_ui, audio_mix as audio_mix_ui,
    frame_capture as frame_capture_ui, layout, media_error, remux as remux_ui, theme,
    upscale as upscale_ui, widgets, workspace,
};

use super::ApolloApp;
use super::state::{EditorPresentation, QueueEditAction};
use crate::app::{discovery::MediaToolsState, editor::OperationEditorState};

impl ApolloApp {
    pub(super) fn show_root(&mut self, ui: &mut Ui) {
        CentralPanel::default()
            .frame(layout::root_frame(ui.style()))
            .show(ui, |ui| {
                self.poll_background_work();
                if matches!(self.core.navigation(), NavigationState::Queue { .. })
                    && !matches!(self.core.discovery.state(), MediaToolsState::Ready(_))
                {
                    self.show_navigation(ui);
                    return;
                }
                match self.core.discovery.state() {
                    MediaToolsState::Checking => {
                        layout::padded_content(ui, |ui| self.show_media_tools_checking(ui));
                        return;
                    }
                    MediaToolsState::Unavailable(_) => {
                        layout::padded_content(ui, |ui| self.show_media_tools_unavailable(ui));
                        return;
                    }
                    MediaToolsState::Ready(_) => {}
                }
                self.show_navigation(ui);
            });
    }

    fn show_media_tools_unavailable(&mut self, ui: &mut Ui) {
        let error = match self.core.discovery.state() {
            MediaToolsState::Unavailable(error) => MediaError::from_tools_error(error),
            MediaToolsState::Checking | MediaToolsState::Ready(_) => {
                MediaError::invalid_request("media tools are unavailable")
            }
        };

        layout::centered_content(ui, |ui| {
            ui.heading("Media tools unavailable");
            ui.add_space(theme::SPACING.compact);
            media_error::show_inline(ui, &error, &mut self.tools_error_details_open);
            ui.add_space(theme::SPACING.related);
            ui.horizontal(|ui| {
                if widgets::secondary_button(ui, "Retry").clicked() {
                    self.retry_media_tools();
                }
                self.show_unavailable_queue_entry(ui);
            });
        });
    }

    fn show_media_tools_checking(&mut self, ui: &mut Ui) {
        layout::centered_content(ui, |ui| {
            ui.label("Checking media tools…");
            self.show_unavailable_queue_entry(ui);
        });
    }

    fn show_unavailable_queue_entry(&mut self, ui: &mut Ui) {
        let scheduler = self.core.queue.scheduler();
        if !scheduler.jobs().is_empty()
            && matches!(
                self.core.navigation(),
                NavigationState::NoSource
                    | NavigationState::SourceWorkspace { .. }
                    | NavigationState::BatchSetup
            )
            && widgets::secondary_button_enabled(
                ui,
                &crate::ui::queue_count_label(scheduler.pending_count()),
                self.file_intake_enabled(),
            )
            .clicked()
        {
            self.enter_queue();
        }
    }

    pub(super) fn operation_ready_surface(&self, active_operation: Operation) -> bool {
        match active_operation {
            Operation::AudioMix => self
                .state
                .audio_mix
                .as_ref()
                .is_some_and(|session| session.picker_error.is_none()),
            Operation::VideoUpscale => self
                .state
                .upscale
                .as_ref()
                .is_some_and(|session| session.picker_error.is_none()),
            Operation::Remux => self
                .state
                .remux
                .as_ref()
                .is_some_and(|session| session.picker_error.is_none()),
            Operation::AudioExtract => self
                .state
                .audio_extract
                .as_ref()
                .is_some_and(|session| session.picker_error.is_none()),
            Operation::FrameCapture => self
                .state
                .frame_capture
                .as_ref()
                .is_some_and(|session| session.picker_error.is_none()),
        }
    }

    pub(super) fn show_navigation(&mut self, ui: &mut Ui) {
        let Some(route) = self.resolve_navigation() else {
            return;
        };
        let active_operation = match route {
            NavigationState::BatchEdit => {
                self.show_batch_edit(ui);
                return;
            }
            NavigationState::BatchSetup => {
                self.show_batch_setup(ui);
                return;
            }
            NavigationState::QueueEdit { .. } => {
                self.show_queue_edit(ui);
                return;
            }
            NavigationState::Queue { .. } => {
                layout::surface_fade(ui, "queue-surface".into(), |ui| {
                    ui.push_id("queue-list", |ui| self.show_queue(ui));
                });
                return;
            }
            NavigationState::NoSource | NavigationState::Settings { .. } => {
                return;
            }
            NavigationState::SourceWorkspace { active_operation } => active_operation,
        };

        let Some(media) = self.core.source.current() else {
            return;
        };
        let source_surface_key = egui::Id::new(media.path.as_path());

        let surface_key = egui::Id::new((active_operation.label(), source_surface_key));
        let ready_surface = self.operation_ready_surface(active_operation);
        if ready_surface && let Some(error) = self.core.source.error() {
            layout::content_gutter(ui, |ui| {
                media_error::show_inline(ui, error, &mut self.state.intake_error_details_open);
                ui.add_space(theme::SPACING.related);
            });
        }
        let show_operation = |app: &mut Self, ui: &mut Ui| match active_operation {
            Operation::AudioMix if app.state.audio_mix.is_some() => app.show_audio_mix_tool(ui),
            Operation::Remux if app.state.remux.is_some() => app.show_remux_tool(ui),
            _ => {}
        };
        layout::surface_fade(ui, surface_key, |ui| {
            if ready_surface {
                show_operation(self, ui);
            } else {
                layout::padded_content(ui, |ui| show_operation(self, ui));
            }
        });
    }

    pub(super) fn show_queue(&mut self, ui: &mut Ui) {
        // The executable uses the GPUI queue. Keep only the legacy route bridge
        // for the remaining adapter's editor and navigation regression coverage.
        if let Some(error) = &self.core.queue_action_error {
            ui.label(error);
        }
        if widgets::secondary_button(ui, "Back").clicked() {
            self.handle_queue_view_action(crate::app::QueueAction::Back);
        }
        self.show_queue_frame_preview(ui);
    }

    fn show_queue_edit(&mut self, ui: &mut Ui) {
        let Some(edit) = self.core.queue_edit() else {
            return;
        };
        let Some(presentation) = self.queue_editor_presentation.as_ref() else {
            return;
        };
        let presentation = &presentation.source;
        let active_operation = edit.active_operation;
        let enabled = !self.file_dialog.is_pending();
        let workspace_action = layout::workspace_chrome(ui, |ui| {
            workspace::show_fixed_editor(
                ui,
                &presentation.workspace,
                active_operation,
                "Editing queued item",
                enabled,
                matches!(
                    self.core.navigation(),
                    NavigationState::QueueEdit {
                        origin: crate::app::QueueEditOrigin::SourceWorkspace
                    }
                ),
            )
        })
        .inner;
        if let Some(operation) = workspace_action {
            self.select_queue_edit_tool(operation);
        }

        let Some((edit, capabilities)) = self.core.queue_edit_with_capabilities() else {
            return;
        };
        let job_id = edit.job_id;
        let edit = &mut edit.editor;
        if let Some(error) = edit.error.clone() {
            layout::content_gutter(ui, |ui| {
                media_error::show_inline(ui, &error, &mut edit.error_details_open);
                ui.add_space(theme::SPACING.related);
            });
        }

        let Some(presentation) = self.queue_editor_presentation.as_ref() else {
            return;
        };
        let action = show_operation_editor(
            ui,
            edit,
            presentation,
            capabilities,
            OperationSurfaceMode::QueueEdit,
            enabled,
            ("queue-editor", job_id.get()),
        );
        match action {
            QueueEditAction::BrowseOutput => {
                if let Some(edit) = self.core.queue_edit() {
                    self.start_file_dialog(editor_output_dialog_request(&edit.editor));
                }
            }
            QueueEditAction::Save => {
                self.save_queue_edit();
            }
            QueueEditAction::Cancel => {
                self.finish_queue_edit();
            }
            QueueEditAction::FramePositionEdited(settle) => {
                let position = self
                    .core
                    .queue_edit()
                    .and_then(|edit| edit.frame_capture.valid_position(&edit.media));
                self.update_frame_capture_position(position, settle, Instant::now());
            }
            QueueEditAction::FrameStepRequested(direction) => {
                self.request_frame_step(direction);
            }
            QueueEditAction::None => {}
        }
    }
}

pub(super) fn show_operation_editor(
    ui: &mut Ui,
    edit: &mut OperationEditorState,
    presentation: &EditorPresentation,
    capabilities: crate::upscale::draft::UpscaleEncoderCapabilities<'_>,
    mode: OperationSurfaceMode,
    enabled: bool,
    id: impl std::hash::Hash + std::fmt::Debug,
) -> QueueEditAction {
    let active_operation = edit.active_operation;
    layout::surface_fade(ui, egui::Id::new((id, active_operation.label())), |ui| {
        ui.add_enabled_ui(enabled, |ui| match active_operation {
            Operation::AudioMix => match audio_mix_ui::show(
                ui,
                &edit.media,
                &presentation.source.audio_mix,
                &mut edit.audio_mix,
                mode,
            ) {
                AudioMixSelectionAction::BrowseOutput => QueueEditAction::BrowseOutput,
                AudioMixSelectionAction::SaveQueueChanges => QueueEditAction::Save,
                AudioMixSelectionAction::CancelQueueEdit => QueueEditAction::Cancel,
                _ => QueueEditAction::None,
            },
            Operation::VideoUpscale => {
                match upscale_ui::show(ui, &edit.media, &mut edit.upscale, capabilities, mode) {
                    UpscaleSelectionAction::BrowseOutput => QueueEditAction::BrowseOutput,
                    UpscaleSelectionAction::SaveQueueChanges => QueueEditAction::Save,
                    UpscaleSelectionAction::CancelQueueEdit => QueueEditAction::Cancel,
                    _ => QueueEditAction::None,
                }
            }
            Operation::Remux => match remux_ui::show(
                ui,
                &edit.media,
                &presentation.source.remux,
                &mut edit.remux,
                mode,
            ) {
                RemuxSelectionAction::BrowseOutput => QueueEditAction::BrowseOutput,
                RemuxSelectionAction::SaveQueueChanges => QueueEditAction::Save,
                RemuxSelectionAction::CancelQueueEdit => QueueEditAction::Cancel,
                _ => QueueEditAction::None,
            },
            Operation::AudioExtract => match audio_extract_ui::show(
                ui,
                &edit.media,
                &presentation.source.audio_extract,
                &mut edit.audio_extract,
                mode,
            ) {
                AudioExtractSelectionAction::BrowseOutput => QueueEditAction::BrowseOutput,
                AudioExtractSelectionAction::SaveQueueChanges => QueueEditAction::Save,
                AudioExtractSelectionAction::CancelQueueEdit => QueueEditAction::Cancel,
                _ => QueueEditAction::None,
            },
            Operation::FrameCapture => {
                let position_surface = edit.frame_capture.source_identity.as_ref().map_or(
                    FrameCapturePositionSurface::Simple,
                    |_| FrameCapturePositionSurface::Precision {
                        preview: frame_capture_ui::FrameCaptureLivePreview::from_preview(
                            edit.frame_capture.preview.state(),
                            presentation.preview_texture.as_ref().map(|texture| {
                                (texture.handle.id(), texture.size, texture.position)
                            }),
                        ),
                        navigation: frame_navigation_availability(&edit.media, &edit.frame_capture),
                    },
                );
                match frame_capture_ui::show(
                    ui,
                    &edit.media,
                    &presentation.source.frame_capture,
                    &mut edit.frame_capture.selection,
                    position_surface,
                    mode,
                ) {
                    FrameCaptureSelectionAction::BrowseOutput => QueueEditAction::BrowseOutput,
                    FrameCaptureSelectionAction::SaveQueueChanges => QueueEditAction::Save,
                    FrameCaptureSelectionAction::CancelQueueEdit => QueueEditAction::Cancel,
                    FrameCaptureSelectionAction::PositionEdited(settle) => {
                        QueueEditAction::FramePositionEdited(settle)
                    }
                    FrameCaptureSelectionAction::StepRequested(direction) => {
                        QueueEditAction::FrameStepRequested(direction)
                    }
                    _ => QueueEditAction::None,
                }
            }
        })
        .inner
    })
}

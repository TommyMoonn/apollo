//! Application source session and asynchronous inspection. MediaIntake remains the probe authority.
use crate::media::{
    error::MediaError,
    intake::{
        MediaIntake, MediaIntakeRequest, MediaLoadStart, MediaProbeDisposition, SourceIdentity,
    },
    model::MediaFile,
    probe::{MediaProbeError, probe_media},
    tools::MediaTools,
};
use std::{
    io,
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

#[derive(Clone, Copy)]
pub(crate) struct SourceEntrySelection {
    pub(crate) entry: Option<super::queue::entries::QueueEntryId>,
    pub(crate) return_to: Option<super::ShellOrigin>,
}

#[allow(
    dead_code,
    reason = "Pending source replacement is consumed by the Windows GPUI workspace and exercised by shared tests."
)]
#[derive(Clone, Copy)]
pub(crate) struct PendingSourceEntry {
    pub(crate) id: super::queue::entries::QueueEntryId,
    pub(crate) selected_entry: Option<super::queue::entries::QueueEntryId>,
    pub(crate) return_to: Option<super::ShellOrigin>,
}

#[derive(Default)]
pub(crate) struct SourceSession {
    intake: MediaIntake,
    inspection: Option<MediaInspection>,
    error: Option<MediaError>,
    session_id: Option<u64>,
    next_session_id: u64,
    pending_output: Option<std::path::PathBuf>,
    pending_defaults: crate::settings::operations::OperationDefaults,
    pub(crate) audio_extract: Option<crate::audio_extract::draft::AudioExtractDraft>,
    pub(crate) remux: Option<crate::remux::draft::RemuxDraft>,
    pub(crate) audio_mix: Option<crate::audio_mix::draft::AudioMixDraft>,
    pub(crate) upscale: Option<crate::upscale::draft::UpscaleDraft>,
    pub(crate) frame_capture: Option<super::frame_capture::FrameCaptureEditorState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceSettlement {
    Published,
    Failed,
    Unchanged,
}

impl SourceSession {
    pub(crate) fn current(&self) -> Option<&MediaFile> {
        self.intake.current()
    }
    #[cfg(any(windows, test))]
    pub(crate) fn audio_extract_mut(
        &mut self,
    ) -> Option<(
        &MediaFile,
        &mut crate::audio_extract::draft::AudioExtractDraft,
    )> {
        Some((self.intake.current()?, self.audio_extract.as_mut()?))
    }
    #[cfg(any(windows, test))]
    pub(crate) fn audio_mix_mut(
        &mut self,
    ) -> Option<(&MediaFile, &mut crate::audio_mix::draft::AudioMixDraft)> {
        Some((self.intake.current()?, self.audio_mix.as_mut()?))
    }
    #[cfg(any(windows, test))]
    pub(crate) fn upscale_mut(
        &mut self,
    ) -> Option<(&MediaFile, &mut crate::upscale::draft::UpscaleDraft)> {
        Some((self.intake.current()?, self.upscale.as_mut()?))
    }
    #[cfg(any(windows, test))]
    pub(crate) fn frame_capture_mut(
        &mut self,
    ) -> Option<(
        &MediaFile,
        &mut super::frame_capture::FrameCaptureEditorState,
    )> {
        Some((self.intake.current()?, self.frame_capture.as_mut()?))
    }
    pub(crate) fn current_with_identity(&self) -> Option<(&SourceIdentity, &MediaFile)> {
        self.intake.current_with_identity()
    }
    pub(crate) fn session_id(&self) -> Option<u64> {
        self.session_id
    }
    pub(crate) fn is_inspecting(&self) -> bool {
        self.inspection.is_some()
    }
    pub(crate) fn error(&self) -> Option<&MediaError> {
        self.error.as_ref()
    }
    pub(crate) fn set_error(&mut self, error: MediaError) {
        self.error = Some(error);
    }
    pub(crate) fn clear_error(&mut self) {
        self.error = None;
    }

    // Source and independent queue/batch editors share an identifier space so a retired
    // worker or dialog cannot accidentally target another editor.
    pub(crate) fn allocate_session_id(&mut self) -> u64 {
        self.next_session_id = self
            .next_session_id
            .checked_add(1)
            .expect("Apollo session identifier space is exhausted");
        self.next_session_id
    }

    pub(crate) fn begin_load(
        &mut self,
        path: &Path,
        defaults: crate::settings::operations::OperationDefaults,
        output: Option<std::path::PathBuf>,
    ) -> Option<MediaLoadStart> {
        self.clear_error();
        self.inspection = None;
        match self.intake.begin_load(path) {
            Ok(start) => {
                if matches!(start, MediaLoadStart::Probe(_)) {
                    self.pending_defaults = defaults;
                    self.pending_output = output;
                } else {
                    self.pending_output = None;
                }
                Some(start)
            }
            Err(error) => {
                self.pending_output = None;
                self.set_error(MediaError::from_intake_error(&error));
                None
            }
        }
    }

    pub(crate) fn start_inspection(
        &mut self,
        tools: MediaTools,
        request: MediaIntakeRequest,
        wake: impl FnOnce() + Send + 'static,
    ) {
        let path = request.path().to_path_buf();
        self.start_inspection_with(request, wake, move || probe_media(&tools, &path));
    }

    fn start_inspection_with(
        &mut self,
        request: MediaIntakeRequest,
        wake: impl FnOnce() + Send + 'static,
        inspect: impl FnOnce() -> Result<MediaFile, MediaProbeError> + Send + 'static,
    ) {
        if self.inspection.is_some() || !self.intake.is_pending(&request) {
            return;
        }
        match MediaInspection::spawn_with(request.clone(), wake, inspect) {
            Ok(inspection) => self.inspection = Some(inspection),
            Err(error) => {
                self.fail_inspection(
                    &request,
                    format!("Media inspection worker could not start: {error}"),
                );
            }
        }
    }

    fn fail_inspection(
        &mut self,
        request: &MediaIntakeRequest,
        message: impl Into<String>,
    ) -> SourceSettlement {
        if self.intake.retire_probe(request) {
            self.set_error(MediaError::probe_failure(message.into()));
            SourceSettlement::Failed
        } else {
            SourceSettlement::Unchanged
        }
    }

    pub(crate) fn poll(&mut self) -> SourceSettlement {
        let Some(inspection) = self.inspection.as_ref() else {
            return SourceSettlement::Unchanged;
        };
        let result = inspection.receiver.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return SourceSettlement::Unchanged;
        }
        let Some(inspection) = self.inspection.take() else {
            return SourceSettlement::Unchanged;
        };
        match result {
            Ok(result) => self.complete_probe(inspection.request, result),
            Err(TryRecvError::Disconnected) => self.fail_inspection(
                &inspection.request,
                "Media inspection worker stopped before returning a result.",
            ),
            Err(TryRecvError::Empty) => unreachable!("empty results return before settlement"),
        }
    }

    pub(crate) fn complete_probe(
        &mut self,
        request: MediaIntakeRequest,
        result: Result<MediaFile, MediaProbeError>,
    ) -> SourceSettlement {
        match self.intake.complete_probe(request, result) {
            Ok(MediaProbeDisposition::Published) => {
                self.publish(self.pending_defaults);
                if let Some(directory) = self.pending_output.take() {
                    if let Some(draft) = &mut self.audio_mix {
                        draft.seed_output_directory(&directory);
                    }
                    if let Some(draft) = &mut self.upscale {
                        draft.seed_output_directory(&directory);
                    }
                    if let Some(draft) = &mut self.remux {
                        draft.seed_output_directory(&directory);
                    }
                    if let Some(draft) = &mut self.audio_extract {
                        draft.seed_output_directory(&directory);
                    }
                    if let Some(draft) = &mut self.frame_capture {
                        draft.seed_output_directory(&directory);
                    }
                }
                SourceSettlement::Published
            }
            Ok(MediaProbeDisposition::Retired) => SourceSettlement::Unchanged,
            Err(error) => {
                self.set_error(MediaError::from_intake_error(&error));
                SourceSettlement::Failed
            }
        }
    }

    fn publish(&mut self, defaults: crate::settings::operations::OperationDefaults) {
        self.session_id = Some(self.allocate_session_id());
        self.audio_extract = self.current().map(|media| {
            crate::audio_extract::draft::AudioExtractDraft::seeded(media, defaults.audio_extract)
        });
        self.remux = self
            .current()
            .map(|media| crate::remux::draft::RemuxDraft::seeded(media, defaults.remux));
        self.audio_mix = self
            .current()
            .map(|media| crate::audio_mix::draft::AudioMixDraft::seeded(media, defaults.audio_mix));
        self.upscale = self
            .current()
            .map(|media| crate::upscale::draft::UpscaleDraft::seeded(media, defaults.upscale));
        self.frame_capture = self.current_with_identity().map(|(identity, media)| {
            super::frame_capture::FrameCaptureEditorState::seeded(
                self.session_id.expect("published source session"),
                Some(identity.clone()),
                media,
                defaults.frame_capture,
            )
        });
        self.clear_error();
    }

    pub(crate) fn restore(&mut self, identity: SourceIdentity, media: MediaFile) {
        self.inspection = None;
        self.pending_output = None;
        self.intake.restore_retained(identity, media);
        self.publish(Default::default());
    }

    pub(crate) fn close(&mut self) {
        self.inspection = None;
        self.pending_output = None;
        self.intake.close_source();
        self.session_id = None;
        self.audio_extract = None;
        self.remux = None;
        self.audio_mix = None;
        self.upscale = None;
        self.frame_capture = None;
        self.clear_error();
    }

    #[cfg(test)]
    pub(crate) fn attach_inspection(
        &mut self,
        request: MediaIntakeRequest,
        receiver: Receiver<Result<MediaFile, MediaProbeError>>,
    ) {
        self.inspection = Some(MediaInspection { request, receiver });
    }

    #[cfg(any(windows, test))]
    pub(crate) fn inspection_path(&self) -> Option<&Path> {
        self.inspection
            .as_ref()
            .map(|inspection| inspection.request.path())
    }
}

#[cfg(any(windows, test))]
impl super::Application {
    pub(crate) fn source_workspace_editor(&self) -> Option<&super::editor::OperationEditorState> {
        self.source_entry.and_then(|id| self.queue.entry_editor(id))
    }

    #[cfg(any(windows, test))]
    pub(crate) fn source_workspace_operation(&self) -> super::Operation {
        self.source_workspace_editor()
            .map(|editor| editor.active_operation)
            .or_else(|| {
                self.source_entry
                    .and_then(|id| self.queue.entries.operation(id))
            })
            .unwrap_or_else(|| self.settings.initial_operation())
    }

    pub(crate) fn source_workspace_editor_mut(
        &mut self,
    ) -> Option<&mut super::editor::OperationEditorState> {
        let id = self.source_entry?;
        let editor = self.queue.entry_editor_user_edit_mut(id)?;
        self.queue_action_error = None;
        Some(editor)
    }

    pub(crate) fn source_workspace_editor_any_mut(
        &mut self,
    ) -> Option<&mut super::editor::OperationEditorState> {
        self.source_entry
            .and_then(|id| self.queue.entry_editor_any_mut(id))
    }

    pub(crate) fn source_workspace_media(&self) -> Option<&MediaFile> {
        match self.source_entry {
            Some(id) => self.queue.entry_editor(id).map(|editor| &editor.media),
            None => self.source.current(),
        }
    }

    #[cfg(windows)]
    pub(crate) fn source_workspace_path(&self) -> Option<&Path> {
        match self.source_entry {
            Some(id) => self.queue.entry_path(id),
            None => self
                .source
                .current()
                .map(|media| media.path.as_path())
                .or_else(|| self.source.inspection_path()),
        }
    }

    #[cfg(windows)]
    pub(crate) fn source_workspace_session_id(&self) -> Option<u64> {
        match self.source_entry {
            Some(id) => self.queue.entry_editor(id).map(|editor| editor.session_id),
            None => self.source.session_id(),
        }
    }

    pub(crate) fn source_workspace_is_inspecting(&self) -> bool {
        if !matches!(
            self.navigation(),
            super::NavigationState::SourceWorkspace { .. }
        ) {
            return false;
        }
        match self.source_entry {
            Some(id) => self.queue.entry_is_inspecting(id),
            None => self.source.is_inspecting(),
        }
    }

    #[cfg(windows)]
    pub(crate) fn source_workspace_error(&self) -> Option<String> {
        match self.source_entry {
            Some(id) => self.queue.entry_error(id).map(str::to_owned),
            None => self.source.error().map(|error| {
                let mut message = error.message().to_owned();
                if let Some(guidance) = error.guidance() {
                    message.push(' ');
                    message.push_str(guidance);
                }
                message
            }),
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn source_workspace_is_editable(&self) -> bool {
        if let Some(id) = self.source_entry {
            self.queue.entry_is_editable(id)
        } else {
            self.source.current().is_some() && !self.source.is_inspecting()
        }
    }

    #[cfg(windows)]
    pub(crate) fn source_workspace_entry_id(&self) -> Option<super::queue::entries::QueueEntryId> {
        self.source_entry
    }

    #[cfg(windows)]
    pub(crate) fn source_workspace_return_to(&self) -> Option<super::ShellOrigin> {
        self.source_entry_return
    }

    pub(crate) fn settle_pending_source_entry(&mut self) -> bool {
        use super::{NavigationState, SettingsOrigin, ShellOrigin};

        #[derive(Clone, Copy)]
        enum ReturnRoute {
            Workspace(super::Operation),
            Queue(super::Operation),
            SettingsShell(super::Operation),
            SettingsQueue(super::Operation),
        }

        let Some(pending) = self.pending_source_entry else {
            return false;
        };
        if self.source_entry != pending.selected_entry {
            self.pending_source_entry = None;
            return true;
        }
        let route = match self.navigation() {
            NavigationState::SourceWorkspace { active_operation } => {
                Some(ReturnRoute::Workspace(active_operation))
            }
            NavigationState::Queue {
                origin: ShellOrigin::SourceWorkspace { active_operation },
            } => Some(ReturnRoute::Queue(active_operation)),
            NavigationState::Settings {
                origin: SettingsOrigin::Shell(ShellOrigin::SourceWorkspace { active_operation }),
            } => Some(ReturnRoute::SettingsShell(active_operation)),
            NavigationState::Settings {
                origin: SettingsOrigin::Queue(ShellOrigin::SourceWorkspace { active_operation }),
            } => Some(ReturnRoute::SettingsQueue(active_operation)),
            _ => None,
        };
        let Some(route) = route else {
            self.pending_source_entry = None;
            return true;
        };

        if self.queue.entry_editor(pending.id).is_some() {
            let operation = match route {
                ReturnRoute::Workspace(operation)
                | ReturnRoute::Queue(operation)
                | ReturnRoute::SettingsShell(operation)
                | ReturnRoute::SettingsQueue(operation) => operation,
            };
            self.frame_work.cancel_playback();
            self.frame_work.cancel_copy();
            self.frame_work.cancel_preview();
            self.frame_work.cancel_index();
            if let Some(editor) = self.queue.entry_editor_mut(pending.id) {
                editor.active_operation = operation;
            }
            self.source_entry = Some(pending.id);
            self.source_entry_return = pending.return_to;
            self.pending_source_entry = None;
            self.queue_confirmation = None;
            self.queue_action_error = None;
            self.operation_action_error = None;
            match route {
                ReturnRoute::Workspace(_) => self.show_workspace(operation),
                ReturnRoute::Queue(_) => self.show_queue(ShellOrigin::SourceWorkspace {
                    active_operation: operation,
                }),
                ReturnRoute::SettingsShell(_) => {
                    self.set_navigation(NavigationState::Settings {
                        origin: SettingsOrigin::Shell(ShellOrigin::SourceWorkspace {
                            active_operation: operation,
                        }),
                    });
                }
                ReturnRoute::SettingsQueue(_) => {
                    self.set_navigation(NavigationState::Settings {
                        origin: SettingsOrigin::Queue(ShellOrigin::SourceWorkspace {
                            active_operation: operation,
                        }),
                    });
                }
            }
            self.settings.remember_operation(operation);
            return true;
        }
        if !self.queue.entry_is_inspecting(pending.id) {
            if let Some(reason) = self.queue.entry_error(pending.id) {
                self.queue_action_error =
                    Some(format!("Could not inspect the replacement file: {reason}"));
            }
            self.pending_source_entry = None;
            return true;
        }
        false
    }

    /// One admission gate for native selection and external file drops.
    #[cfg(any(windows, test))]
    pub(crate) fn can_accept_source_paths(&self) -> bool {
        !self.is_closing()
            && self.discovery.ready().is_some()
            && matches!(
                self.navigation(),
                super::NavigationState::NoSource
                    | super::NavigationState::SourceWorkspace { .. }
                    | super::NavigationState::Queue { .. }
            )
            && !self.frame_work.copy_active()
            && (self.queue_origin().is_some() || !self.source.is_inspecting())
    }

    #[cfg(any(windows, test))]
    pub(crate) fn accept_source_paths(
        &mut self,
        origin: super::dialogs::InputDialogOrigin,
        paths: Vec<std::path::PathBuf>,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) {
        if !origin.is_current(self) || !self.can_accept_source_paths() {
            return;
        }
        self.queue_action_error = None;
        let Some(path) = paths.first().cloned() else {
            return;
        };
        let tools = self.discovery.ready().cloned();
        // Queue-origin intake never navigates away. Multi-file intake from any
        // shell is represented by the same queue entries and inspection owner.
        let queue_origin = self.queue_origin().or_else(|| match self.navigation() {
            super::NavigationState::SourceWorkspace { active_operation } => {
                Some(super::ShellOrigin::SourceWorkspace { active_operation })
            }
            super::NavigationState::NoSource => Some(super::ShellOrigin::NoSource),
            _ => None,
        });
        if self.queue_origin().is_some() || paths.len() > 1 {
            let origin = queue_origin.unwrap_or(super::ShellOrigin::NoSource);
            let session_ids = (0..paths.len())
                .map(|_| self.source.allocate_session_id())
                .collect();
            let operation = self.settings.initial_operation();
            let result = self.queue.import_paths(
                paths,
                super::queue::QueueImportSeed {
                    session_ids,
                    operation,
                    defaults: self.settings.operations,
                    output_directory: self.settings.output_seed(),
                },
                tools,
                wake,
            );
            if let Err(error) = result {
                self.queue_action_error = Some(error);
                return;
            }
            self.settings.remember_source(&path);
            self.settings.remember_operation(operation);
            self.source.clear_error();
            self.pending_source_entry = None;
            self.show_queue(origin);
            return;
        }

        self.queue_confirmation = None;
        self.operation_action_error = None;
        let operation = self.source_workspace_operation();
        let ids = self.queue.import_paths(
            paths,
            super::queue::QueueImportSeed {
                session_ids: vec![self.source.allocate_session_id()],
                operation,
                defaults: self.settings.operations,
                output_directory: self.settings.output_seed(),
            },
            tools,
            wake,
        );
        let id = match ids {
            Ok(ids) => ids[0],
            Err(error) => {
                self.queue_action_error = Some(error);
                return;
            }
        };
        self.settings.remember_source(&path);
        self.source.clear_error();
        if let Some(editor) = self.queue.entry_editor(id) {
            let operation = editor.active_operation;
            self.source_entry = Some(id);
            self.pending_source_entry = None;
            self.queue_confirmation = None;
            self.operation_action_error = None;
            self.frame_work.cancel_playback();
            self.frame_work.cancel_copy();
            self.frame_work.cancel_preview();
            self.frame_work.cancel_index();
            self.show_workspace(operation);
            self.settings.remember_operation(operation);
        } else if matches!(
            self.navigation(),
            super::NavigationState::SourceWorkspace { .. }
        ) {
            self.pending_source_entry = Some(PendingSourceEntry {
                id,
                selected_entry: self.source_entry,
                return_to: self.source_entry_return,
            });
        } else {
            self.source_entry = Some(id);
            self.source_entry_return = None;
            self.pending_source_entry = None;
            self.show_workspace(operation);
        }
    }
}

struct MediaInspection {
    request: MediaIntakeRequest,
    receiver: Receiver<Result<MediaFile, MediaProbeError>>,
}

impl MediaInspection {
    fn spawn_with<F>(
        request: MediaIntakeRequest,
        wake: impl FnOnce() + Send + 'static,
        inspect: F,
    ) -> io::Result<Self>
    where
        F: FnOnce() -> Result<MediaFile, MediaProbeError> + Send + 'static,
    {
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("apollo-media-inspection".to_owned())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(inspect));
                if let Ok(result) = result {
                    let _ = sender.send(result);
                }
                drop(sender);
                wake();
            })?;

        Ok(Self { request, receiver })
    }
}

#[cfg(test)]
mod tests;

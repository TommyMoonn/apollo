//! Batch configuration, inspection and atomic queue admission.
use super::{
    Application, BatchOrigin, NavigationState, Operation, ShellOrigin, editor::OperationEditorState,
};
use crate::{
    audio_extract::model::{AudioExtractFormat, BatchTrackPolicy},
    audio_mix::{draft::AudioMixDraft, model::AudioMixDefaults},
    frame_capture::model::{FrameCaptureFormat, FrameTimestamp},
    media::{
        batch::BatchInspectionOwner, container::MediaContainer, error::MediaError,
        intake::SourceIdentity, model::MediaFile,
    },
    queue::{BatchEnqueueError, QueuedOperation},
    settings::operations::OperationDefaults,
    upscale::{
        draft::{UpscaleDraft, UpscaleEncoderCapabilities},
        model::{UpscaleDefaults, UpscaleEncoderSettings, UpscaleTarget, VideoCodec},
    },
};
use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BatchItemId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchReadiness {
    Inspecting,
    Ready,
    NeedsAttention,
    Incompatible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchAvailability {
    pub can_configure: bool,
    pub can_add_files: bool,
    pub can_enqueue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BatchSourceState {
    Inspecting,
    Failed,
    Ready {
        source_identity: SourceIdentity,
        media: MediaFile,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BatchDefaults {
    AudioMix(AudioMixDefaults),
    Upscale {
        target: UpscaleTarget,
        codec: VideoCodec,
        encoder_settings: UpscaleEncoderSettings,
    },
    Remux {
        container: MediaContainer,
    },
    AudioExtract {
        format: AudioExtractFormat,
        track_policy: BatchTrackPolicy,
    },
    FrameCapture {
        timestamp: FrameTimestamp,
        format: FrameCaptureFormat,
    },
}

impl BatchDefaults {
    pub(crate) const fn operation(&self) -> Operation {
        match self {
            Self::AudioMix(_) => Operation::AudioMix,
            Self::Upscale { .. } => Operation::VideoUpscale,
            Self::Remux { .. } => Operation::Remux,
            Self::AudioExtract { .. } => Operation::AudioExtract,
            Self::FrameCapture { .. } => Operation::FrameCapture,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchItem {
    pub(crate) id: BatchItemId,
    pub(crate) path: PathBuf,
    pub(crate) included: bool,
    pub(crate) source: BatchSourceState,
    pub(crate) operation: Option<QueuedOperation>,
    pub(crate) readiness: BatchReadiness,
    pub(crate) reason: Option<String>,
    pub(crate) overridden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchSetupState {
    pub(crate) origin: BatchOrigin,
    pub(crate) operation: Operation,
    pub(crate) defaults: Option<BatchDefaults>,
    // Capture at batch creation, including before the first probe finishes.
    pub(crate) seed: OperationDefaults,
    pub(crate) output_seed: Option<PathBuf>,
    pub(crate) items: Vec<BatchItem>,
    pub(crate) error: Option<String>,
    pub(crate) append_error: Option<MediaError>,
}

pub(crate) struct BatchInspectionSession {
    owner: BatchInspectionOwner,
    item_ids: Vec<BatchItemId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchEditTarget {
    #[cfg_attr(
        not(any(windows, test)),
        allow(dead_code, reason = "GPUI entry is Windows-only")
    )]
    Defaults,
    #[cfg_attr(
        not(any(windows, test)),
        allow(dead_code, reason = "GPUI entry is Windows-only")
    )]
    Item(BatchItemId),
    #[cfg_attr(
        not(any(windows, test)),
        allow(dead_code, reason = "GPUI entry is Windows-only")
    )]
    QueueBulk(Operation),
}

#[cfg_attr(
    not(any(windows, test)),
    allow(
        dead_code,
        reason = "Queue bulk editing is part of the Windows GPUI surface"
    )
)]
pub(crate) struct QueueBulkEdit {
    pub(crate) origin: ShellOrigin,
    pub(crate) targets: Vec<super::queue::entries::QueueEntryId>,
    pub(crate) initial_defaults: BatchDefaults,
    pub(crate) overridden: usize,
    pub(crate) withdrawn: usize,
    pub(crate) replace_overrides: bool,
    pub(crate) replacement_confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(windows, test)),
    allow(
        dead_code,
        reason = "Queue bulk editing is part of the Windows GPUI surface"
    )
)]
pub(crate) struct QueueBulkEditSummary {
    pub(crate) operation: Operation,
    pub(crate) total: usize,
    pub(crate) overridden: usize,
    pub(crate) withdrawn: usize,
    pub(crate) replace_overrides: bool,
    pub(crate) dirty: bool,
}

pub(crate) struct BatchEditState {
    pub(crate) target: BatchEditTarget,
    pub(crate) editor: OperationEditorState,
    #[cfg_attr(
        not(any(windows, test)),
        allow(
            dead_code,
            reason = "Queue bulk editing is part of the Windows GPUI surface"
        )
    )]
    pub(crate) queue_bulk: Option<QueueBulkEdit>,
}

impl Deref for BatchEditState {
    type Target = OperationEditorState;

    fn deref(&self) -> &Self::Target {
        &self.editor
    }
}

impl DerefMut for BatchEditState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.editor
    }
}

impl BatchItem {
    #[cfg(any(windows, test))]
    pub(crate) fn can_toggle_included(&self) -> bool {
        matches!(self.source, BatchSourceState::Ready { .. })
    }

    #[cfg(any(windows, test))]
    pub(crate) fn can_edit(&self) -> bool {
        self.can_toggle_included()
            && matches!(
                self.readiness,
                BatchReadiness::Ready | BatchReadiness::NeedsAttention
            )
    }

    fn fail_inspection(&mut self, reason: String) {
        self.source = BatchSourceState::Failed;
        self.included = false;
        self.operation = None;
        self.readiness = BatchReadiness::Incompatible;
        self.reason = Some(reason);
    }
}

impl BatchSetupState {
    // Shared settings are source-independent, including before inspection settles.
    #[cfg(any(windows, test))]
    fn shared_editor_media(&self) -> Option<MediaFile> {
        Some(MediaFile {
            path: self.items.first()?.path.clone(),
            duration: None,
            streams: Vec::new(),
            video_streams: Vec::new(),
            audio_streams: Vec::new(),
        })
    }

    fn initial_defaults(&self) -> Option<BatchDefaults> {
        Some(initial_batch_defaults(self.operation, self.seed))
    }

    fn initialize_defaults_if_ready(&mut self) {
        if self.defaults.is_none()
            && self
                .items
                .iter()
                .any(|item| matches!(item.source, BatchSourceState::Ready { .. }))
        {
            self.defaults = self.initial_defaults();
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn has_custom_settings(&self) -> bool {
        self.items.iter().any(|item| item.overridden)
            || (self.defaults.is_some() && self.defaults != self.initial_defaults())
    }

    /// Repeated inputs are intentional independent items; warn rather than discard them.
    #[cfg(any(windows, test))]
    pub(crate) fn has_repeated_sources(&self) -> bool {
        let mut paths = std::collections::HashSet::new();
        let mut inspected_paths = std::collections::HashSet::new();
        self.items.iter().any(|item| {
            !paths.insert(item.path.as_path())
                || match &item.source {
                    BatchSourceState::Ready {
                        source_identity, ..
                    } => !inspected_paths.insert(source_identity.canonical_path()),
                    _ => false,
                }
        })
    }
    #[cfg(any(windows, test))]
    pub(crate) fn can_configure(&self) -> bool {
        !self.items.is_empty()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn enqueue_block_reason(&self) -> Option<&'static str> {
        let mut included = self.items.iter().filter(|item| item.included).peekable();
        if included.peek().is_none() {
            return Some("Include at least one file to add jobs to the queue.");
        }

        for item in included {
            match &item.source {
                BatchSourceState::Inspecting => {
                    return Some("Wait for included files to finish checking.");
                }
                BatchSourceState::Failed => {
                    return Some("Skip files that could not be opened, or add a readable source.");
                }
                BatchSourceState::Ready { .. } => {}
            }
            match item.readiness {
                BatchReadiness::Inspecting => {
                    return Some("Wait for included files to finish checking.");
                }
                BatchReadiness::NeedsAttention => {
                    return Some("Resolve included files that need attention, or skip them.");
                }
                BatchReadiness::Incompatible => {
                    return Some("Skip incompatible files or choose a compatible operation.");
                }
                BatchReadiness::Ready if item.operation.is_none() => {
                    return Some("Configure valid settings for every included file.");
                }
                BatchReadiness::Ready => {}
            }
        }
        None
    }

    #[cfg(any(windows, test))]
    pub(crate) fn can_enqueue(&self) -> bool {
        self.enqueue_block_reason().is_none()
    }
}

impl Application {
    pub(crate) fn start_batch_paths(
        &mut self,
        paths: Vec<PathBuf>,
        wake: impl Fn() + Clone + Send + 'static,
    ) -> bool {
        let Some(tools) = self.discovery.ready().cloned() else {
            return false;
        };
        self.start_batch_paths_with(paths, |paths| {
            BatchInspectionOwner::spawn(tools, paths, wake)
        })
    }

    fn start_batch_paths_with(
        &mut self,
        paths: Vec<PathBuf>,
        spawn: impl FnOnce(Vec<PathBuf>) -> std::io::Result<BatchInspectionOwner>,
    ) -> bool {
        if paths.len() < 2 || self.source.is_inspecting() || self.frame_work.copy_active() {
            return false;
        }
        let Some(origin) = self.batch_origin() else {
            return false;
        };
        let items = paths
            .iter()
            .enumerate()
            .map(|(index, path)| BatchItem {
                id: BatchItemId(index),
                path: path.clone(),
                included: true,
                source: BatchSourceState::Inspecting,
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            })
            .collect::<Vec<_>>();
        let item_ids = items.iter().map(|item| item.id).collect();
        let inspection = match spawn(paths) {
            Ok(inspection) => inspection,
            Err(error) => {
                self.source.set_error(MediaError::probe_failure(format!(
                    "Batch inspection workers could not start: {error}"
                )));
                return false;
            }
        };
        self.batch_edit = None;
        let operation = self.settings.initial_operation();
        self.settings.remember_operation(operation);
        self.batch_setup = Some(BatchSetupState {
            origin,
            operation,
            defaults: None,
            seed: self.settings.operations,
            output_seed: self.settings.output_seed(),
            items,
            error: None,
            append_error: None,
        });
        self.batch_inspection = Some(BatchInspectionSession {
            owner: inspection,
            item_ids,
        });
        self.show_batch_setup();
        true
    }

    pub(crate) fn poll_batch_inspection(&mut self) -> bool {
        let Some(owner) = self.batch_inspection.as_mut() else {
            return false;
        };
        let results = owner.owner.poll();
        let complete = owner.owner.is_complete();
        if results.is_empty() && !complete {
            return false;
        }
        let item_ids = &owner.item_ids;
        let capabilities = self.discovery.upscale_capabilities();
        let Some(batch) = self.batch_setup.as_mut() else {
            self.batch_inspection = None;
            return false;
        };
        for result in results {
            let Some(id) = item_ids.get(result.index) else {
                continue;
            };
            let Some(item) = batch
                .items
                .iter_mut()
                .find(|item| item.id == *id && matches!(item.source, BatchSourceState::Inspecting))
            else {
                continue;
            };
            match result.result {
                Ok(inspected) => {
                    item.source = BatchSourceState::Ready {
                        source_identity: inspected.source_identity,
                        media: inspected.media,
                    };
                }
                Err(reason) => {
                    item.fail_inspection(reason);
                }
            }
        }
        if complete {
            for item in &mut batch.items {
                if item_ids.contains(&item.id)
                    && matches!(item.source, BatchSourceState::Inspecting)
                {
                    item.fail_inspection(
                        "Media inspection worker stopped unexpectedly.".to_owned(),
                    );
                }
            }
        }
        refresh_batch_items(batch, capabilities);
        self.refresh_batch_admission();
        if complete {
            self.batch_inspection = None;
        }
        true
    }

    pub(crate) fn append_batch_paths(
        &mut self,
        paths: Vec<PathBuf>,
        wake: impl Fn() + Clone + Send + 'static,
    ) -> bool {
        let Some(tools) = self.discovery.ready().cloned() else {
            return false;
        };
        self.append_batch_paths_with(paths, |paths| {
            BatchInspectionOwner::spawn(tools, paths, wake)
        })
    }

    fn append_batch_paths_with(
        &mut self,
        paths: Vec<PathBuf>,
        spawn: impl FnOnce(Vec<PathBuf>) -> std::io::Result<BatchInspectionOwner>,
    ) -> bool {
        if self.navigation() != NavigationState::BatchSetup
            || paths.is_empty()
            || self.batch_inspection.is_some()
        {
            return false;
        }
        let Some(batch) = self.batch_setup.as_ref() else {
            return false;
        };
        let offset = batch.items.len();
        let owner = match spawn(paths.clone()) {
            Ok(owner) => owner,
            Err(error) => {
                self.set_batch_append_error(MediaError::probe_failure(format!(
                    "Additional file inspection workers could not start: {error}"
                )));
                return false;
            }
        };
        let batch = self.batch_setup.as_mut().expect("batch remains active");
        batch.append_error = None;
        let item_ids = (offset..offset + paths.len()).map(BatchItemId).collect();
        batch.items.extend(
            paths
                .into_iter()
                .enumerate()
                .map(|(index, path)| BatchItem {
                    id: BatchItemId(offset + index),
                    path,
                    included: true,
                    source: BatchSourceState::Inspecting,
                    operation: None,
                    readiness: BatchReadiness::Inspecting,
                    reason: None,
                    overridden: false,
                }),
        );
        batch.error = None;
        self.batch_inspection = Some(BatchInspectionSession { owner, item_ids });
        true
    }

    #[cfg(any(windows, test))]
    pub(crate) fn begin_batch_edit(&mut self, target: BatchEditTarget) -> bool {
        if self.is_closing() || self.navigation() != NavigationState::BatchSetup {
            return false;
        }
        let Some(batch) = self.batch_setup.as_ref() else {
            return false;
        };
        let operation = batch.operation;
        let frame_step = batch.seed.frame_capture.step;
        let defaults = batch.defaults.clone().or_else(|| batch.initial_defaults());
        let (source_identity, media, request) = match target {
            BatchEditTarget::Defaults => {
                let Some(media) = batch.shared_editor_media() else {
                    return false;
                };
                (None, media, None)
            }
            BatchEditTarget::Item(index) => {
                let Some(item) = batch
                    .items
                    .iter()
                    .find(|item| item.id == index && item.can_edit())
                else {
                    return false;
                };
                let BatchSourceState::Ready {
                    source_identity,
                    media,
                } = &item.source
                else {
                    return false;
                };
                (
                    Some(source_identity.clone()),
                    media.clone(),
                    item.operation.clone(),
                )
            }
            BatchEditTarget::QueueBulk(_) => return false,
        };
        let session_id = self.source.allocate_session_id();
        let mut editor = OperationEditorState::new(session_id, source_identity, media, operation);
        if let Some(request) = request.as_ref() {
            editor.hydrate(request);
        } else {
            if let Some(defaults) = defaults.as_ref() {
                apply_batch_defaults(&mut editor, defaults);
            }
            if let Some(directory) = &batch.output_seed {
                editor.seed_output_directory(directory);
            }
        }
        if operation == Operation::FrameCapture {
            editor.frame_capture.set_step(frame_step);
        }
        if matches!(target, BatchEditTarget::Item(_))
            && operation == Operation::AudioExtract
            && request.is_none()
            && editor.media.audio_streams.len() > 1
            && editor.extract_batch_track_policy == BatchTrackPolicy::ReviewMultiple
        {
            editor.audio_extract.clear_stream_selection(&editor.media);
        }
        self.batch_edit = Some(BatchEditState {
            target,
            editor,
            queue_bulk: None,
        });
        self.show_batch_edit();
        true
    }

    #[cfg(any(windows, test))]
    pub(crate) fn begin_queue_bulk_edit(&mut self, operation: Operation) -> bool {
        if self.is_closing() || !matches!(self.navigation(), NavigationState::Queue { .. }) {
            return false;
        }
        let Some(origin) = self.queue_origin() else {
            return false;
        };
        let session_id = self.source.allocate_session_id();
        let source = &mut self.source;
        let (targets, overridden, withdrawn) = match self
            .queue
            .begin_bulk_edit(operation, || source.allocate_session_id())
        {
            Ok(targets) => targets,
            Err(error) => {
                self.queue_action_error = Some(error);
                return false;
            }
        };
        let Some(first_path) = targets
            .first()
            .and_then(|id| self.queue.entry_editor(*id))
            .map(|editor| editor.media.path.clone())
        else {
            self.queue_action_error =
                Some("The selected queue entries are no longer available.".into());
            return false;
        };
        let media = MediaFile {
            path: first_path,
            duration: None,
            streams: Vec::new(),
            video_streams: Vec::new(),
            audio_streams: Vec::new(),
        };
        let seed = self.settings.operations;
        let mut editor = OperationEditorState::seeded(session_id, None, media, operation, seed);
        let defaults = initial_batch_defaults(operation, seed);
        apply_batch_defaults(&mut editor, &defaults);
        self.batch_edit = Some(BatchEditState {
            target: BatchEditTarget::QueueBulk(operation),
            editor,
            queue_bulk: Some(QueueBulkEdit {
                origin,
                targets,
                initial_defaults: defaults,
                overridden,
                withdrawn,
                replace_overrides: false,
                replacement_confirmed: false,
            }),
        });
        self.queue_action_error = None;
        self.show_batch_edit();
        true
    }

    #[cfg(any(windows, test))]
    pub(crate) fn active_batch_editor(&self) -> Option<&BatchEditState> {
        self.batch_edit
            .as_ref()
            .filter(|_| self.navigation() == NavigationState::BatchEdit)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn shared_defaults_editor(&self) -> Option<&OperationEditorState> {
        let edit = self.active_batch_editor()?;
        matches!(
            edit.target,
            BatchEditTarget::Defaults | BatchEditTarget::QueueBulk(_)
        )
        .then_some(&edit.editor)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn batch_editor_mut(&mut self, session: u64) -> Option<&mut OperationEditorState> {
        if self.is_closing() || self.active_batch_editor()?.session_id != session {
            return None;
        }
        let edit = self.batch_edit.as_mut()?;
        edit.editor.error = None;
        edit.editor.error_details_open = false;
        Some(&mut edit.editor)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn shared_defaults_editor_mut(
        &mut self,
        session: u64,
    ) -> Option<&mut OperationEditorState> {
        self.shared_defaults_editor()?;
        self.batch_editor_mut(session)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn queue_bulk_edit_summary(&self) -> Option<QueueBulkEditSummary> {
        let edit = self.active_batch_editor()?;
        let BatchEditTarget::QueueBulk(operation) = edit.target else {
            return None;
        };
        let bulk = edit.queue_bulk.as_ref()?;
        Some(QueueBulkEditSummary {
            operation,
            total: bulk.targets.len(),
            overridden: bulk.overridden,
            withdrawn: bulk.withdrawn,
            replace_overrides: bulk.replace_overrides,
            dirty: batch_defaults_from_editor(&edit.editor).as_ref()
                != Some(&bulk.initial_defaults),
        })
    }

    #[cfg(any(windows, test))]
    pub(crate) fn queue_bulk_edit_dirty(&self) -> bool {
        self.queue_bulk_edit_summary()
            .is_some_and(|summary| summary.dirty)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn queue_bulk_edit_requires_confirmation(&self) -> bool {
        self.queue_bulk_edit_summary()
            .is_some_and(|summary| summary.replace_overrides && summary.overridden > 0)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_queue_bulk_replace_overrides(&mut self, replace: bool) -> bool {
        let Some(edit) = self
            .batch_edit
            .as_mut()
            .filter(|edit| matches!(edit.target, BatchEditTarget::QueueBulk(_)))
        else {
            return false;
        };
        let Some(bulk) = edit.queue_bulk.as_mut() else {
            return false;
        };
        bulk.replace_overrides = replace;
        bulk.replacement_confirmed = false;
        true
    }

    #[cfg(any(windows, test))]
    pub(crate) fn confirm_queue_bulk_override_replacement(&mut self) -> bool {
        if !self.queue_bulk_edit_requires_confirmation() {
            return false;
        }
        let Some(bulk) = self
            .batch_edit
            .as_mut()
            .and_then(|edit| edit.queue_bulk.as_mut())
        else {
            return false;
        };
        bulk.replacement_confirmed = true;
        true
    }

    #[cfg(any(windows, test))]
    pub(crate) fn discard_queue_bulk_edit(&mut self) -> bool {
        if self.navigation() != NavigationState::BatchEdit {
            return false;
        }
        let Some(bulk) = self
            .batch_edit
            .as_ref()
            .and_then(|edit| edit.queue_bulk.as_ref())
        else {
            return false;
        };
        let origin = bulk.origin;
        self.batch_edit = None;
        self.show_queue(origin);
        true
    }

    #[cfg(any(windows, test))]
    pub(crate) fn finish_batch_edit(&mut self) -> bool {
        if !matches!(self.navigation(), NavigationState::BatchEdit) {
            return false;
        }
        if self.queue_bulk_edit_dirty() {
            return false;
        }
        self.close_batch_edit()
    }

    #[cfg(any(windows, test))]
    fn close_batch_edit(&mut self) -> bool {
        if !matches!(self.navigation(), NavigationState::BatchEdit) {
            return false;
        }
        if let Some(bulk) = self
            .batch_edit
            .as_ref()
            .and_then(|edit| edit.queue_bulk.as_ref())
        {
            let origin = bulk.origin;
            self.batch_edit = None;
            self.show_queue(origin);
            return true;
        }
        if self.batch_edit.as_ref().is_some_and(|edit| {
            matches!(edit.target, BatchEditTarget::Item(_))
                && edit.active_operation == Operation::FrameCapture
        }) {
            self.frame_work.cancel_playback();
            self.frame_work.cancel_preview();
            self.frame_work.cancel_index();
        }
        self.batch_edit = None;
        self.show_batch_setup();
        true
    }

    #[cfg(any(windows, test))]
    pub(crate) fn save_batch_edit(&mut self) -> bool {
        if self.is_closing() || self.navigation() != NavigationState::BatchEdit {
            return false;
        }
        if let Some(summary) = self.queue_bulk_edit_summary() {
            let Some(edit) = self.batch_edit.as_ref() else {
                return false;
            };
            let Some(defaults) = batch_defaults_from_editor(&edit.editor) else {
                return false;
            };
            if defaults.operation() != summary.operation {
                return false;
            }
            let Some(bulk) = edit.queue_bulk.as_ref() else {
                return false;
            };
            if summary.replace_overrides && summary.overridden > 0 && !bulk.replacement_confirmed {
                return false;
            }
            let apply_count = if summary.replace_overrides {
                summary.total
            } else {
                summary.total.saturating_sub(summary.overridden)
            };
            if apply_count == 0 {
                return false;
            }
            let origin = bulk.origin;
            let targets = bulk.targets.clone();
            match self
                .queue
                .apply_bulk_defaults(&targets, &defaults, summary.replace_overrides)
            {
                Ok(_) => {
                    self.batch_edit = None;
                    self.show_queue(origin);
                    return true;
                }
                Err(error) => {
                    if let Some(edit) = self.batch_edit.as_mut() {
                        edit.editor.error = Some(MediaError::invalid_request(error));
                    }
                    return false;
                }
            }
        }
        let capabilities = self.discovery.upscale_capabilities();
        let Some(edit) = self.batch_edit.as_mut() else {
            return false;
        };
        let target = edit.target;
        let Some(batch) = self.batch_setup.as_mut() else {
            return false;
        };
        match target {
            BatchEditTarget::Defaults => {
                let Some(defaults) = batch_defaults_from_editor(&edit.editor) else {
                    return false;
                };
                batch.defaults = Some(defaults);
                refresh_batch_items(batch, capabilities);
            }
            BatchEditTarget::Item(index) => {
                if edit.active_operation == Operation::FrameCapture
                    && (edit.frame_capture.pending_step.is_some()
                        || self.frame_work.playback_active())
                {
                    return false;
                }
                let operation = match edit.editor.validated_request_with_reason(capabilities) {
                    Ok(operation) => operation,
                    Err(reason) => {
                        edit.error = Some(MediaError::invalid_request(reason));
                        return false;
                    }
                };
                let Some(item) = batch.items.iter_mut().find(|item| item.id == index) else {
                    return false;
                };
                item.overridden |= item.operation.as_ref() != Some(&operation);
                item.operation = Some(operation);
                item.readiness = BatchReadiness::Ready;
                item.reason = None;
            }
            BatchEditTarget::QueueBulk(_) => unreachable!("queue bulk edits were handled above"),
        }
        self.close_batch_edit()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn can_reset_batch_override(&self) -> bool {
        let Some(BatchEditTarget::Item(id)) = self.active_batch_editor().map(|edit| edit.target)
        else {
            return false;
        };
        self.batch_setup.as_ref().is_some_and(|batch| {
            batch
                .items
                .iter()
                .any(|item| item.id == id && item.overridden)
        })
    }

    #[cfg(any(windows, test))]
    pub(crate) fn reset_batch_override(&mut self) -> bool {
        if self.is_closing() || !self.can_reset_batch_override() {
            return false;
        }
        let Some(BatchEditTarget::Item(id)) = self.active_batch_editor().map(|edit| edit.target)
        else {
            return false;
        };
        let capabilities = self.discovery.upscale_capabilities();
        let Some(batch) = self.batch_setup.as_mut() else {
            return false;
        };
        let Some(item) = batch.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        item.overridden = false;
        refresh_batch_item(
            item,
            batch.operation,
            batch.defaults.as_ref(),
            batch.output_seed.as_deref(),
            capabilities,
        );
        self.finish_batch_edit()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn finish_batch_setup(&mut self) -> bool {
        if self.navigation() != NavigationState::BatchSetup {
            return false;
        }
        let Some(batch) = self.batch_setup.take() else {
            return false;
        };
        self.return_from_batch(batch.origin);
        true
    }

    /// Start only when the caller explicitly chose immediate processing on an idle queue.
    #[cfg(any(windows, test))]
    pub(crate) fn submit_batch(
        &mut self,
        start_now: bool,
        wake: impl FnMut() -> crate::media::process::MediaProcessWake,
    ) -> bool {
        if self.is_closing() || self.navigation() != NavigationState::BatchSetup {
            return false;
        }
        if start_now && !self.process_now_allowed() {
            if let Some(batch) = self.batch_setup.as_mut() {
                batch.error = Some(
                    "The queue is no longer idle. Review the updated action and try again.".into(),
                );
            }
            return false;
        }
        if !self.enqueue_batch() {
            return false;
        }
        if start_now
            && !matches!(
                self.queue_action(super::QueueAction::Start, wake),
                super::queue::QueueEffect::Handled(true)
            )
        {
            self.queue_action_error =
                Some("Jobs were added, but the queue could not start. Start it when ready.".into());
        }
        true
    }

    #[cfg(any(windows, test))]
    pub(crate) fn enqueue_batch(&mut self) -> bool {
        if self.is_closing() || self.navigation() != NavigationState::BatchSetup {
            return false;
        }
        let Some(batch) = self.batch_setup.as_mut() else {
            return false;
        };
        batch.error = None;
        if let Some(reason) = batch.enqueue_block_reason() {
            batch.error = Some(reason.to_owned());
            return false;
        }
        let mut source_ids = Vec::new();
        let mut queued = Vec::new();
        for item in &batch.items {
            if !item.included {
                continue;
            }
            let BatchSourceState::Ready {
                source_identity,
                media,
            } = &item.source
            else {
                batch.error = Some("Every included file must finish inspection.".to_owned());
                return false;
            };
            if item.readiness != BatchReadiness::Ready {
                batch.error = Some("Resolve or exclude every included file.".to_owned());
                return false;
            }
            let Some(operation) = item.operation.as_ref() else {
                batch.error = Some("Every included file needs a valid operation.".to_owned());
                return false;
            };
            source_ids.push(item.id);
            queued.push((source_identity, media, operation));
        }
        if queued.is_empty() {
            batch.error = Some("Include at least one ready file.".to_owned());
            return false;
        }
        match self.queue.enqueue_batch(&queued) {
            Ok(_) => {
                let origin = batch.origin;
                self.complete_batch(origin);
                true
            }
            Err(error) => {
                let message = match &error {
                    BatchEnqueueError::Item { error, .. } => error.to_string(),
                    _ => error.to_string(),
                };
                self.refresh_batch_admission();
                if let Some(batch) = self.batch_setup.as_mut() {
                    // Preserve the precise failure even if the filesystem changed again during refresh.
                    let index = match &error {
                        BatchEnqueueError::Item { index, .. }
                        | BatchEnqueueError::DuplicateDestination { index } => {
                            source_ids.get(*index)
                        }
                        BatchEnqueueError::JobIdExhausted => None,
                    };
                    if let Some(item) =
                        index.and_then(|id| batch.items.iter_mut().find(|item| item.id == *id))
                    {
                        item.readiness = BatchReadiness::NeedsAttention;
                        item.reason = Some(match error {
                            BatchEnqueueError::Item { error, .. } => error.to_string(),
                            _ => message.clone(),
                        });
                    }
                    batch.error = Some(format!("Batch was not queued: {message}"));
                }
                false
            }
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn select_batch_operation(&mut self, operation: Operation) {
        if self.navigation() != NavigationState::BatchSetup {
            return;
        }
        let capabilities = self.discovery.upscale_capabilities();
        if let Some(batch) = self.batch_setup.as_mut()
            && batch.operation != operation
        {
            batch.operation = operation;
            self.settings.remember_operation(operation);
            batch.defaults = None;
            batch.error = None;
            for item in &mut batch.items {
                item.overridden = false;
            }
            refresh_batch_items(batch, capabilities);
            self.refresh_batch_admission();
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn toggle_batch_item(&mut self, id: BatchItemId) {
        if self.navigation() != NavigationState::BatchSetup {
            return;
        }
        if let Some(item) = self
            .batch_setup
            .as_mut()
            .and_then(|batch| batch.items.iter_mut().find(|item| item.id == id))
            && item.can_toggle_included()
        {
            item.included = !item.included;
            self.refresh_batch_admission();
        }
    }

    /// Reconcile retained requests when settings, membership or queue reservations change.
    /// This is called by state transitions, never by the renderer.
    pub(crate) fn refresh_batch_admission(&mut self) {
        let Some(batch) = self.batch_setup.as_mut() else {
            return;
        };
        batch.error = None;
        let mut ids = Vec::new();
        let mut candidates = Vec::new();
        let capabilities = self.discovery.settled_capabilities();
        for item in &mut batch.items {
            let (
                BatchSourceState::Ready {
                    source_identity,
                    media,
                },
                Some(operation),
            ) = (&item.source, &mut item.operation)
            else {
                continue;
            };
            // Retain custom requests while discovery changes. Their settings remain editable.
            if let Err(error) = operation.refresh_encoder_capabilities(capabilities) {
                item.readiness = BatchReadiness::NeedsAttention;
                item.reason = Some(error.to_string());
                continue;
            }
            item.readiness = BatchReadiness::Ready;
            item.reason = None;
            if item.included {
                ids.push(item.id);
                candidates.push((source_identity, media, &*operation));
            } else if let Err(error) =
                crate::queue::MediaQueue::validate_admission(source_identity, media, operation)
            {
                item.readiness = BatchReadiness::NeedsAttention;
                item.reason = Some(error.to_string());
            }
        }
        for error in self.queue.scheduler().batch_admission_errors(&candidates) {
            let (index, message) = match error {
                BatchEnqueueError::Item { index, error } => (index, error.to_string()),
                BatchEnqueueError::DuplicateDestination { index } => (index, error.to_string()),
                BatchEnqueueError::JobIdExhausted => continue,
            };
            if let Some(item) = batch.items.iter_mut().find(|item| item.id == ids[index]) {
                item.readiness = BatchReadiness::NeedsAttention;
                item.reason = Some(message);
            }
        }
    }

    pub(crate) fn cancel_batch_inspection_for_shutdown(&self) {
        if let Some(session) = &self.batch_inspection {
            session.owner.request_cancel();
        }
    }

    pub(crate) fn poll_batch_inspection_for_shutdown(&mut self) {
        if let Some(session) = &mut self.batch_inspection {
            // No more inspection results are applied to drafts during shutdown.
            session.owner.poll();
            if session.owner.is_complete() {
                self.batch_inspection = None;
            }
        }
    }

    pub(crate) fn retire_batch(&mut self) {
        self.batch_inspection = None;
        self.batch_edit = None;
        self.batch_setup = None;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn batch_availability(&self) -> Option<BatchAvailability> {
        let batch = self.batch_setup.as_ref()?;
        Some(BatchAvailability {
            can_configure: batch.can_configure(),
            can_add_files: !self.batch_inspecting(),
            can_enqueue: batch.can_enqueue(),
        })
    }

    pub(crate) fn batch_inspecting(&self) -> bool {
        self.batch_inspection.is_some()
    }

    pub(crate) fn set_batch_append_error(&mut self, error: MediaError) {
        if let Some(batch) = self.batch_setup.as_mut() {
            batch.error = None;
            batch.append_error = Some(error);
        }
    }

    pub(crate) fn refresh_batch_capabilities(&mut self) {
        if let Some(batch) = self.batch_setup.as_mut()
            && batch.operation == Operation::VideoUpscale
        {
            refresh_batch_items(batch, self.discovery.upscale_capabilities());
            self.refresh_batch_admission();
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) fn batch_defaults_from_editor(edit: &OperationEditorState) -> Option<BatchDefaults> {
    match edit.active_operation {
        Operation::AudioMix => Some(BatchDefaults::AudioMix(AudioMixDefaults {
            track_policy: edit.mix_track_policy,
            gain: edit.mix_gain,
            container: edit.audio_mix.container(),
            normalization_enabled: edit.audio_mix.normalization_enabled(),
            targets: edit.audio_mix.normalization_targets(),
        })),
        Operation::VideoUpscale => {
            let target = edit.upscale.target();
            crate::upscale::sizing::validate_target_boundary(target).ok()?;
            Some(BatchDefaults::Upscale {
                target,
                codec: edit.upscale.codec(),
                encoder_settings: *edit.upscale.encoder_settings(),
            })
        }
        Operation::Remux => Some(BatchDefaults::Remux {
            container: edit.remux.container(),
        }),
        Operation::AudioExtract => Some(BatchDefaults::AudioExtract {
            format: edit.audio_extract.format(),
            track_policy: edit.extract_batch_track_policy,
        }),
        Operation::FrameCapture => {
            let timestamp = edit.frame_capture.timestamp_text().parse().ok()?;
            crate::frame_capture::validation::validate_frame_timestamp(timestamp, None).ok()?;
            Some(BatchDefaults::FrameCapture {
                timestamp,
                format: edit.frame_capture.format(),
            })
        }
    }
}

fn initial_batch_defaults(operation: Operation, seed: OperationDefaults) -> BatchDefaults {
    match operation {
        Operation::AudioMix => BatchDefaults::AudioMix(seed.audio_mix),
        Operation::VideoUpscale => BatchDefaults::Upscale {
            target: seed.upscale.target,
            codec: seed.upscale.codec,
            encoder_settings: seed.upscale.encoder_settings,
        },
        Operation::Remux => BatchDefaults::Remux {
            container: seed.remux.container,
        },
        Operation::AudioExtract => BatchDefaults::AudioExtract {
            format: seed.audio_extract.format,
            track_policy: seed.audio_extract.batch_track_policy,
        },
        Operation::FrameCapture => BatchDefaults::FrameCapture {
            timestamp: FrameTimestamp::ZERO,
            format: seed.frame_capture.format,
        },
    }
}

pub(crate) fn media_supports_operation(media: &MediaFile, operation: Operation) -> bool {
    match operation {
        Operation::AudioMix | Operation::AudioExtract => !media.audio_streams.is_empty(),
        Operation::VideoUpscale | Operation::FrameCapture => !media.video_streams.is_empty(),
        Operation::Remux => !media.streams.is_empty(),
    }
}

pub(crate) fn apply_batch_defaults(edit: &mut OperationEditorState, defaults: &BatchDefaults) {
    let media = &edit.media;
    match defaults {
        BatchDefaults::AudioMix(prefs) => {
            edit.mix_track_policy = prefs.track_policy;
            edit.mix_gain = prefs.gain;
            edit.audio_mix = AudioMixDraft::seeded(media, *prefs);
        }
        BatchDefaults::Upscale {
            target,
            codec,
            encoder_settings,
        } => {
            edit.upscale = UpscaleDraft::seeded(
                media,
                UpscaleDefaults {
                    target: *target,
                    codec: *codec,
                    encoder_settings: *encoder_settings,
                },
            );
        }
        BatchDefaults::Remux { container } => {
            edit.remux.set_container(*container);
        }
        BatchDefaults::AudioExtract {
            format,
            track_policy,
        } => {
            edit.audio_extract.set_format(*format);
            edit.extract_batch_track_policy = *track_policy;
        }
        BatchDefaults::FrameCapture { timestamp, format } => {
            edit.frame_capture
                .selection
                .set_timestamp_text(media, timestamp.to_string());
            edit.frame_capture.set_format(*format);
        }
    }
}

pub(crate) fn refresh_batch_items(
    batch: &mut BatchSetupState,
    capabilities: Option<UpscaleEncoderCapabilities<'_>>,
) {
    batch.initialize_defaults_if_ready();
    for item in &mut batch.items {
        refresh_batch_item(
            item,
            batch.operation,
            batch.defaults.as_ref(),
            batch.output_seed.as_deref(),
            capabilities,
        );
    }
}

fn refresh_batch_item(
    item: &mut BatchItem,
    operation: Operation,
    defaults: Option<&BatchDefaults>,
    output_seed: Option<&std::path::Path>,
    capabilities: Option<UpscaleEncoderCapabilities<'_>>,
) {
    if item.overridden {
        return;
    }
    let BatchSourceState::Ready { media, .. } = &item.source else {
        return;
    };
    let media = media.clone();
    item.operation = None;
    item.reason = None;
    let incompatible = !media_supports_operation(&media, operation);
    if incompatible {
        item.readiness = BatchReadiness::Incompatible;
        item.reason = Some(match operation {
            Operation::AudioMix | Operation::AudioExtract => "No audio tracks.".to_owned(),
            Operation::VideoUpscale | Operation::FrameCapture => "No video track.".to_owned(),
            Operation::Remux => "No media streams.".to_owned(),
        });
        return;
    }
    if operation == Operation::AudioExtract
        && media.audio_streams.len() > 1
        && !matches!(
            defaults,
            Some(BatchDefaults::AudioExtract {
                track_policy: BatchTrackPolicy::First,
                ..
            })
        )
    {
        item.readiness = BatchReadiness::NeedsAttention;
        item.reason = Some("Select one audio track.".to_owned());
        return;
    }
    let mut editor = OperationEditorState::new(0, None, media, operation);
    if let Some(defaults) = defaults
        && defaults.operation() == operation
    {
        apply_batch_defaults(&mut editor, defaults);
    }
    if let Some(directory) = output_seed {
        editor.seed_output_directory(directory);
    }
    match editor.validated_request_with_reason(capabilities) {
        Ok(operation) => {
            item.operation = Some(operation);
            item.readiness = BatchReadiness::Ready;
        }
        Err(reason) => {
            item.readiness = BatchReadiness::NeedsAttention;
            item.reason = Some(reason);
        }
    }
}

#[cfg(test)]
mod tests;

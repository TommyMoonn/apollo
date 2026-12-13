//! Dialog routing identity and request construction, independent of native UI.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use super::{Application, Operation};
use ::media::{
    audio_extract::{draft::AudioExtractDraft, model::AudioExtractFormat},
    audio_mix::{draft::AudioMixDraft, model::OutputContainer},
    frame_capture::{draft::FrameCaptureDraft, model::FrameCaptureFormat},
    media::container::MediaContainer,
    remux::draft::RemuxDraft,
    upscale::draft::UpscaleDraft,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogTarget {
    SourceInput,
    ThemeImport,
    ThemeExport,
    OutputFolder,
    AudioMixOutput { session_id: u64 },
    UpscaleOutput { session_id: u64 },
    RemuxOutput { session_id: u64 },
    AudioExtractOutput { session_id: u64 },
    FrameCaptureOutput { session_id: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Mp4,
    Mkv,
    Mka,
    M4a,
    Flac,
    Png,
    Jpeg,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveDialogOptions {
    pub initial_directory: Option<PathBuf>,
    pub file_name: OsString,
    pub format: OutputFormat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDialogRequest {
    OpenSources {
        initial_directory: Option<PathBuf>,
        target: DialogTarget,
    },
    OpenTheme,
    ChooseOutputFolder {
        initial_directory: Option<PathBuf>,
    },
    SaveOutput {
        target: DialogTarget,
        options: SaveDialogOptions,
    },
}

impl FileDialogRequest {
    pub fn target(&self) -> DialogTarget {
        match self {
            Self::OpenSources { target, .. } => *target,
            Self::OpenTheme => DialogTarget::ThemeImport,
            Self::ChooseOutputFolder { .. } => DialogTarget::OutputFolder,
            Self::SaveOutput { target, .. } => *target,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogOutcome {
    Selected(PathBuf),
    SelectedMany(Vec<PathBuf>),
    Cancelled,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDialogCompletion {
    pub target: DialogTarget,
    pub outcome: DialogOutcome,
}

/// Input dialogs must not replace a source or append to a different queue context after navigation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct InputDialogOrigin {
    pub(super) source_intake_allowed: bool,
    navigation_revision: u64,
    source_entry: Option<super::queue::entries::QueueEntryId>,
}

impl InputDialogOrigin {
    pub fn capture(app: &Application) -> Self {
        Self {
            source_intake_allowed: app.can_accept_source_paths(),
            navigation_revision: app.navigation_revision(),
            source_entry: app.source_entry,
        }
    }

    pub fn is_current(self, app: &Application) -> bool {
        self.navigation_revision == app.navigation_revision()
            && (app.queue_origin().is_some() || self.source_entry == app.source_entry)
    }
}

/// Window-local external drag context. A drop can consume its origin only once.
#[derive(Default)]
pub enum ExternalDrop {
    #[default]
    Idle,
    Eligible(InputDialogOrigin),
    Blocked,
}

impl ExternalDrop {
    pub fn observe(&mut self, app: &Application, allowed: bool) -> bool {
        if !matches!(self, Self::Idle) {
            return false;
        }
        *self = if allowed {
            Self::Eligible(InputDialogOrigin::capture(app))
        } else {
            Self::Blocked
        };
        true
    }

    pub fn invalidate(&mut self) {
        if !matches!(self, Self::Idle) {
            *self = Self::Blocked;
        }
    }

    pub fn reset(&mut self) {
        *self = Self::Idle;
    }

    pub fn is_current(&self, app: &Application) -> bool {
        matches!(self, Self::Eligible(origin) if origin.is_current(app))
    }

    pub fn take(&mut self, app: &Application, allowed: bool) -> Option<InputDialogOrigin> {
        match std::mem::take(self) {
            Self::Eligible(origin) if allowed && origin.is_current(app) => Some(origin),
            _ => None,
        }
    }
}

impl DialogTarget {
    /// Identifies the operation and session for an output picker target.
    pub fn output(self) -> Option<(Operation, u64)> {
        Some(match self {
            Self::AudioMixOutput { session_id } => (Operation::AudioMix, session_id),
            Self::UpscaleOutput { session_id } => (Operation::VideoUpscale, session_id),
            Self::RemuxOutput { session_id } => (Operation::Remux, session_id),
            Self::AudioExtractOutput { session_id } => (Operation::AudioExtract, session_id),
            Self::FrameCaptureOutput { session_id } => (Operation::FrameCapture, session_id),
            Self::SourceInput => return None,
            Self::ThemeImport | Self::ThemeExport | Self::OutputFolder => return None,
        })
    }
}

impl Application {
    pub fn prepare_file_dialog_request(&self, mut request: FileDialogRequest) -> FileDialogRequest {
        if matches!(
            request.target(),
            DialogTarget::ThemeImport | DialogTarget::ThemeExport | DialogTarget::OutputFolder
        ) {
            return request;
        }
        let initial_directory = match &mut request {
            FileDialogRequest::OpenTheme | FileDialogRequest::ChooseOutputFolder { .. } => {
                return request;
            }
            FileDialogRequest::OpenSources {
                initial_directory, ..
            } => initial_directory,
            FileDialogRequest::SaveOutput { options, .. } => {
                let fallback = options
                    .initial_directory
                    .as_deref()
                    .unwrap_or(Path::new("."));
                // The draft owns its destination, including an explicit per-item override.
                options.initial_directory = if fallback.is_dir() {
                    Some(fallback.to_path_buf())
                } else {
                    self.settings.output_directory(fallback)
                };
                return request;
            }
        };
        *initial_directory = self
            .settings
            .source_directory()
            .or_else(|| initial_directory.take().filter(|path| path.is_dir()))
            .or_else(|| {
                self.source_workspace_media()
                    .and_then(|media| media.path.parent())
                    .filter(|path| path.is_dir())
                    .map(Path::to_path_buf)
            });
        request
    }
}

/// The same draft supplies the path and filter in source and queue-backed editors.
pub enum OutputDraft<'a> {
    AudioMix(&'a AudioMixDraft),
    Upscale(&'a UpscaleDraft),
    Remux(&'a RemuxDraft),
    AudioExtract(&'a AudioExtractDraft),
    FrameCapture(&'a FrameCaptureDraft),
}

impl OutputDraft<'_> {
    pub fn request(self, session_id: u64) -> FileDialogRequest {
        let directory = match &self {
            Self::Remux(draft) => Some(draft.output_directory().to_path_buf()),
            Self::AudioMix(draft) => Some(draft.output_directory().to_path_buf()),
            Self::AudioExtract(draft) => Some(draft.output_directory().to_path_buf()),
            Self::Upscale(draft) => Some(draft.output_directory().to_path_buf()),
            Self::FrameCapture(draft) => Some(draft.output_directory().to_path_buf()),
        };
        let (target, output, format): (DialogTarget, PathBuf, OutputFormat) = match self {
            Self::AudioMix(draft) => (
                DialogTarget::AudioMixOutput { session_id },
                draft.output_path(),
                match draft.container() {
                    OutputContainer::Mp4 => OutputFormat::Mp4,
                    OutputContainer::Mkv => OutputFormat::Mkv,
                },
            ),
            Self::Upscale(draft) => (
                DialogTarget::UpscaleOutput { session_id },
                draft.output_path(),
                OutputFormat::Mp4,
            ),
            Self::Remux(draft) => (
                DialogTarget::RemuxOutput { session_id },
                draft.output_path(),
                match draft.container() {
                    MediaContainer::Mp4 => OutputFormat::Mp4,
                    MediaContainer::Matroska => OutputFormat::Mkv,
                },
            ),
            Self::AudioExtract(draft) => (
                DialogTarget::AudioExtractOutput { session_id },
                draft.output_path(),
                match draft.format() {
                    AudioExtractFormat::Original => OutputFormat::Mka,
                    AudioExtractFormat::Aac => OutputFormat::M4a,
                    AudioExtractFormat::Flac => OutputFormat::Flac,
                },
            ),
            Self::FrameCapture(draft) => (
                DialogTarget::FrameCaptureOutput { session_id },
                draft.output_path(),
                match draft.format() {
                    FrameCaptureFormat::Png => OutputFormat::Png,
                    FrameCaptureFormat::Jpeg => OutputFormat::Jpeg,
                },
            ),
        };
        let initial_directory = directory
            .as_deref()
            .or_else(|| output.parent())
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        FileDialogRequest::SaveOutput {
            target,
            options: SaveDialogOptions {
                initial_directory: Some(initial_directory),
                file_name: output.file_name().unwrap_or_default().to_os_string(),
                format,
            },
        }
    }
}

#[cfg(test)]
mod tests;

impl Application {
    /// A native selection is applied only to its still-current input context.
    pub fn settle_native_dialog(
        &mut self,
        origin: InputDialogOrigin,
        completion: FileDialogCompletion,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) {
        use crate::app::NavigationState;
        use ::media::media::error::MediaError;
        if self.is_closing() {
            return;
        }
        let FileDialogCompletion { target, outcome } = completion;
        if matches!(
            target,
            DialogTarget::ThemeImport | DialogTarget::ThemeExport | DialogTarget::OutputFolder
        ) {
            return;
        }
        if let Some((operation, session_id)) = target.output() {
            if !origin.is_current(self) {
                return;
            }
            if (if matches!(self.navigation(), NavigationState::SourceWorkspace { .. }) {
                match operation {
                    Operation::Remux => self.settle_source_remux_output(session_id, &outcome),
                    Operation::FrameCapture
                        if self
                            .frame_context()
                            .is_some_and(|(_, editor)| editor.session_id == session_id) =>
                    {
                        match &outcome {
                            DialogOutcome::Selected(path) => {
                                self.frame_draft_mut(session_id).is_some_and(|draft| {
                                    draft.set_custom_output_path(path.clone());
                                    true
                                })
                            }
                            DialogOutcome::Failed(diagnostic) => {
                                self.operation_action_error = Some((
                                    operation,
                                    MediaError::output_picker_unavailable(diagnostic.clone()),
                                ));
                                false
                            }
                            _ => false,
                        }
                    }
                    Operation::VideoUpscale
                        if self.upscale_context().map(|context| context.0) == Some(session_id) =>
                    {
                        match &outcome {
                            DialogOutcome::Selected(path) => self
                                .upscale_draft_mut(session_id)
                                .is_some_and(|(_, draft)| {
                                    draft.set_custom_output_path(path.clone());
                                    true
                                }),
                            DialogOutcome::Failed(diagnostic) => {
                                self.operation_action_error = Some((
                                    operation,
                                    MediaError::output_picker_unavailable(diagnostic.clone()),
                                ));
                                false
                            }
                            _ => false,
                        }
                    }
                    Operation::AudioExtract
                        if self.audio_extract_context().map(|context| context.0)
                            == Some(session_id) =>
                    {
                        match &outcome {
                            DialogOutcome::Selected(path) => self
                                .audio_extract_draft_mut(session_id)
                                .is_some_and(|(_, draft)| {
                                    draft.set_custom_output_path(path.clone());
                                    true
                                }),
                            DialogOutcome::Failed(diagnostic) => {
                                self.operation_action_error = Some((
                                    operation,
                                    MediaError::output_picker_unavailable(diagnostic.clone()),
                                ));
                                false
                            }
                            _ => false,
                        }
                    }
                    Operation::AudioMix
                        if self.audio_mix_context().map(|context| context.0)
                            == Some(session_id) =>
                    {
                        match &outcome {
                            DialogOutcome::Selected(path) => self
                                .audio_mix_draft_mut(session_id)
                                .is_some_and(|(_, draft)| {
                                    draft.set_custom_output_path(path.clone());
                                    true
                                }),
                            DialogOutcome::Failed(diagnostic) => {
                                self.operation_action_error = Some((
                                    operation,
                                    MediaError::output_picker_unavailable(diagnostic.clone()),
                                ));
                                false
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                }
            } else {
                false
            }) && let DialogOutcome::Selected(path) = outcome
            {
                self.settings.remember_output(&path);
                if let Some(id) = self.source_entry {
                    self.queue.entries.retry_readiness(id);
                }
            }
            return;
        }
        if !origin.is_current(self) {
            return;
        }
        if target != DialogTarget::SourceInput {
            return;
        }
        let paths = match outcome {
            DialogOutcome::Selected(path) => vec![path],
            DialogOutcome::SelectedMany(paths) => paths,
            DialogOutcome::Cancelled => return,
            DialogOutcome::Failed(diagnostic) => {
                let error = MediaError::file_picker_unavailable(diagnostic);
                self.source_error = Some(error);
                return;
            }
        };
        self.accept_source_paths(origin, paths, wake);
    }
}

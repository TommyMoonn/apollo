//! Shared settings transaction for compatible queue entries.
use super::{Application, NavigationState, Operation, ShellOrigin, editor::OperationEditorState};
use crate::settings::operations::OperationDefaults;
use ::media::{
    audio_extract::model::{AudioExtractFormat, BatchTrackPolicy},
    audio_mix::{draft::AudioMixDraft, model::AudioMixDefaults},
    frame_capture::model::{FrameCaptureFormat, FrameTimestamp},
    media::{container::MediaContainer, error::MediaError, model::MediaFile},
    upscale::{
        draft::UpscaleDraft,
        model::{UpscaleDefaults, UpscaleEncoderSettings, UpscaleTarget, VideoCodec},
    },
};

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
    pub const fn operation(&self) -> Operation {
        match self {
            Self::AudioMix(_) => Operation::AudioMix,
            Self::Upscale { .. } => Operation::VideoUpscale,
            Self::Remux { .. } => Operation::Remux,
            Self::AudioExtract { .. } => Operation::AudioExtract,
            Self::FrameCapture { .. } => Operation::FrameCapture,
        }
    }
}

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

pub struct QueueBulkEditSummary {
    pub operation: Operation,
    pub total: usize,
    pub overridden: usize,
    pub withdrawn: usize,
    pub replace_overrides: bool,
    pub dirty: bool,
}

pub(crate) struct BatchEditState {
    pub(crate) editor: OperationEditorState,

    pub(crate) queue_bulk: QueueBulkEdit,
}

impl Application {
    pub fn begin_queue_bulk_edit(&mut self, operation: Operation) -> bool {
        if self.is_closing() || !matches!(self.navigation(), NavigationState::Queue { .. }) {
            return false;
        }
        let Some(origin) = self.queue_origin() else {
            return false;
        };
        let session_id = self.session_ids.allocate();
        let session_ids = &mut self.session_ids;
        let (targets, overridden, withdrawn) = match self
            .queue
            .begin_bulk_edit(operation, || session_ids.allocate())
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
            editor,
            queue_bulk: QueueBulkEdit {
                origin,
                targets,
                initial_defaults: defaults,
                overridden,
                withdrawn,
                replace_overrides: false,
                replacement_confirmed: false,
            },
        });
        self.queue_action_error = None;
        self.show_batch_edit();
        true
    }

    fn active_batch_editor(&self) -> Option<&BatchEditState> {
        self.batch_edit
            .as_ref()
            .filter(|_| self.navigation() == NavigationState::BatchEdit)
    }

    pub fn shared_defaults_editor(&self) -> Option<&OperationEditorState> {
        self.active_batch_editor().map(|edit| &edit.editor)
    }

    pub(crate) fn shared_defaults_editor_mut(
        &mut self,
        session: u64,
    ) -> Option<&mut OperationEditorState> {
        if self.is_closing() || self.active_batch_editor()?.editor.session_id != session {
            return None;
        }
        let edit = self.batch_edit.as_mut()?;
        edit.editor.error = None;
        edit.editor.error_details_open = false;
        Some(&mut edit.editor)
    }

    fn shared_editor_for_mut(
        &mut self,
        session: u64,
        operation: Operation,
    ) -> Option<&mut OperationEditorState> {
        if self.shared_defaults_editor()?.active_operation != operation {
            return None;
        }
        self.shared_defaults_editor_mut(session)
    }

    pub fn set_shared_extract_track_policy(
        &mut self,
        session: u64,
        value: BatchTrackPolicy,
    ) -> bool {
        let Some(edit) = self.shared_editor_for_mut(session, Operation::AudioExtract) else {
            return false;
        };
        edit.extract_batch_track_policy = value;
        true
    }

    pub fn set_shared_mix_track_policy(
        &mut self,
        session: u64,
        value: ::media::audio_mix::model::TrackPolicy,
    ) -> bool {
        let Some(edit) = self.shared_editor_for_mut(session, Operation::AudioMix) else {
            return false;
        };
        edit.mix_track_policy = value;
        true
    }

    pub fn set_shared_mix_gain(
        &mut self,
        session: u64,
        value: ::media::audio_mix::model::TrackGain,
    ) -> bool {
        let Some(edit) = self.shared_editor_for_mut(session, Operation::AudioMix) else {
            return false;
        };
        edit.mix_gain = value;
        true
    }

    pub fn set_shared_frame_timestamp(&mut self, session: u64, value: String) -> bool {
        let Some(edit) = self.shared_editor_for_mut(session, Operation::FrameCapture) else {
            return false;
        };
        edit.frame_capture
            .selection
            .set_timestamp_text(&edit.media, value);
        true
    }

    pub fn shared_defaults_valid(&self, session: u64) -> bool {
        self.shared_defaults_editor().is_some_and(|edit| {
            edit.session_id == session && batch_defaults_from_editor(edit).is_some()
        })
    }

    pub fn queue_bulk_edit_summary(&self) -> Option<QueueBulkEditSummary> {
        let edit = self.active_batch_editor()?;
        let operation = edit.editor.active_operation;
        let bulk = &edit.queue_bulk;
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

    pub fn queue_bulk_edit_dirty(&self) -> bool {
        self.queue_bulk_edit_summary()
            .is_some_and(|summary| summary.dirty)
    }

    pub fn queue_bulk_edit_requires_confirmation(&self) -> bool {
        self.queue_bulk_edit_summary()
            .is_some_and(|summary| summary.replace_overrides && summary.overridden > 0)
    }

    pub fn set_queue_bulk_replace_overrides(&mut self, replace: bool) -> bool {
        if self.navigation() != NavigationState::BatchEdit {
            return false;
        }
        let Some(edit) = self.batch_edit.as_mut() else {
            return false;
        };
        edit.queue_bulk.replace_overrides = replace;
        edit.queue_bulk.replacement_confirmed = false;
        true
    }

    pub fn confirm_queue_bulk_override_replacement(&mut self) -> bool {
        if !self.queue_bulk_edit_requires_confirmation() {
            return false;
        }
        let Some(bulk) = self.batch_edit.as_mut().map(|edit| &mut edit.queue_bulk) else {
            return false;
        };
        bulk.replacement_confirmed = true;
        true
    }

    pub fn discard_queue_bulk_edit(&mut self) -> bool {
        if self.navigation() != NavigationState::BatchEdit {
            return false;
        }
        let Some(bulk) = self.batch_edit.as_ref().map(|edit| &edit.queue_bulk) else {
            return false;
        };
        let origin = bulk.origin;
        self.batch_edit = None;
        self.show_queue(origin);
        true
    }

    pub fn finish_batch_edit(&mut self) -> bool {
        if !matches!(self.navigation(), NavigationState::BatchEdit) {
            return false;
        }
        if self.queue_bulk_edit_dirty() {
            return false;
        }
        self.discard_queue_bulk_edit()
    }

    pub fn save_batch_edit(&mut self) -> bool {
        if self.is_closing() || self.navigation() != NavigationState::BatchEdit {
            return false;
        }
        let Some(summary) = self.queue_bulk_edit_summary() else {
            return false;
        };
        {
            let Some(edit) = self.batch_edit.as_ref() else {
                return false;
            };
            let Some(defaults) = batch_defaults_from_editor(&edit.editor) else {
                return false;
            };
            if defaults.operation() != summary.operation {
                return false;
            }
            let bulk = &edit.queue_bulk;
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
                    true
                }
                Err(error) => {
                    if let Some(edit) = self.batch_edit.as_mut() {
                        edit.editor.error = Some(MediaError::invalid_request(error));
                    }
                    false
                }
            }
        }
    }
}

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
            ::media::upscale::sizing::validate_target_boundary(target).ok()?;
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
            let timestamp = edit.frame_capture.selection.timestamp_text().parse().ok()?;
            ::media::frame_capture::validation::validate_frame_timestamp(timestamp, None).ok()?;
            Some(BatchDefaults::FrameCapture {
                timestamp,
                format: edit.frame_capture.selection.format(),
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
            edit.frame_capture.selection.set_format(*format);
        }
    }
}

#[cfg(test)]
mod tests;

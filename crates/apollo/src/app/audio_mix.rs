//! Session-scoped mixer draft mutations for source and queue editor routes.
use super::{Application, NavigationState, Operation};
use ::media::{
    audio_mix::{
        draft::AudioMixDraft,
        model::{LoudnessTargets, OutputContainer, TrackGain},
    },
    media::model::MediaFile,
};

#[derive(Clone, Copy)]
pub(crate) enum MixerAction {
    Toggle(u32),
    SelectAll,
    Clear,
    Gain(u32, TrackGain),
    ResetGains,
    Normalize(bool),
    Targets(LoudnessTargets),
    ResetTargets,
    Container(OutputContainer),
}

impl Application {
    pub(crate) fn audio_mix_context(&self) -> Option<(u64, &MediaFile, &AudioMixDraft)> {
        match self.navigation() {
            NavigationState::SourceWorkspace {
                active_operation: Operation::AudioMix,
            } => {
                let editor = self.source_workspace_editor()?;
                Some((editor.session_id, &editor.media, &editor.audio_mix))
            }
            NavigationState::BatchEdit => {
                let edit = self.shared_defaults_editor()?;
                (edit.active_operation == Operation::AudioMix).then_some((
                    edit.session_id,
                    &edit.media,
                    &edit.audio_mix,
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn audio_mix_draft_mut(
        &mut self,
        session: u64,
    ) -> Option<(&MediaFile, &mut AudioMixDraft)> {
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || self.audio_mix_context()?.0 != session
        {
            return None;
        }
        if self.navigation() == NavigationState::BatchEdit {
            let edit = self.shared_defaults_editor_mut(session)?;
            return Some((&edit.media, &mut edit.audio_mix));
        }
        self.operation_action_error = None;
        let editor = self.source_workspace_editor_mut()?;
        editor.error = None;
        editor.error_details_open = false;
        Some((&editor.media, &mut editor.audio_mix))
    }

    /// Readiness is cached on the typed draft; rendering must not invalidate it.
    pub(crate) fn audio_mix_validation(
        &mut self,
    ) -> Option<Result<(), ::media::audio_mix::validation::AudioMixValidationError>> {
        self.audio_mix_context()?;
        if self.navigation() == NavigationState::BatchEdit {
            let edit = &mut self.batch_edit.as_mut()?.editor;
            return Some(edit.audio_mix.validation(&edit.media).clone());
        }
        let editor = self.source_workspace_editor_any_mut()?;
        Some(editor.audio_mix.validation(&editor.media).clone())
    }

    pub(crate) fn edit_audio_mix(&mut self, session: u64, action: MixerAction) -> bool {
        let Some((media, draft)) = self.audio_mix_draft_mut(session) else {
            return false;
        };
        match action {
            MixerAction::Toggle(id) => draft.toggle_stream(media, id),
            MixerAction::Gain(id, gain) => draft.set_track_gain(media, id, gain),
            MixerAction::SelectAll => {
                draft.select_all(media);
                true
            }
            MixerAction::Clear => {
                draft.clear();
                true
            }
            MixerAction::Normalize(enabled) => {
                draft.set_normalization_enabled(enabled);
                true
            }
            MixerAction::Targets(targets) => {
                draft.normalization_enabled() && draft.set_normalization_targets(targets)
            }
            MixerAction::ResetTargets => {
                draft.reset_normalization_targets();
                true
            }
            MixerAction::Container(container) => {
                draft.set_container(media, container);
                true
            }
            MixerAction::ResetGains => {
                draft.reset_track_gains();
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::audio_mix::media;
    use ::media::media::intake::SourceIdentity;

    #[test]
    fn mixer_normalization_and_output_survive_queue_round_trip() {
        use crate::app::{
            dialogs::{DialogOutcome, DialogTarget, FileDialogCompletion, InputDialogOrigin},
            discovery::{MediaToolsDiscovery, MediaToolsState},
        };
        use ::media::media::tools::MediaTools;
        let dir = tempfile::tempdir().unwrap();
        let mut source = media();
        source.path = dir.path().join("source.mkv");
        std::fs::write(&source.path, b"fixture").unwrap();
        let mut app = Application {
            discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
                dir.path().join("ffmpeg"),
                dir.path().join("ffprobe"),
            ))),
            ..Application::default()
        };
        app.open_test_source(
            SourceIdentity::read(&source.path).unwrap(),
            source,
            Operation::AudioMix,
        );
        let session = app.audio_mix_context().unwrap().0;
        let targets = LoudnessTargets::from_tenths(-205, -12, 75);
        assert!(!app.edit_audio_mix(session, MixerAction::Targets(targets)));
        assert!(app.edit_audio_mix(session, MixerAction::Normalize(true)));
        assert!(app.edit_audio_mix(session, MixerAction::Targets(targets)));
        assert!(app.edit_audio_mix(session, MixerAction::Normalize(false)));
        assert_eq!(
            app.audio_mix_context().unwrap().2.normalization_targets(),
            targets
        );
        assert!(app.edit_audio_mix(session, MixerAction::Normalize(true)));
        assert!(app.edit_audio_mix(session, MixerAction::Container(OutputContainer::Mkv)));
        let path = dir.path().join("custom mix.mkv");
        let origin = InputDialogOrigin::capture(&app);
        app.settle_native_dialog(
            origin,
            FileDialogCompletion {
                target: DialogTarget::AudioMixOutput {
                    session_id: session,
                },
                outcome: DialogOutcome::Selected(path.clone()),
            },
            || {},
        );
        assert_eq!(app.audio_mix_context().unwrap().2.output_path(), path);
        assert!(app.audio_mix_validation().unwrap().is_ok());
        assert!(app.enter_queue());
        app.return_from_queue();
        let (current_session, _, draft) = app.audio_mix_context().unwrap();
        assert_eq!(current_session, session);
        assert_eq!(draft.normalization_targets(), targets);
        assert_eq!(draft.output_path(), path);
        assert!(app.queue.scheduler().jobs().is_empty());
    }

    #[test]
    fn empty_and_single_track_sources_have_fresh_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = media();
        source.path = dir.path().join("empty.mkv");
        std::fs::write(&source.path, b"fixture").unwrap();
        let mut app = Application::default();
        let track = source.audio_streams.pop().unwrap();
        source.audio_streams.clear();
        app.open_test_source(
            SourceIdentity::read(&source.path).unwrap(),
            source.clone(),
            Operation::AudioMix,
        );
        let session = app.audio_mix_context().unwrap().0;
        assert!(app.edit_audio_mix(session, MixerAction::SelectAll));
        assert_eq!(app.audio_mix_context().unwrap().2.selected_count(), 0);
        assert!(!app.edit_audio_mix(session, MixerAction::Toggle(track.stream_index)));
        source.path = dir.path().join("single.mkv");
        std::fs::write(&source.path, b"fixture").unwrap();
        let id = track.stream_index;
        source.audio_streams.push(track);
        app.open_test_source(
            SourceIdentity::read(&source.path).unwrap(),
            source,
            Operation::AudioMix,
        );
        let (new_session, _, draft) = app.audio_mix_context().unwrap();
        assert_ne!(session, new_session);
        assert_eq!(draft.selected_count(), 1);
        assert!(draft.is_selected(id));
        assert_eq!(draft.track_gain(id), Some(TrackGain::ZERO));
        assert!(!app.edit_audio_mix(session, MixerAction::Clear));
    }

    #[test]
    fn track_edits_follow_the_accepted_source_and_preserve_other_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = media();
        source.path = dir.path().join("source.mkv");
        std::fs::write(&source.path, b"fixture").unwrap();
        let mut app = Application::default();
        app.open_test_source(
            SourceIdentity::read(&source.path).unwrap(),
            source.clone(),
            Operation::AudioMix,
        );
        let session = app.audio_mix_context().unwrap().0;
        let id = source.audio_streams[0].stream_index;
        let other = source.audio_streams[1].stream_index;
        let gain = TrackGain::from_tenths_db(-125);
        assert!(app.edit_audio_mix(session, MixerAction::Toggle(id)));
        assert!(app.edit_audio_mix(session, MixerAction::Gain(id, gain)));
        assert!(!app.edit_audio_mix(session, MixerAction::Gain(u32::MAX, gain)));
        assert!(app.edit_audio_mix(session, MixerAction::Clear));
        assert_eq!(app.audio_mix_context().unwrap().2.selected_count(), 0);
        assert!(app.edit_audio_mix(session, MixerAction::SelectAll));
        assert!(app.select_operation(Operation::Remux));
        assert!(!app.edit_audio_mix(session, MixerAction::ResetGains));
        assert!(app.select_operation(Operation::AudioMix));
        let (_, media, draft) = app.audio_mix_context().unwrap();
        assert_eq!(draft.track_gain(id), Some(gain));
        assert_eq!(draft.track_gain(other), Some(TrackGain::ZERO));
        assert!(
            draft
                .request(media)
                .selected_tracks
                .iter()
                .any(|track| track.stream_index == id && track.gain == gain)
        );
        assert!(app.edit_audio_mix(session, MixerAction::ResetGains));
        assert!(app.edit_audio_mix(session, MixerAction::ResetTargets));
        let (_, _, draft) = app.audio_mix_context().unwrap();
        assert_eq!(draft.track_gain(id), Some(TrackGain::ZERO));
        assert_eq!(draft.normalization_targets(), LoudnessTargets::default());
        assert_eq!(draft.selected_count(), source.audio_streams.len());
        app.close_source();
        assert!(!app.edit_audio_mix(session, MixerAction::Clear));
        app.open_test_source(
            SourceIdentity::read(&source.path).unwrap(),
            source,
            Operation::AudioMix,
        );
        assert_ne!(app.audio_mix_context().unwrap().0, session);
        assert!(!app.edit_audio_mix(session, MixerAction::Clear));
    }
}

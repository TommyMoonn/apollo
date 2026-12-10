//! Session-scoped extraction draft routing for source and waiting-job editors.
use super::{Application, NavigationState, Operation};
use ::media::{audio_extract::draft::AudioExtractDraft, media::model::MediaFile};

impl Application {
    pub(crate) fn audio_extract_context(&self) -> Option<(u64, &MediaFile, &AudioExtractDraft)> {
        match self.navigation() {
            NavigationState::SourceWorkspace {
                active_operation: Operation::AudioExtract,
            } => {
                let editor = self.source_workspace_editor()?;
                Some((editor.session_id, &editor.media, &editor.audio_extract))
            }
            NavigationState::BatchEdit => {
                let edit = self.shared_defaults_editor()?;
                (edit.active_operation == Operation::AudioExtract).then_some((
                    edit.session_id,
                    &edit.media,
                    &edit.audio_extract,
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn audio_extract_draft_mut(
        &mut self,
        session: u64,
    ) -> Option<(&MediaFile, &mut AudioExtractDraft)> {
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || self.audio_extract_context()?.0 != session
        {
            return None;
        }
        if self.navigation() == NavigationState::BatchEdit {
            let edit = self.shared_defaults_editor_mut(session)?;
            return Some((&edit.media, &mut edit.audio_extract));
        }
        self.operation_action_error = None;
        let editor = self.source_workspace_editor_mut()?;
        editor.error = None;
        editor.error_details_open = false;
        Some((&editor.media, &mut editor.audio_extract))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{
            dialogs::{
                DialogOutcome, DialogTarget, FileDialogCompletion, FileDialogRequest,
                InputDialogOrigin, OutputDraft,
            },
            discovery::{MediaToolsDiscovery, MediaToolsState},
        },
        test_fixtures::audio_extract::media,
    };
    use ::media::{
        audio_extract::model::AudioExtractFormat,
        media::{intake::SourceIdentity, tools::MediaTools},
    };
    use std::path::Path;

    fn ready_source() -> (tempfile::TempDir, Application, u64) {
        let root = tempfile::tempdir().unwrap();
        let mut media = media();
        media.path = root.path().join("source recording.mkv");
        std::fs::write(&media.path, b"fixture").unwrap();
        let mut app = Application {
            discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
                root.path().join("missing-ffmpeg"),
                root.path().join("missing-ffprobe"),
            ))),
            ..Application::default()
        };
        app.open_test_source(
            SourceIdentity::read(&media.path).unwrap(),
            media,
            Operation::AudioExtract,
        );
        let session = app
            .source_workspace_editor()
            .map(|editor| editor.session_id)
            .unwrap();
        (root, app, session)
    }

    #[test]
    fn normal_dialog_preserves_native_destination_and_rejects_retired_contexts() {
        let (root, mut app, session) = ready_source();
        let original = app.audio_extract_context().unwrap().2.clone();
        let origin = InputDialogOrigin::capture(&app);
        let complete = |app: &mut Application, id, outcome| {
            app.settle_native_dialog(
                origin,
                FileDialogCompletion {
                    target: DialogTarget::AudioExtractOutput { session_id: id },
                    outcome,
                },
                || {},
            )
        };
        complete(&mut app, session, DialogOutcome::Cancelled);
        assert_eq!(&original, app.audio_extract_context().unwrap().2);
        complete(
            &mut app,
            session,
            DialogOutcome::Failed("picker failed".into()),
        );
        assert_eq!(&original, app.audio_extract_context().unwrap().2);
        assert!(app.operation_action_error.is_some());
        let selected = root.path().join("sortie vidéo 你好.mka");
        complete(
            &mut app,
            session + 1,
            DialogOutcome::Selected(selected.clone()),
        );
        assert_eq!(&original, app.audio_extract_context().unwrap().2);
        complete(&mut app, session, DialogOutcome::Selected(selected.clone()));
        assert_eq!(
            app.audio_extract_context().unwrap().2.output_path(),
            selected
        );
        assert!(app.operation_action_error.is_none());
        assert_eq!(
            app.settings.output_directory(Path::new("missing")),
            Some(root.path().to_owned())
        );
        app.audio_extract_draft_mut(session)
            .unwrap()
            .1
            .set_format(AudioExtractFormat::Flac);
        assert_eq!(
            app.audio_extract_context().unwrap().2.output_path(),
            selected.with_extension("flac")
        );
        assert!(app.select_operation(Operation::AudioMix));
        assert!(app.select_operation(Operation::AudioExtract));
        complete(
            &mut app,
            session,
            DialogOutcome::Selected(root.path().join("stale.mka")),
        );
        assert_eq!(
            app.audio_extract_context().unwrap().2.output_path(),
            selected.with_extension("flac")
        );
        app.close_source();
        assert!(app.audio_extract_draft_mut(session).is_none());
    }

    #[test]
    fn no_audio_source_cannot_submit_or_select_video_stream() {
        let (_root, mut app, _) = ready_source();
        let mut media = app.source_workspace_media().unwrap().clone();
        media.audio_streams.clear();
        media
            .streams
            .retain(|stream| stream.kind != ::media::media::model::StreamKind::Audio);
        app.open_test_source(
            SourceIdentity::read(&media.path).unwrap(),
            media,
            Operation::AudioExtract,
        );
        let session = app
            .source_workspace_editor()
            .map(|editor| editor.session_id)
            .unwrap();
        let (media, draft) = app.audio_extract_draft_mut(session).unwrap();
        assert!(!draft.select_stream(media, 0));
        assert!(!draft.can_extract(media));
        assert!(app.start_blocker().is_some());
        assert!(app.queue.scheduler().jobs().is_empty());
    }

    #[test]
    fn invalid_filename_keeps_browse_directory_and_format() {
        let (root, mut app, session) = ready_source();
        let (_, draft) = app.audio_extract_draft_mut(session).unwrap();
        draft.set_custom_output_path(root.path().join("custom/name.mka"));
        draft.set_format(AudioExtractFormat::Aac);
        draft.set_output_filename_stem("CON".into());
        let FileDialogRequest::SaveOutput { options, .. } =
            OutputDraft::AudioExtract(draft).request(session)
        else {
            panic!("expected save dialog");
        };
        assert_eq!(options.initial_directory, Some(root.path().join("custom")));
        assert_eq!(options.format, crate::app::dialogs::OutputFormat::M4a);
        assert!(options.file_name.is_empty());
    }
}

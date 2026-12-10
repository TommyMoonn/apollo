//! Remux form routing. The accepted source and fixed queue editor own their drafts.
use super::{Application, NavigationState, Operation, dialogs::DialogOutcome};
use ::media::{
    media::{error::MediaError, model::MediaFile},
    remux::draft::RemuxDraft,
};

impl Application {
    pub(crate) fn remux_context(&self) -> Option<(u64, &MediaFile, &RemuxDraft)> {
        match self.navigation() {
            NavigationState::SourceWorkspace {
                active_operation: Operation::Remux,
            } => {
                let editor = self.source_workspace_editor()?;
                Some((editor.session_id, &editor.media, &editor.remux))
            }
            NavigationState::BatchEdit => {
                let edit = self.shared_defaults_editor()?;
                (edit.active_operation == Operation::Remux).then_some((
                    edit.session_id,
                    &edit.media,
                    &edit.remux,
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn remux_draft_mut(&mut self, session: u64) -> Option<&mut RemuxDraft> {
        if self.is_closing()
            || self.remux_context()?.0 != session
            || self.source_workspace_is_inspecting()
        {
            return None;
        }
        if self.navigation() == NavigationState::BatchEdit {
            return Some(&mut self.shared_defaults_editor_mut(session)?.remux);
        }
        self.operation_action_error = None;
        Some(&mut self.source_workspace_editor_mut()?.remux)
    }

    pub(crate) fn settle_source_remux_output(
        &mut self,
        session: u64,
        outcome: &DialogOutcome,
    ) -> bool {
        if self.active_operation() != Some(Operation::Remux)
            || self.remux_context().map(|context| context.0) != Some(session)
        {
            return false;
        }
        match outcome {
            DialogOutcome::Selected(path) => {
                let Some(draft) = self.remux_draft_mut(session) else {
                    return false;
                };
                draft.set_custom_output_path(path.clone());
                true
            }
            DialogOutcome::Failed(diagnostic) => {
                self.operation_action_error = Some((
                    Operation::Remux,
                    MediaError::output_picker_unavailable(diagnostic.clone()),
                ));
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{
            dialogs::{
                DialogTarget, FileDialogCompletion, FileDialogRequest, InputDialogOrigin,
                OutputDraft,
            },
            discovery::{MediaToolsDiscovery, MediaToolsState},
        },
        test_fixtures::remux::media,
    };
    use ::media::media::{container::MediaContainer, intake::SourceIdentity, tools::MediaTools};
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
            Operation::Remux,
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
        let original = app.remux_context().unwrap().2.clone();
        let origin = InputDialogOrigin::capture(&app);
        let complete = |app: &mut Application, id, outcome| {
            app.settle_native_dialog(
                origin,
                FileDialogCompletion {
                    target: DialogTarget::RemuxOutput { session_id: id },
                    outcome,
                },
                || {},
            )
        };
        complete(&mut app, session, DialogOutcome::Cancelled);
        assert_eq!(&original, app.remux_context().unwrap().2);
        complete(
            &mut app,
            session,
            DialogOutcome::Failed("picker failed".into()),
        );
        assert_eq!(&original, app.remux_context().unwrap().2);
        assert!(app.operation_action_error.is_some());
        let selected = root.path().join("sortie vidéo 你好.mkv");
        complete(
            &mut app,
            session + 1,
            DialogOutcome::Selected(selected.clone()),
        );
        assert_eq!(&original, app.remux_context().unwrap().2);
        complete(&mut app, session, DialogOutcome::Selected(selected.clone()));
        assert_eq!(app.remux_context().unwrap().2.output_path(), selected);
        assert!(app.operation_action_error.is_none());
        assert_eq!(
            app.settings.output_directory(Path::new("missing")),
            Some(root.path().to_owned())
        );
        app.remux_draft_mut(session)
            .unwrap()
            .set_container(MediaContainer::Mp4);
        assert_eq!(
            app.remux_context().unwrap().2.output_path(),
            selected.with_extension("mp4")
        );
        assert!(app.select_operation(Operation::AudioMix));
        assert!(app.select_operation(Operation::Remux));
        complete(
            &mut app,
            session,
            DialogOutcome::Selected(root.path().join("stale.mkv")),
        );
        assert_eq!(
            app.remux_context().unwrap().2.output_path(),
            selected.with_extension("mp4")
        );
        app.close_source();
        assert!(app.remux_draft_mut(session).is_none());
    }

    #[test]
    fn invalid_name_can_recover_through_browse_in_the_retained_directory() {
        let (root, mut app, session) = ready_source();
        let draft = app.remux_draft_mut(session).unwrap();
        draft.set_custom_output_path(root.path().join("custom/name.mkv"));
        draft.set_output_filename_stem("CON".into());
        let FileDialogRequest::SaveOutput { options, .. } =
            OutputDraft::Remux(draft).request(session)
        else {
            panic!("expected save dialog");
        };
        assert_eq!(options.initial_directory, Some(root.path().join("custom")));
        assert!(options.file_name.is_empty());
    }
}

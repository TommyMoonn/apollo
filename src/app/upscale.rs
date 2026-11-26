//! Source-scoped sizing draft routing. Submission and queue editing are not yet exposed.
use super::{Application, NavigationState, Operation};
use crate::{
    media::model::MediaFile,
    upscale::{draft::UpscaleDraft, model::UpscaleTarget},
};

impl Application {
    pub(crate) fn upscale_context(&self) -> Option<(u64, &MediaFile, &UpscaleDraft)> {
        if !matches!(
            self.navigation(),
            NavigationState::SourceWorkspace {
                active_operation: Operation::VideoUpscale
            }
        ) {
            return None;
        }
        Some((
            self.source.session_id()?,
            self.source.current()?,
            self.source.upscale.as_ref()?,
        ))
    }

    pub(crate) fn select_upscale_target(&mut self, session: u64, target: UpscaleTarget) -> bool {
        if self.is_closing()
            || self.source.is_inspecting()
            || self.upscale_context().map(|context| context.0) != Some(session)
        {
            return false;
        }
        let Some((media, draft)) = self.source.upscale_mut() else {
            return false;
        };
        if target.is_custom() {
            draft.select_custom_target(media);
        } else {
            draft.set_target(media, target);
        }
        true
    }

    pub(crate) fn set_upscale_boundary(&mut self, session: u64, width: u32, height: u32) -> bool {
        if self.is_closing()
            || self.source.is_inspecting()
            || !self
                .upscale_context()
                .is_some_and(|(id, _, draft)| id == session && draft.target().is_custom())
        {
            return false;
        }
        let Some((media, draft)) = self.source.upscale_mut() else {
            return false;
        };
        draft.set_custom_boundary(media, width, height);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{media::intake::SourceIdentity, upscale::draft::tests::media};

    #[test]
    fn sizing_draft_survives_navigation_and_rejects_retired_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = media(Some(1920), Some(1080));
        source.path = dir.path().join("source.mkv");
        std::fs::write(&source.path, b"source").unwrap();
        let identity = SourceIdentity::read(&source.path).unwrap();
        let mut app = Application::default();
        app.source.restore(identity.clone(), source.clone());
        app.enter_workspace(Operation::VideoUpscale);
        let session = app.upscale_context().unwrap().0;
        assert_eq!(
            app.upscale_context().unwrap().2.target(),
            UpscaleTarget::Uhd4k
        );
        let custom = UpscaleTarget::Custom {
            max_width: 0,
            max_height: 0,
        };
        assert!(app.select_upscale_target(session, custom));
        assert!(app.set_upscale_boundary(session, 3000, 2000));
        assert!(app.select_operation(Operation::Remux));
        assert!(!app.set_upscale_boundary(session, 4000, 2000));
        assert!(app.select_operation(Operation::VideoUpscale));
        assert!(app.select_upscale_target(session, UpscaleTarget::Uhd8k));
        assert!(app.select_upscale_target(session, custom));
        assert_eq!(
            app.upscale_context().unwrap().2.custom_boundary(),
            Some((3000, 2000))
        );
        app.source.restore(identity, source);
        assert!(!app.set_upscale_boundary(session, 6000, 4000));
        assert_eq!(
            app.upscale_context().unwrap().2.target(),
            UpscaleTarget::Uhd4k
        );
    }
}

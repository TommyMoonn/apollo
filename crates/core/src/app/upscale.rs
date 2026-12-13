//! Session-scoped Upscale draft routing for source and waiting-job editors.
use super::{Application, NavigationState, Operation};
use ::media::{
    media::model::MediaFile,
    upscale::{
        draft::UpscaleDraft,
        model::{EncoderQuality, UpscaleTarget, VideoCodec, VideoEncoderSelection},
    },
};

impl Application {
    pub fn upscale_context(&self) -> Option<(u64, Option<&MediaFile>, &UpscaleDraft)> {
        match self.navigation() {
            NavigationState::SourceWorkspace {
                active_operation: Operation::VideoUpscale,
            } => self.queue.entries.operation_draft(
                self.source_entry?,
                |editor| &editor.upscale,
                |drafts| &drafts.upscale,
            ),
            _ => None,
        }
    }

    pub fn upscale_draft_mut(
        &mut self,
        session: u64,
    ) -> Option<(Option<&MediaFile>, &mut UpscaleDraft)> {
        if self.is_closing() || self.upscale_context()?.0 != session {
            return None;
        }
        self.operation_action_error = None;
        self.queue_action_error = None;
        self.queue.entries.operation_draft_mut(
            self.source_entry?,
            |editor| (&editor.media, &mut editor.upscale),
            |drafts| &mut drafts.upscale,
        )
    }

    pub fn select_upscale_target(&mut self, session: u64, target: UpscaleTarget) -> bool {
        if self.is_closing() || self.upscale_context().map(|context| context.0) != Some(session) {
            return false;
        }
        let path = self
            .source_workspace_path()
            .map(std::path::Path::to_path_buf);
        if target.is_custom() && self.source_workspace_media().is_none() {
            return false;
        }
        let Some((media, draft)) = self.upscale_draft_mut(session) else {
            return false;
        };
        if let Some(media) = media {
            if target.is_custom() {
                draft.select_custom_target(media);
            } else {
                draft.set_target(media, target);
            }
        } else if let Some(path) = path {
            draft.set_provisional_target(&path, target);
        } else {
            return false;
        }
        true
    }

    pub fn set_upscale_boundary(&mut self, session: u64, width: u32, height: u32) -> bool {
        if self.is_closing()
            || self.source_workspace_media().is_none()
            || !self
                .upscale_context()
                .is_some_and(|(id, _, draft)| id == session && draft.target().is_custom())
        {
            return false;
        }
        let Some((media, draft)) = self.upscale_draft_mut(session) else {
            return false;
        };
        let Some(media) = media else {
            return false;
        };
        draft.set_custom_boundary(media, width, height);
        true
    }
    pub fn select_upscale_codec(&mut self, session: u64, codec: VideoCodec) -> bool {
        self.edit_upscale_encoding(session, |draft| draft.set_codec(codec))
    }

    pub fn select_upscale_encoder(
        &mut self,
        session: u64,
        selection: VideoEncoderSelection,
    ) -> bool {
        self.edit_upscale_encoding(session, |draft| draft.set_encoder_selection(selection))
    }

    pub fn set_upscale_quality(
        &mut self,
        session: u64,
        codec: VideoCodec,
        quality: EncoderQuality,
    ) -> bool {
        // A delayed edit must not change a different codec or newly resolved backend.
        let Some((id, _, draft)) = self.upscale_context() else {
            return false;
        };
        let encoder = draft
            .encoder_state(self.discovery.upscale_capabilities())
            .and_then(Result::ok);
        let Some(encoder) = encoder else {
            return false;
        };
        if id != session
            || draft.codec() != codec
            || !matches!(
                (encoder.quality, quality),
                (EncoderQuality::Cpu(_), EncoderQuality::Cpu(_))
                    | (
                        EncoderQuality::NvidiaNvenc(_),
                        EncoderQuality::NvidiaNvenc(_)
                    )
            )
        {
            return false;
        }
        self.edit_upscale_encoding(session, |draft| match quality {
            EncoderQuality::Cpu(value) => draft.set_cpu_quality(codec, value),
            EncoderQuality::NvidiaNvenc(value) => draft.set_nvenc_quality(codec, value),
        })
    }

    fn edit_upscale_encoding(
        &mut self,
        session: u64,
        edit: impl FnOnce(&mut UpscaleDraft),
    ) -> bool {
        if self.is_closing() || self.upscale_context().map(|context| context.0) != Some(session) {
            return false;
        }
        let Some((_, draft)) = self.upscale_draft_mut(session) else {
            return false;
        };
        edit(draft);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::upscale::{capabilities, media};
    use ::media::media::intake::SourceIdentity;

    #[test]
    fn encoding_edits_follow_current_codec_and_discovery_generation() {
        use ::media::{
            media::tools::{MediaTools, VideoEncoderCapability},
            upscale::model::{CpuQuality, NvencQuality},
        };
        use std::{sync::mpsc, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let mut source = media(Some(1920), Some(1080));
        source.path = dir.path().join("source.mkv");
        std::fs::write(&source.path, b"source").unwrap();
        let identity = SourceIdentity::read(&source.path).unwrap();
        let mut app = Application::default();
        app.open_test_source(identity.clone(), source.clone(), Operation::VideoUpscale);
        let session = app.upscale_context().unwrap().0;
        let (wake, notifications) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let timeout = Duration::from_secs(10);
        assert!(app.discovery.start_with(
            move || {
                let _ = wake.send(());
            },
            || Ok(MediaTools::new("ffmpeg", "ffprobe")),
            move |_| {
                gate.recv_timeout(timeout).unwrap();
                capabilities(
                    VideoEncoderCapability::Available,
                    VideoEncoderCapability::EncoderNotCompiled,
                )
            },
        ));
        notifications.recv_timeout(timeout).unwrap();
        assert!(app.discovery.poll());
        assert!(app.discovery.is_pending());

        let cpu = EncoderQuality::Cpu(CpuQuality::new(22).unwrap());
        let nvenc = EncoderQuality::NvidiaNvenc(NvencQuality::new(17).unwrap());
        assert!(!app.set_upscale_quality(session, VideoCodec::H264, nvenc));
        assert!(app.select_upscale_encoder(session, VideoEncoderSelection::Cpu));
        assert!(app.set_upscale_quality(session, VideoCodec::H264, cpu));
        assert!(app.select_upscale_codec(session, VideoCodec::H265));
        assert!(!app.set_upscale_quality(session, VideoCodec::H264, cpu));
        assert!(app.select_upscale_encoder(session, VideoEncoderSelection::Auto));
        release.send(()).unwrap();
        notifications.recv_timeout(timeout).unwrap();
        assert!(app.discovery.poll());

        assert!(app.set_upscale_quality(session, VideoCodec::H265, cpu));
        assert!(!app.set_upscale_quality(session, VideoCodec::H265, nvenc));
        assert!(app.select_upscale_codec(session, VideoCodec::H264));
        assert!(!app.set_upscale_quality(session, VideoCodec::H264, cpu));
        assert!(app.set_upscale_quality(session, VideoCodec::H264, nvenc));
        assert!(app.select_operation(Operation::Remux));
        assert!(!app.select_upscale_encoder(session, VideoEncoderSelection::Cpu));
        assert!(app.select_operation(Operation::VideoUpscale));
        let draft = app.upscale_context().unwrap().2;
        assert_eq!(draft.cpu_quality(VideoCodec::H264).value(), 22);
        assert_eq!(draft.cpu_quality(VideoCodec::H265).value(), 22);
        assert_eq!(draft.nvenc_quality(VideoCodec::H264).value(), 17);
        assert_eq!(draft.nvenc_quality(VideoCodec::H265), NvencQuality::DEFAULT);
        app.open_test_source(identity, source, Operation::VideoUpscale);
        assert!(!app.select_upscale_codec(session, VideoCodec::H265));
        assert!(!app.set_upscale_quality(session, VideoCodec::H264, nvenc));
    }

    #[test]
    fn sizing_draft_survives_navigation_and_rejects_retired_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = media(Some(1920), Some(1080));
        source.path = dir.path().join("source.mkv");
        std::fs::write(&source.path, b"source").unwrap();
        let identity = SourceIdentity::read(&source.path).unwrap();
        let mut app = Application::default();
        app.open_test_source(identity.clone(), source.clone(), Operation::VideoUpscale);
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
        app.open_test_source(identity, source, Operation::VideoUpscale);
        assert!(!app.set_upscale_boundary(session, 6000, 4000));
        assert_eq!(
            app.upscale_context().unwrap().2.target(),
            UpscaleTarget::Uhd4k
        );
    }
}

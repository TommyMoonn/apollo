//! Source-scoped sizing and encoding draft routing. Submission and queue editing are not yet exposed.
use super::{Application, NavigationState, Operation};
use crate::{
    media::model::MediaFile,
    upscale::{
        draft::UpscaleDraft,
        model::{EncoderQuality, UpscaleTarget, VideoCodec, VideoEncoderSelection},
    },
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
    pub(crate) fn select_upscale_codec(&mut self, session: u64, codec: VideoCodec) -> bool {
        self.edit_upscale_encoding(session, |draft| draft.set_codec(codec))
    }

    pub(crate) fn select_upscale_encoder(
        &mut self,
        session: u64,
        selection: VideoEncoderSelection,
    ) -> bool {
        self.edit_upscale_encoding(session, |draft| draft.set_encoder_selection(selection))
    }

    pub(crate) fn set_upscale_quality(
        &mut self,
        session: u64,
        codec: VideoCodec,
        quality: EncoderQuality,
    ) -> bool {
        // A delayed edit must not change a different codec or newly resolved backend.
        let Some((id, media, draft)) = self.upscale_context() else {
            return false;
        };
        let Some(capabilities) = self.discovery.upscale_capabilities() else {
            return false;
        };
        let Some(encoder) = draft
            .request_for_capabilities(media, capabilities)
            .and_then(|request| request.resolve_video_encoder().ok())
        else {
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
        if self.is_closing()
            || self.source.is_inspecting()
            || self.upscale_context().map(|context| context.0) != Some(session)
        {
            return false;
        }
        let Some((_, draft)) = self.source.upscale_mut() else {
            return false;
        };
        edit(draft);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{media::intake::SourceIdentity, upscale::draft::tests::media};

    #[test]
    fn encoding_edits_follow_current_codec_and_discovery_generation() {
        use crate::{
            media::tools::{MediaTools, VideoEncoderCapabilities, VideoEncoderCapability},
            upscale::model::{CpuQuality, NvencQuality},
        };
        use std::{sync::mpsc, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let mut source = media(Some(1920), Some(1080));
        source.path = dir.path().join("source.mkv");
        std::fs::write(&source.path, b"source").unwrap();
        let identity = SourceIdentity::read(&source.path).unwrap();
        let mut app = Application::default();
        app.source.restore(identity.clone(), source.clone());
        app.enter_workspace(Operation::VideoUpscale);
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
                VideoEncoderCapabilities {
                    h264_nvenc: VideoEncoderCapability::Available,
                    h265_nvenc: VideoEncoderCapability::EncoderNotCompiled,
                }
            },
        ));
        notifications.recv_timeout(timeout).unwrap();
        assert!(!app.discovery.poll());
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
        app.source.restore(identity, source);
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

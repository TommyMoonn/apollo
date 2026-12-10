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
    pub(crate) fn upscale_context(&self) -> Option<(u64, &MediaFile, &UpscaleDraft)> {
        match self.navigation() {
            NavigationState::SourceWorkspace {
                active_operation: Operation::VideoUpscale,
            } => {
                let editor = self.source_workspace_editor()?;
                Some((editor.session_id, &editor.media, &editor.upscale))
            }
            NavigationState::BatchEdit => {
                let edit = self.shared_defaults_editor()?;
                (edit.active_operation == Operation::VideoUpscale).then_some((
                    edit.session_id,
                    &edit.media,
                    &edit.upscale,
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn upscale_draft_mut(
        &mut self,
        session: u64,
    ) -> Option<(&MediaFile, &mut UpscaleDraft)> {
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || self.upscale_context()?.0 != session
        {
            return None;
        }
        if self.navigation() == NavigationState::BatchEdit {
            let edit = self.shared_defaults_editor_mut(session)?;
            return Some((&edit.media, &mut edit.upscale));
        }
        self.operation_action_error = None;
        let editor = self.source_workspace_editor_mut()?;
        editor.error = None;
        editor.error_details_open = false;
        Some((&editor.media, &mut editor.upscale))
    }

    pub(crate) fn select_upscale_target(&mut self, session: u64, target: UpscaleTarget) -> bool {
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || self.upscale_context().map(|context| context.0) != Some(session)
        {
            return false;
        }
        let Some((media, draft)) = self.upscale_draft_mut(session) else {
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
            || self.source_workspace_is_inspecting()
            || !self
                .upscale_context()
                .is_some_and(|(id, _, draft)| id == session && draft.target().is_custom())
        {
            return false;
        }
        let Some((media, draft)) = self.upscale_draft_mut(session) else {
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
        let encoder = if self.shared_defaults_editor().is_some() {
            shared_quality(draft, capabilities)
        } else {
            draft
                .request_for_capabilities(media, capabilities)
                .and_then(|request| request.resolve_video_encoder().ok())
        };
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
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || self.upscale_context().map(|context| context.0) != Some(session)
        {
            return false;
        }
        let Some((_, draft)) = self.upscale_draft_mut(session) else {
            return false;
        };
        edit(draft);
        true
    }
}

/// The shared defaults editor has no source format or dimensions to validate.
pub(crate) fn shared_quality(
    draft: &UpscaleDraft,
    capabilities: ::media::upscale::draft::UpscaleEncoderCapabilities<'_>,
) -> Option<::media::upscale::model::ResolvedVideoEncoder> {
    use ::media::media::tools::VideoEncoderCapability;
    use ::media::upscale::{
        draft::UpscaleEncoderCapabilities,
        model::{ResolvedVideoEncoder, VideoEncoderBackend, capability_for_codec},
    };
    let codec = draft.codec();
    let backend = match draft.encoder_selection() {
        VideoEncoderSelection::Cpu => VideoEncoderBackend::Cpu,
        VideoEncoderSelection::NvidiaNvenc => VideoEncoderBackend::NvidiaNvenc,
        VideoEncoderSelection::Auto => match capabilities {
            UpscaleEncoderCapabilities::Checking => return None,
            UpscaleEncoderCapabilities::Ready(capabilities) => {
                if *capability_for_codec(capabilities, codec) == VideoEncoderCapability::Available {
                    VideoEncoderBackend::NvidiaNvenc
                } else {
                    VideoEncoderBackend::Cpu
                }
            }
        },
    };
    Some(ResolvedVideoEncoder {
        backend,
        quality: match backend {
            VideoEncoderBackend::Cpu => EncoderQuality::Cpu(draft.cpu_quality(codec)),
            VideoEncoderBackend::NvidiaNvenc => {
                EncoderQuality::NvidiaNvenc(draft.nvenc_quality(codec))
            }
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::upscale::media;
    use ::media::media::intake::SourceIdentity;

    #[test]
    fn encoding_edits_follow_current_codec_and_discovery_generation() {
        use ::media::{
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
                VideoEncoderCapabilities {
                    h264_nvenc: VideoEncoderCapability::Available,
                    h265_nvenc: VideoEncoderCapability::EncoderNotCompiled,
                }
            },
        ));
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

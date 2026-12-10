//! Session-scoped Upscale draft routing for source and waiting-job editors.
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
        match self.navigation() {
            NavigationState::SourceWorkspace {
                active_operation: Operation::VideoUpscale,
            } => {
                if self.source_entry.is_some() {
                    let editor = self.source_workspace_editor()?;
                    Some((editor.session_id, &editor.media, &editor.upscale))
                } else {
                    Some((
                        self.source.session_id()?,
                        self.source.current()?,
                        self.source.upscale.as_ref()?,
                    ))
                }
            }
            NavigationState::QueueEdit { .. } => {
                let edit = self.queue_edit()?;
                (edit.active_operation == Operation::VideoUpscale).then_some((
                    edit.session_id,
                    &edit.media,
                    &edit.upscale,
                ))
            }
            NavigationState::BatchEdit => {
                let edit = &self.active_batch_editor()?.editor;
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
            let edit = self.batch_editor_mut(session)?;
            return Some((&edit.media, &mut edit.upscale));
        }
        if matches!(self.navigation(), NavigationState::QueueEdit { .. }) {
            let edit = self.queue_edit_mut()?;
            edit.editor.error = None;
            edit.editor.error_details_open = false;
            return Some((&edit.editor.media, &mut edit.editor.upscale));
        }
        self.queue_confirmation = None;
        self.operation_action_error = None;
        if self.source_entry.is_some() {
            let editor = self.source_workspace_editor_mut()?;
            editor.error = None;
            editor.error_details_open = false;
            Some((&editor.media, &mut editor.upscale))
        } else {
            self.source.upscale_mut()
        }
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
    capabilities: crate::upscale::draft::UpscaleEncoderCapabilities<'_>,
) -> Option<crate::upscale::model::ResolvedVideoEncoder> {
    use crate::media::tools::VideoEncoderCapability;
    use crate::upscale::{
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
    use crate::{media::intake::SourceIdentity, upscale::draft::tests::media};

    #[test]
    fn output_and_queue_editor_preserve_request_and_revalidate_capability() {
        use crate::{
            app::{
                QueueEditOrigin,
                dialogs::{
                    DialogOutcome, DialogTarget, FileDialogCompletion, FileDialogRequest,
                    InputDialogOrigin, OutputDraft, OutputFormat,
                },
                discovery::{MediaToolsDiscovery, MediaToolsState},
                queue::QueueSubmission,
            },
            media::{
                process::MediaProcessWake,
                tools::{MediaTools, VideoEncoderCapability},
            },
            queue::{QueueRunState, QueuedOperation},
            upscale::model::{CpuQuality, NvencQuality},
        };
        let dir = tempfile::tempdir().unwrap();
        let mut source = media(Some(1920), Some(1080));
        source.path = dir.path().join("source.mkv");
        std::fs::write(&source.path, b"source").unwrap();
        let mut tools = MediaTools::new(
            dir.path().join("missing-ffmpeg"),
            dir.path().join("missing-ffprobe"),
        );
        tools.video_encoders.h265_nvenc = VideoEncoderCapability::Available;
        let mut app = Application {
            discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(tools.clone())),
            ..Application::default()
        };
        app.source
            .restore(SourceIdentity::read(&source.path).unwrap(), source);
        app.enter_workspace(Operation::VideoUpscale);
        let session = app.upscale_context().unwrap().0;
        assert!(app.select_upscale_target(
            session,
            UpscaleTarget::Custom {
                max_width: 0,
                max_height: 0
            }
        ));
        assert!(app.set_upscale_boundary(session, 3000, 2000));
        assert!(app.select_upscale_codec(session, VideoCodec::H265));
        let nvenc = EncoderQuality::NvidiaNvenc(NvencQuality::new(19).unwrap());
        assert!(app.set_upscale_quality(session, VideoCodec::H265, nvenc));
        let path = dir.path().join("sortie vidéo 你好.mkv");
        let origin = InputDialogOrigin::capture(&app);
        let complete = |app: &mut Application, outcome| {
            app.settle_native_dialog(
                origin,
                FileDialogCompletion {
                    target: DialogTarget::UpscaleOutput {
                        session_id: session,
                    },
                    outcome,
                },
                || {},
            );
        };
        let original = app.upscale_context().unwrap().2.clone();
        complete(&mut app, DialogOutcome::Cancelled);
        assert_eq!(app.upscale_context().unwrap().2, &original);
        complete(&mut app, DialogOutcome::Selected(path.clone()));
        let output = path.with_extension("mp4");
        assert_eq!(app.upscale_context().unwrap().2.output_path(), output);
        let never_launch = || panic!("deferred submission must not start the stopped queue");
        assert!(app.submit_operation(
            Operation::VideoUpscale,
            session,
            QueueSubmission::AddToQueue,
            never_launch
        ));
        let job = &app.queue.scheduler().jobs()[0];
        let id = job.id();
        let request = job.operation().clone();
        let QueuedOperation::Upscale(queued) = &request else {
            panic!("expected Upscale request");
        };
        assert_eq!(queued.nvenc_capability, VideoEncoderCapability::Available);
        assert_eq!(queued.resolve_video_encoder().unwrap().quality, nvenc);
        assert_eq!(queued.output, output);
        assert_eq!(app.queue.scheduler().run_state(), QueueRunState::Stopped);
        assert!(!app.submit_operation(
            Operation::VideoUpscale,
            session,
            QueueSubmission::ProcessNow,
            MediaProcessWake::default
        ));
        app.upscale_draft_mut(session)
            .unwrap()
            .1
            .set_output_filename_stem("CON".into());
        assert!(!app.submit_operation(
            Operation::VideoUpscale,
            session,
            QueueSubmission::AddToQueue,
            never_launch
        ));
        assert_eq!(app.queue.scheduler().jobs().len(), 1);
        let FileDialogRequest::SaveOutput { options, .. } =
            OutputDraft::Upscale(app.upscale_context().unwrap().2).request(session)
        else {
            panic!("expected save dialog");
        };
        assert_eq!(options.initial_directory, Some(dir.path().to_path_buf()));
        assert_eq!(options.format, OutputFormat::Mp4);
        assert!(options.file_name.is_empty());
        // A second pending job owns a different requested destination.
        app.upscale_draft_mut(session)
            .unwrap()
            .1
            .set_output_filename_stem("reserved".into());
        assert!(app.submit_operation(
            Operation::VideoUpscale,
            session,
            QueueSubmission::AddToQueue,
            never_launch
        ));
        app.upscale_draft_mut(session)
            .unwrap()
            .1
            .set_output_filename_stem("CON".into());

        assert!(app.enter_queue());
        let origin = QueueEditOrigin::Queue(app.queue_origin().unwrap());
        let edit = app.prepare_queue_edit(id, origin).unwrap();
        app.activate_queue_edit(edit, origin);
        let (edit_session, media, draft) = app.upscale_context().unwrap();
        assert_ne!(session, edit_session);
        assert_eq!(
            draft
                .request_for_capabilities(media, app.discovery.upscale_capabilities().unwrap())
                .unwrap(),
            *queued
        );
        assert!(app.upscale_draft_mut(session).is_none());
        tools.video_encoders.h265_nvenc = VideoEncoderCapability::EncoderNotCompiled;
        app.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Ready(tools));
        assert!(app.select_upscale_encoder(edit_session, VideoEncoderSelection::NvidiaNvenc));
        assert!(!app.save_queue_edit());
        assert_eq!(app.queue.scheduler().jobs()[0].operation(), &request);
        assert!(app.select_upscale_encoder(edit_session, VideoEncoderSelection::Auto));
        let cpu = EncoderQuality::Cpu(CpuQuality::new(24).unwrap());
        assert!(app.set_upscale_quality(edit_session, VideoCodec::H265, cpu));
        app.upscale_draft_mut(edit_session)
            .unwrap()
            .1
            .set_output_filename_stem("reserved".into());
        assert!(!app.save_queue_edit());
        assert_eq!(app.queue.scheduler().jobs()[0].operation(), &request);
        assert!(app.queue_edit().unwrap().error.is_some());
        app.upscale_draft_mut(edit_session)
            .unwrap()
            .1
            .set_output_filename_stem("CON".into());
        assert!(!app.save_queue_edit());
        assert_eq!(app.queue.scheduler().jobs()[0].operation(), &request);
        app.upscale_draft_mut(edit_session)
            .unwrap()
            .1
            .set_output_filename_stem("revised".into());
        assert!(app.save_queue_edit());
        let job = &app.queue.scheduler().jobs()[0];
        assert_eq!(job.id(), id);
        let QueuedOperation::Upscale(saved) = job.operation() else {
            panic!("expected Upscale request");
        };
        assert_eq!(saved.target, queued.target);
        assert_eq!(saved.codec, queued.codec);
        assert_eq!(saved.resolve_video_encoder().unwrap().quality, cpu);
        assert_eq!(
            saved.encoder_settings.nvenc_quality(VideoCodec::H265),
            NvencQuality::new(19).unwrap()
        );
        assert_eq!(saved.output, dir.path().join("revised.mp4"));
        assert!(app.finish_queue_edit().is_some());
        let edit = app.prepare_queue_edit(id, origin).unwrap();
        app.activate_queue_edit(edit, origin);
        let cancel_session = app.upscale_context().unwrap().0;
        app.upscale_draft_mut(cancel_session)
            .unwrap()
            .1
            .set_output_filename_stem("discard".into());
        assert!(app.finish_queue_edit().is_some());
        assert_eq!(
            app.queue.scheduler().jobs()[0].operation().output(),
            dir.path().join("revised.mp4")
        );
        assert!(app.upscale_draft_mut(cancel_session).is_none());
        app.return_from_queue();
        assert_eq!(
            app.upscale_context().unwrap().2.output_filename_stem(),
            "CON"
        );
        app.queue_action(
            crate::app::QueueAction::CancelQueue,
            MediaProcessWake::default,
        );
        assert_eq!(
            app.queue.scheduler().jobs()[0].state(),
            &crate::queue::QueueJobState::Cancelled
        );
        app.upscale_draft_mut(session)
            .unwrap()
            .1
            .set_output_filename_stem("immediate".into());
        assert!(app.submit_operation(
            Operation::VideoUpscale,
            session,
            QueueSubmission::ProcessNow,
            MediaProcessWake::default
        ));
        assert!(matches!(app.navigation(), NavigationState::Queue { .. }));
        assert_eq!(app.queue.scheduler().jobs().len(), 3);
        assert!(
            app.queue
                .scheduler()
                .jobs()
                .iter()
                .all(|job| job.state().is_terminal())
        );
    }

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

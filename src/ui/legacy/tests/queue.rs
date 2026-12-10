use super::*;

#[test]
fn queue_edit_reuses_workspace_without_source_or_execution_actions() {
    let (directory, path) = temp_file("queue-edit-surface");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let job_id = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    app.enter_queue();
    assert!(app.handle_queue_action(QueueAction::Edit(job_id)));
    let context = egui::Context::default();
    fonts::install(&context);
    theme::install(&context);

    let mut output = context.run_ui(Default::default(), |ui| app.show_navigation(ui));
    output.textures_delta.clear();

    for label in [
        "Editing queued item",
        "Audio Mix",
        "Upscale",
        "Remux",
        "Audio Extract",
        "Frame Capture",
        "Save changes",
        "Cancel edit",
    ] {
        assert!(output_contains_text(&output, label), "missing {label:?}");
    }
    for label in ["Change file", "Close source", "Add to queue"] {
        assert!(
            !output_contains_text(&output, label),
            "unexpected {label:?}"
        );
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_cancel_requires_confirmation_and_dismissal_keeps_waiting_jobs() {
    let (directory, path) = temp_file("queue-cancel-confirmation");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    app.enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    app.enter_queue();

    app.handle_queue_view_action(QueueAction::CancelQueue);
    assert!(app.confirm_cancel_queue);
    assert_eq!(
        app.core.queue.scheduler().jobs()[0].state(),
        &QueueJobState::Waiting
    );
    app.resolve_queue_cancellation(false);
    assert!(!app.confirm_cancel_queue);
    assert_eq!(
        app.core.queue.scheduler().jobs()[0].state(),
        &QueueJobState::Waiting
    );

    app.handle_queue_view_action(QueueAction::CancelQueue);
    app.resolve_queue_cancellation(true);
    assert!(!app.confirm_cancel_queue);
    assert_eq!(
        app.core.queue.scheduler().jobs()[0].state(),
        &QueueJobState::Cancelled
    );
    assert_eq!(
        app.core.queue.scheduler().run_state(),
        QueueRunState::Stopped
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_retry_action_retains_history_and_exposes_rejection() {
    let (directory, path) = temp_file("queue-retry-action");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let original = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    app.enter_queue();
    assert!(app.core.queue.cancel());
    let history = app.core.queue.scheduler().jobs()[0].clone();
    assert!(app.handle_queue_action(QueueAction::Retry(original)));
    let jobs = app.core.queue.scheduler().jobs().to_vec();
    assert_eq!(jobs[0], history);
    assert_ne!(jobs[1].id(), original);
    assert_eq!(jobs[1].state(), &QueueJobState::Waiting);
    assert!(!app.core.queue.scheduler().is_started());
    assert!(!app.handle_queue_action(QueueAction::Retry(original)));
    let error = app
        .core
        .queue_action_error
        .clone()
        .expect("retry rejection");
    assert_eq!(app.core.queue.scheduler().jobs(), jobs);
    assert!(!app.handle_queue_action(QueueAction::None));
    assert_eq!(app.core.queue_action_error.as_deref(), Some(error.as_str()));
    let context = egui::Context::default();
    fonts::install(&context);
    theme::install(&context);
    let mut output = context.run_ui(Default::default(), |ui| app.show_navigation(ui));
    output.textures_delta.clear();
    assert!(output_contains_text(&output, &error));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_edit_rejects_reserved_destination_and_retains_draft() {
    let (directory, path) = temp_file("queue-edit-failure");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let first = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    app.state
        .remux
        .as_mut()
        .unwrap()
        .selection
        .set_custom_output_path(directory.join("second.mkv"));
    let second = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    let duplicate_output = app.core.queue.scheduler().jobs()[1]
        .operation()
        .output()
        .to_path_buf();
    app.enter_queue();
    assert!(app.handle_queue_action(QueueAction::Edit(first)));
    app.core
        .queue_edit_mut()
        .unwrap()
        .remux
        .set_custom_output_path(duplicate_output.clone());
    let before = app.core.queue.scheduler().jobs().to_vec();
    assert!(!app.save_queue_edit());
    assert_eq!(app.core.queue.scheduler().jobs(), before);
    let edit = app.core.queue_edit().unwrap();
    assert!(
        edit.error
            .as_ref()
            .unwrap()
            .diagnostic()
            .unwrap()
            .contains("reserved")
    );
    assert_eq!(
        edit.remux.validated_request(&edit.media).unwrap().output,
        duplicate_output
    );
    assert!(app.finish_queue_edit());
    assert_eq!(app.core.queue.scheduler().jobs(), before);
    assert_eq!(app.core.queue.scheduler().jobs()[1].id(), second);
    assert!(app.core.queue_edit().is_none());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_reorder_actions_move_only_the_requested_waiting_item() {
    let (directory, path) = temp_file("queue-reorder-actions");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let first = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    app.state
        .remux
        .as_mut()
        .unwrap()
        .selection
        .set_custom_output_path(directory.join("later.mkv"));
    let second = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();

    assert!(
        app.handle_queue_action(
            crate::ui::queue::WaitingAction::Earlier
                .command(second)
                .unwrap()
        )
    );
    assert_eq!(app.core.queue.scheduler().jobs()[0].id(), second);
    assert_eq!(app.core.queue.scheduler().jobs()[1].id(), first);
    assert!(
        app.handle_queue_action(
            crate::ui::queue::WaitingAction::Later
                .command(second)
                .unwrap()
        )
    );
    assert_eq!(app.core.queue.scheduler().jobs()[0].id(), first);
    assert_eq!(app.core.queue.scheduler().jobs()[1].id(), second);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_remove_and_clear_actions_respect_job_state() {
    let (directory, path) = temp_file("queue-row-actions");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    let waiting = app
        .enqueue_current_operation(Operation::AudioMix)
        .unwrap()
        .unwrap();

    assert!(app.handle_queue_action(QueueAction::Remove(waiting)));
    assert!(app.core.queue.scheduler().jobs().is_empty());

    let terminal = app
        .enqueue_current_operation(Operation::AudioMix)
        .unwrap()
        .unwrap();
    assert!(app.core.queue.cancel());
    assert!(!app.handle_queue_action(QueueAction::Remove(terminal)));
    assert!(app.handle_queue_action(QueueAction::ClearFinished));
    assert!(app.core.queue.scheduler().jobs().is_empty());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_terminal_failure_does_not_replace_the_ready_source_session() {
    let (directory, path) = temp_file("queue-session");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let session_id = app.state.remux.as_ref().unwrap().session_id;
    let job_id = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();

    assert!(app.handle_queue_action(QueueAction::Start));

    assert_workspace(&app.core, Operation::Remux);
    assert_eq!(app.state.remux.as_ref().unwrap().session_id, session_id);
    assert_eq!(app.core.queue.scheduler().jobs()[0].id(), job_id);
    assert!(matches!(
        app.core.queue.scheduler().jobs()[0].state(),
        QueueJobState::Failed(QueueJobFailure::ProcessStart(_))
    ));
    assert!(app.core.queue_start_allowed());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_back_retains_terminal_history_across_source_changes() {
    let (directory, path) = temp_file("queue-back-history");
    let mut app = app();
    populate_cancelled_and_failed_queue_history(&mut app, &path, &directory);
    app.enter_queue();

    assert!(app.handle_queue_action(QueueAction::Back));
    app.select_tool(Operation::AudioMix);
    app.close_source();
    let replacement = directory.join("replacement.mkv");
    fs::write(&replacement, b"replacement").unwrap();
    app.load_media_path_with_probe(&replacement, |path| Ok(media(path)));
    app.enter_queue();

    assert_eq!(app.core.queue.scheduler().jobs().len(), 2);
    assert!(matches!(
        app.core.queue.scheduler().jobs()[0].state(),
        QueueJobState::Cancelled
    ));
    assert!(matches!(
        app.core.queue.scheduler().jobs()[1].state(),
        QueueJobState::Failed(_)
    ));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_add_files_preserves_terminal_history_until_explicit_clear() {
    let (directory, path) = temp_file("queue-add-files-history");
    let mut app = app();
    populate_cancelled_and_failed_queue_history(&mut app, &path, &directory);
    app.enter_queue();

    let (wake_tx, wake_rx) = mpsc::channel();
    app.file_dialog = FileDialogOwner::new_for_test(
        move || {
            let _ = wake_tx.send(());
        },
        || Ok(|_: &FileDialogRequest| Ok(None)),
    );
    let origin = app.core.navigation();
    assert!(app.handle_queue_action(QueueAction::AddFiles));
    wake_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    app.poll_file_dialog();
    assert!(!app.file_dialog.is_pending());
    assert_eq!(app.core.navigation(), origin);

    assert_eq!(app.core.queue.scheduler().jobs().len(), 2);
    assert!(matches!(
        app.core.queue.scheduler().jobs()[0].state(),
        QueueJobState::Cancelled
    ));
    assert!(matches!(
        app.core.queue.scheduler().jobs()[1].state(),
        QueueJobState::Failed(_)
    ));
    assert!(app.handle_queue_action(QueueAction::ClearFinished));
    assert!(app.core.queue.scheduler().jobs().is_empty());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_edit_hydrates_the_queued_request_and_cancel_preserves_it() {
    let (directory, path) = temp_file("queue-edit-cancel");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let custom_output = directory.join("queued-custom.mp4");
    let selection = &mut app.state.remux.as_mut().unwrap().selection;
    selection.set_container(MediaContainer::Mp4);
    selection.set_custom_output_path(custom_output);
    let job_id = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    let original = app.core.queue.scheduler().jobs()[0].operation().clone();
    app.enter_queue();

    assert!(app.handle_queue_action(QueueAction::Edit(job_id)));
    let edit = app.core.queue_edit_mut().unwrap();
    assert_eq!(edit.active_operation, Operation::Remux);
    assert_eq!(
        QueuedOperation::Remux(edit.remux.request(&edit.media)),
        original
    );
    edit.remux.set_container(MediaContainer::Matroska);

    assert!(app.finish_queue_edit());
    assert_eq!(app.core.queue.scheduler().jobs()[0].id(), job_id);
    assert_eq!(app.core.queue.scheduler().jobs()[0].operation(), &original);
    assert!(matches!(
        app.core.navigation(),
        NavigationState::Queue { .. }
    ));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_edit_keeps_operation_source_id_and_order_on_save() {
    let (directory, path) = temp_file("queue-edit-replace");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let job_id = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    app.state
        .remux
        .as_mut()
        .unwrap()
        .selection
        .set_custom_output_path(directory.join("second.mkv"));
    let second = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    let original = app.core.queue.scheduler().jobs().to_vec();
    app.enter_queue();
    assert!(app.handle_queue_action(QueueAction::Edit(job_id)));
    assert!(!app.select_queue_edit_tool(Operation::FrameCapture));
    // A direct draft change must not bypass the fixed-operation guard at save.
    app.core.queue_edit_mut().unwrap().active_operation = Operation::FrameCapture;
    assert!(!app.save_queue_edit());
    assert_eq!(app.core.queue.scheduler().jobs(), original);
    assert!(app.core.queue_edit().is_some());
    let edit = app.core.queue_edit_mut().unwrap();
    edit.active_operation = Operation::Remux;
    let output = directory.join("edited.mkv");
    edit.remux.set_custom_output_path(output.clone());
    assert!(app.save_queue_edit());
    let jobs = app.core.queue.scheduler().jobs();
    assert_eq!(jobs[0].id(), job_id);
    assert_eq!(jobs[0].source_identity(), original[0].source_identity());
    assert_eq!(jobs[0].media(), original[0].media());
    assert_eq!(jobs[0].operation().output(), output);
    assert!(matches!(jobs[0].operation(), QueuedOperation::Remux(_)));
    assert_eq!(jobs[1].id(), second);
    assert_eq!(jobs[1], original[1]);
    assert!(matches!(
        app.core.navigation(),
        NavigationState::Queue { .. }
    ));
    assert!(app.core.queue_edit().is_none());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_edit_rejects_removed_job_without_losing_draft_or_return_origin() {
    let (directory, path) = temp_file("queue-edit-removed");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let job = app
        .enqueue_current_operation(Operation::Remux)
        .unwrap()
        .unwrap();
    app.enter_queue();
    let queue_route = app.core.navigation();
    assert!(app.handle_queue_action(QueueAction::Edit(job)));
    let output = directory.join("draft.mkv");
    app.core
        .queue_edit_mut()
        .unwrap()
        .remux
        .set_custom_output_path(output.clone());
    assert!(app.handle_queue_action(QueueAction::Remove(job)));
    assert!(!app.save_queue_edit());
    let edit = app.core.queue_edit().unwrap();
    assert_eq!(edit.job_id, job);
    assert_eq!(
        edit.remux.validated_request(&edit.media).unwrap().output,
        output
    );
    assert!(edit.error.is_some());
    assert!(app.core.queue.scheduler().jobs().is_empty());
    assert!(app.finish_queue_edit());
    assert_eq!(app.core.navigation(), queue_route);
    assert!(app.core.queue_edit().is_none());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn enqueue_rejects_stale_source_and_preserves_workspace_until_reopened() {
    let (directory, path) = temp_file("stale-queue-admission");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    let output = directory.join("custom.mkv");
    app.state
        .remux
        .as_mut()
        .unwrap()
        .selection
        .set_custom_output_path(output.clone());
    let selection = app.state.remux.as_ref().unwrap().selection.clone();
    fs::write(
        &path,
        b"source changed after inspection with different length",
    )
    .unwrap();
    app.handle_remux_action(RemuxSelectionAction::QueueRequested);
    assert!(app.core.queue.scheduler().jobs().is_empty());
    assert!(app.core.queue_confirmation.is_none());
    assert_eq!(
        app.core.operation_action_error.as_ref().unwrap().1.kind(),
        MediaErrorKind::SourceChanged
    );
    assert_workspace(&app.core, Operation::Remux);
    assert_eq!(app.state.remux.as_ref().unwrap().selection, selection);
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::Remux);
    app.handle_remux_action(RemuxSelectionAction::QueueRequested);
    assert_eq!(app.core.queue.scheduler().jobs().len(), 1);
    assert_eq!(app.core.queue_confirmation, Some(Operation::Remux));
    assert!(app.core.operation_action_error.is_none());
    assert_eq!(
        app.core.queue.scheduler().jobs()[0].source_identity(),
        app.core.source.current_with_identity().unwrap().0
    );
    fs::remove_dir_all(directory).unwrap();
}

// Exercise the actual normal-form action dispatch for each migrated operation.
fn dispatch_submission(app: &mut ApolloApp, operation: Operation, process_now: bool) {
    match (operation, process_now) {
        (Operation::AudioMix, true) => {
            app.handle_audio_mix_action(AudioMixSelectionAction::MixRequested)
        }
        (Operation::AudioMix, false) => {
            app.handle_audio_mix_action(AudioMixSelectionAction::QueueRequested)
        }
        (Operation::Remux, true) => app.handle_remux_action(RemuxSelectionAction::RemuxRequested),
        (Operation::Remux, false) => app.handle_remux_action(RemuxSelectionAction::QueueRequested),
        (Operation::VideoUpscale, true) => app.submit_queued_operation(
            Operation::VideoUpscale,
            crate::app::queue::QueueSubmission::ProcessNow,
        ),
        (Operation::VideoUpscale, false) => app.submit_queued_operation(
            Operation::VideoUpscale,
            crate::app::queue::QueueSubmission::AddToQueue,
        ),
        (Operation::AudioExtract, true) => {
            app.handle_audio_extract_action(AudioExtractSelectionAction::ExtractRequested)
        }
        (Operation::AudioExtract, false) => {
            app.handle_audio_extract_action(AudioExtractSelectionAction::QueueRequested)
        }
        (Operation::FrameCapture, true) => {
            app.handle_frame_capture_action(FrameCaptureSelectionAction::SaveFrameRequested)
        }
        (Operation::FrameCapture, false) => {
            app.handle_frame_capture_action(FrameCaptureSelectionAction::QueueRequested)
        }
    }
}

#[test]
fn migrated_form_actions_admit_equivalent_requests_and_restart_after_cancellation() {
    for operation in [
        Operation::AudioMix,
        Operation::Remux,
        Operation::AudioExtract,
        Operation::VideoUpscale,
        Operation::FrameCapture,
    ] {
        let (directory, path) = temp_file("migrated-form-submission");
        let mut app = app();
        app.load_media_path_with_probe(&path, |path| Ok(media(path)));
        app.select_tool(operation);
        match operation {
            Operation::AudioMix => {
                let session = app.state.audio_mix.as_mut().unwrap();
                session.selection.set_normalization_enabled(true);
                session
                    .selection
                    .set_track_gain(&session.media, 1, TrackGain::from_tenths_db(-30));
                session
                    .selection
                    .set_custom_output_path(directory.join("custom.mp4"));
            }
            Operation::Remux => app
                .state
                .remux
                .as_mut()
                .unwrap()
                .selection
                .set_custom_output_path(directory.join("custom.mkv")),
            Operation::AudioExtract => {
                let session = app.state.audio_extract.as_mut().unwrap();
                session.selection.set_format(AudioExtractFormat::Flac);
                session
                    .selection
                    .set_custom_output_path(directory.join("custom.flac"));
            }
            Operation::VideoUpscale => {
                let session = app.state.upscale.as_mut().unwrap();
                session
                    .selection
                    .set_target(&session.media, UpscaleTarget::Uhd8k);
                session.selection.set_codec(VideoCodec::H265);
                session
                    .selection
                    .set_encoder_selection(crate::upscale::model::VideoEncoderSelection::Cpu);
                session
                    .selection
                    .set_custom_output_path(directory.join("custom.mp4"));
            }
            Operation::FrameCapture => {
                let session = app.state.frame_capture.as_mut().unwrap();
                let FrameCaptureToolState { media, editor, .. } = session;
                editor.selection.set_position(
                    media,
                    ResolvedFramePosition::new(1001, FrameTimeBase::new(1, 24_000).unwrap())
                        .unwrap()
                        .into(),
                );
                editor.selection.set_format(FrameCaptureFormat::Jpeg);
                editor
                    .selection
                    .set_custom_output_path(directory.join("custom.jpg"));
            }
        }
        assert!(app.core.process_now_allowed());
        dispatch_submission(&mut app, operation, true);
        assert_eq!(
            app.core.navigation(),
            NavigationState::Queue {
                origin: ShellOrigin::SourceWorkspace {
                    active_operation: operation
                }
            }
        );
        let queue = app.core.queue.scheduler();
        assert_eq!(queue.jobs().len(), 1);
        assert!(matches!(
            queue.jobs()[0].state(),
            QueueJobState::Failed(QueueJobFailure::ProcessStart(_))
        ));
        let first_request = queue.jobs()[0].operation().clone();
        if let QueuedOperation::FrameCapture(request) = &first_request {
            assert_eq!(
                request.position,
                ResolvedFramePosition::new(1001, FrameTimeBase::new(1, 24_000).unwrap())
                    .unwrap()
                    .into()
            );
            assert_eq!(request.format, FrameCaptureFormat::Jpeg);
        }
        dispatch_submission(&mut app, operation, true); // stale form action from the Queue route
        assert_eq!(app.core.queue.scheduler().jobs().len(), 1);
        assert!(app.handle_queue_action(QueueAction::Back));
        assert_workspace(&app.core, operation);
        assert!(app.core.process_now_allowed());
        dispatch_submission(&mut app, operation, false);
        assert_workspace(&app.core, operation);
        assert_eq!(app.core.queue_confirmation, Some(operation));
        let queue = app.core.queue.scheduler();
        assert_eq!(queue.run_state(), QueueRunState::Stopped);
        assert_eq!(queue.jobs().len(), 2);
        assert_eq!(queue.jobs()[1].operation(), &first_request);
        assert_eq!(queue.jobs()[1].state(), &QueueJobState::Waiting);
        assert!(!app.core.process_now_allowed());
        assert!(app.core.clipboard_start_allowed());
        dispatch_submission(&mut app, operation, true);
        assert_workspace(&app.core, operation);
        assert_eq!(app.core.queue.scheduler().jobs().len(), 2);
        assert_eq!(app.core.queue_confirmation, Some(operation));
        // Audio Extract, Upscale and Frame Capture no longer have normal-mode egui renderers.
        // Keep the admission assertions for every operation, but inspect the
        // footer only for forms that still have a legacy normal-mode renderer.
        if !matches!(
            operation,
            Operation::AudioExtract | Operation::VideoUpscale | Operation::FrameCapture
        ) {
            let context = egui::Context::default();
            fonts::install(&context);
            theme::install(&context);
            let mut output = context.run_ui(Default::default(), |ui| app.show_navigation(ui));
            output.textures_delta.clear();
            assert!(
                !output_contains_text(&output, "Process now"),
                "{operation:?}"
            );
            assert!(
                !output_contains_text(&output, "Save frame"),
                "{operation:?}"
            );
            assert!(
                output_contains_text(&output, "Add to queue"),
                "{operation:?}"
            );
        }
        assert!(app.handle_queue_action(QueueAction::CancelQueue));
        assert!(app.core.process_now_allowed());
        dispatch_submission(&mut app, operation, true);
        let queue = app.core.queue.scheduler();
        assert_eq!(queue.jobs().len(), 3);
        assert_eq!(queue.jobs()[1].state(), &QueueJobState::Cancelled);
        assert_eq!(queue.jobs()[2].operation(), &first_request);
        assert!(queue.jobs().iter().all(|job| job.state().is_terminal()));
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn migrated_form_admission_errors_preserve_draft_route_and_job_id() {
    for operation in [
        Operation::AudioMix,
        Operation::Remux,
        Operation::AudioExtract,
        Operation::VideoUpscale,
        Operation::FrameCapture,
    ] {
        let (directory, path) = temp_file("migrated-form-rejection");
        let mut app = app();
        app.load_media_path_with_probe(&path, |path| Ok(media(path)));
        app.select_tool(operation);
        let extension = match operation {
            Operation::AudioMix | Operation::VideoUpscale => "mp4",
            Operation::AudioExtract => app
                .state
                .audio_extract
                .as_ref()
                .unwrap()
                .selection
                .format()
                .extension(),
            Operation::Remux => "mkv",
            Operation::FrameCapture => app
                .state
                .frame_capture
                .as_ref()
                .unwrap()
                .selection
                .format()
                .extension(),
        };
        let output = directory
            .join("missing")
            .join(format!("result.{extension}"));
        match operation {
            Operation::AudioMix => app
                .state
                .audio_mix
                .as_mut()
                .unwrap()
                .selection
                .set_custom_output_path(output.clone()),
            Operation::Remux => app
                .state
                .remux
                .as_mut()
                .unwrap()
                .selection
                .set_custom_output_path(output.clone()),
            Operation::AudioExtract => app
                .state
                .audio_extract
                .as_mut()
                .unwrap()
                .selection
                .set_custom_output_path(output.clone()),
            Operation::VideoUpscale => app
                .state
                .upscale
                .as_mut()
                .unwrap()
                .selection
                .set_custom_output_path(output.clone()),
            Operation::FrameCapture => app
                .state
                .frame_capture
                .as_mut()
                .unwrap()
                .selection
                .set_custom_output_path(output.clone()),
        }
        for process_now in [true, false] {
            dispatch_submission(&mut app, operation, process_now);
            assert_workspace(&app.core, operation);
            assert!(app.core.queue.scheduler().jobs().is_empty());
            assert!(app.core.queue_confirmation.is_none());
            let (owner, error) = app.core.operation_action_error.as_ref().unwrap();
            assert_eq!(*owner, operation);
            assert_eq!(error.kind(), MediaErrorKind::OutputNotWritable);
        }
        // Fix the destination without changing the draft. A rejected admission did not consume an ID.
        fs::create_dir(output.parent().unwrap()).unwrap();
        dispatch_submission(&mut app, operation, false);
        let jobs = app.core.queue.scheduler().jobs();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id().get(), 1);
        assert_eq!(jobs[0].operation().output(), output);
        assert!(app.core.operation_action_error.is_none());
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn migrated_forms_append_to_running_queue_without_competing_launch() {
    for operation in [
        Operation::AudioMix,
        Operation::Remux,
        Operation::AudioExtract,
        Operation::VideoUpscale,
        Operation::FrameCapture,
    ] {
        let (directory, path) = temp_file("migrated-form-running");
        let mut app = app();
        app.load_media_path_with_probe(&path, |path| Ok(media(path)));
        app.select_tool(operation);
        // The test executable rejects FFmpeg arguments. The owner remains active until polled,
        // even if the child has already exited, so the assertions do not depend on child timing.
        app.core.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Ready(
            MediaTools::new(std::env::current_exe().unwrap(), "missing-ffprobe"),
        ));
        dispatch_submission(&mut app, operation, true);
        let first = app.core.queue.scheduler().active_job().unwrap();
        assert!(app.handle_queue_action(QueueAction::Back));
        dispatch_submission(&mut app, operation, true);
        assert_eq!(app.core.queue.scheduler().jobs().len(), 1);
        dispatch_submission(&mut app, operation, false);
        let queue = app.core.queue.scheduler();
        assert_eq!(queue.active_job(), Some(first));
        assert_eq!(queue.run_state(), QueueRunState::Running);
        assert_eq!(queue.jobs().len(), 2);
        assert_eq!(queue.jobs()[1].state(), &QueueJobState::Waiting);
        assert_eq!(queue.jobs()[0].operation(), queue.jobs()[1].operation());
        assert_workspace(&app.core, operation);
        assert!(!app.core.clipboard_start_allowed());
        app.select_tool(Operation::FrameCapture);
        app.handle_frame_capture_action(FrameCaptureSelectionAction::CopyRequested);
        assert!(!app.core.frame_work.copy_active());
        let replacement = directory.join("replacement.mp4");
        fs::write(&replacement, b"replacement").unwrap();
        assert!(app.file_intake_enabled());
        app.load_media_path_with_probe(&replacement, |path| Ok(media(path)));
        assert_eq!(app.core.source.current().unwrap().path, replacement);
        assert_eq!(app.core.queue.scheduler().active_job(), Some(first));
        assert_eq!(app.core.queue.scheduler().jobs()[0].media().path, path);
        drop(app); // joins the active child before removing its temporary output
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn waiting_and_cancelled_frame_jobs_cannot_open_completed_preview() {
    let (directory, path) = temp_file("queue-frame-preview-eligibility");
    let mut app = app();
    app.load_media_path_with_probe(&path, |path| Ok(media(path)));
    app.select_tool(Operation::FrameCapture);
    let id = app
        .enqueue_current_operation(Operation::FrameCapture)
        .unwrap()
        .unwrap();
    app.enter_queue();
    assert!(!app.handle_queue_action(QueueAction::PreviewFrame(id)));
    assert!(app.queue_frame_preview.is_none());
    assert!(app.core.queue.cancel());
    assert!(!app.handle_queue_action(QueueAction::PreviewFrame(id)));
    assert!(app.queue_frame_preview.is_none());
    fs::remove_dir_all(directory).unwrap();
}

use super::*;
use ::media::frame_capture::preview::PreviewState;
use ::media::media::probe::parse_ffprobe_json;
use std::sync::mpsc;

#[test]
fn identical_requests_from_distinct_editors_cannot_cross_settle() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let source = SourceIdentity::read(&path).unwrap();
    let media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    let mut first = FrameCaptureEditorState::new(1, Some(source.clone()), &media);
    let mut second = FrameCaptureEditorState::new(2, Some(source), &media);
    let position = first.selection.valid_position(&media).unwrap();
    let now = Instant::now();
    first
        .schedule_preview(&media, Some(position), PositionSettle::Immediate, now)
        .unwrap();
    second
        .schedule_preview(&media, Some(position), PositionSettle::Immediate, now)
        .unwrap();
    let old = first.preview.take_due_request(now).unwrap();
    let current = second.preview.take_due_request(now).unwrap();
    assert_eq!(old, current);
    let image = PreviewImage::from_rgba([1, 1], vec![255; 4]).unwrap();
    assert!(!second.settle_preview(first.session_id, old, Ok(image.clone())));
    assert!(matches!(
        second.preview.state(),
        PreviewState::Loading { .. }
    ));
    assert!(second.settle_preview(second.session_id, current, Ok(image)));

    let old = first.schedule_index(&media, position).unwrap().unwrap();
    let current = second.schedule_index(&media, position).unwrap().unwrap();
    assert_eq!(old, current);
    assert!(!second.settle_index(first.session_id, old, Err(FrameIndexError::Cancelled)));
    assert!(matches!(
        second.frame_navigator.state(),
        FrameIndexState::Loading { .. }
    ));
    second.settle_index(second.session_id, current, Err(FrameIndexError::Cancelled));
    assert!(matches!(
        second.frame_navigator.state(),
        FrameIndexState::Failed { .. }
    ));
    assert_eq!(second.selection.valid_position(&media), Some(position));
}

#[test]
fn position_edits_debounce_settle_and_retire_across_source_navigation() {
    use crate::app::{Application, Operation};
    use ::media::frame_capture::model::{FrameTimeBase, FrameTimestamp, ResolvedFramePosition};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let source = SourceIdentity::read(&path).unwrap();
    let mut media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    media.duration = Some(std::time::Duration::from_millis(1000));
    let mut app = Application::default();
    app.open_test_source(source.clone(), media.clone(), Operation::FrameCapture);
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id)
        .unwrap();
    let now = Instant::now();
    assert_eq!(app.resume_frame_position(now), Some(now));
    let exact = ResolvedFramePosition::new(1001, FrameTimeBase::new(1, 30_000).unwrap())
        .unwrap()
        .into();
    app.source_workspace_editor_any_mut()
        .unwrap()
        .frame_capture
        .selection
        .set_position(&media, exact);
    let unchanged = exact.to_string();
    assert_eq!(
        app.edit_frame_position(
            session,
            Some(unchanged),
            None,
            PositionSettle::Debounced,
            now
        ),
        Some(now + PREVIEW_DEBOUNCE)
    );
    assert_eq!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .valid_position(&media),
        Some(exact)
    );
    assert_eq!(
        app.edit_frame_position(session, None, None, PositionSettle::Immediate, now),
        Some(now)
    );
    let editor = &mut app.source_workspace_editor_any_mut().unwrap().frame_capture;
    let request = editor.preview.take_due_request(now).unwrap();
    assert_eq!(request.position, exact);
    let pixels = PreviewImage::from_rgba([1, 1], vec![255; 4]).unwrap();
    assert!(editor.settle_preview(session, request.clone(), Ok(pixels)));
    assert_eq!(
        app.edit_frame_position(
            session,
            Some("00:00:".into()),
            None,
            PositionSettle::Debounced,
            now
        ),
        None
    );
    assert!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .valid_position(&media)
            .is_none()
    );
    assert_eq!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .displayed_position(),
        exact
    );
    assert_eq!(
        app.frame_context()
            .unwrap()
            .1
            .preview
            .retained_image()
            .map(|(position, _)| position),
        Some(exact)
    );
    assert!(matches!(
        app.frame_context().unwrap().1.preview.state(),
        PreviewState::Idle
    ));
    assert_eq!(
        app.edit_frame_position(session, None, Some(999), PositionSettle::Immediate, now),
        Some(now)
    );
    assert_eq!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .valid_position(&media),
        Some(FrameTimestamp::from_milliseconds(999).into())
    );
    assert_eq!(
        app.edit_frame_position(session, None, Some(1000), PositionSettle::Immediate, now),
        None
    );
    assert_eq!(
        app.frame_context().unwrap().1.selection.timestamp_text(),
        "00:00:00.999"
    );
    for _ in 0..2 {
        assert!(app.select_operation(Operation::Remux));
        assert!(app.frame_context().is_none());
        assert_eq!(
            app.edit_frame_position(
                session,
                Some("00:00:00.500".into()),
                None,
                PositionSettle::Immediate,
                now
            ),
            None
        );
        assert!(app.select_operation(Operation::FrameCapture));
        assert_eq!(app.resume_frame_position(now), Some(now));
        assert_eq!(
            app.frame_context().unwrap().1.selection.timestamp_text(),
            "00:00:00.999"
        );
    }
    app.close_source();
    app.open_test_source(source, media, Operation::FrameCapture);
    assert_ne!(
        app.source_workspace_editor()
            .map(|editor| editor.session_id),
        Some(session)
    );
    assert_eq!(
        app.edit_frame_position(session, None, Some(900), PositionSettle::Immediate, now),
        None
    );
    assert_eq!(
        app.frame_context().unwrap().1.selection.timestamp_text(),
        "00:00:00.000"
    );
    // No tool discovery: the foreground notification cannot launch a preview.
    assert!(!app.poll_frame_position(now, || panic!("unexpected preview wake")));
}

#[test]
fn direct_frame_steps_use_exact_cached_positions_and_retire_pending_work_on_seek() {
    use crate::app::{
        Application, Operation,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    use ::media::frame_capture::model::{FrameTimeBase, FrameTimestamp, ResolvedFramePosition};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let identity = SourceIdentity::read(&path).unwrap();
    let media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "unused-ffmpeg",
            "unused-ffprobe",
        ))),
        ..Application::default()
    };
    app.open_test_source(identity, media.clone(), Operation::FrameCapture);
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id)
        .unwrap();
    let now = Instant::now();
    let time_base = FrameTimeBase::new(1, 30_000).unwrap();
    let exact = |ticks| FramePosition::from(ResolvedFramePosition::new(ticks, time_base).unwrap());
    // Irregular timestamps, including positions that round to the same displayed millisecond.
    let ticks = [
        0, 1001, 1002, 1999, 3000, 3999, 4500, 6100, 7000, 9000, 10001, 10002,
    ];
    let frames = ticks
        .iter()
        .map(|timestamp| serde_json::json!({"best_effort_timestamp": timestamp}))
        .collect::<Vec<_>>();
    let bytes = serde_json::to_vec(
        &serde_json::json!({"frames": frames, "streams": [{"time_base": "1/30000"}]}),
    )
    .unwrap();
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    let index = editor.schedule_index(&media, exact(0)).unwrap().unwrap();
    assert!(editor.settle_index(session, index, Ok(bytes)));
    // Returning to an inactive file keeps the exact selection and timing index,
    // but stepping to a neighbor must fetch its pixels again.
    editor.selection.set_position(&media, exact(1001));
    editor.schedule_preview(&media, Some(exact(1001)), PositionSettle::Immediate, now);
    let request = editor.preview.take_due_request(now).unwrap();
    let image = PreviewImage::from_rgba([1, 1], vec![255; 4]).unwrap();
    assert!(editor.settle_preview(session, request.clone(), Ok(image.clone())));
    editor.preview.warm(&request, exact(1002), image.clone());
    assert!(editor.preview.has_cached_position(exact(1002)));
    let entry = app.source_entry.unwrap();
    app.close_source();
    assert!(app.enter_queue());
    assert!(app.open_queue_entry(entry));
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    assert_eq!(editor.selection.valid_position(&media), Some(exact(1001)));
    let (position, retained) = editor.preview.retained_image().unwrap();
    assert_eq!(position, exact(1001));
    assert!(retained.shares_pixels(&image));
    assert!(!editor.preview.has_cached_position(exact(1002)));
    editor.selection.set_position(&media, exact(0));
    assert!(app.select_frame_step(session, FrameStep::Two));
    assert!(!app.select_frame_step(session + 1, FrameStep::Five));
    for (direction, step, expected) in [
        (FrameDirection::Next, FrameStep::Two, exact(1002)),
        (FrameDirection::Next, FrameStep::Five, exact(6100)),
        (FrameDirection::Previous, FrameStep::Five, exact(1002)),
        (FrameDirection::Previous, FrameStep::Two, exact(0)),
        (FrameDirection::Next, FrameStep::Ten, exact(10001)),
        (FrameDirection::Next, FrameStep::One, exact(10002)),
        (FrameDirection::Previous, FrameStep::One, exact(10001)),
        (FrameDirection::Previous, FrameStep::Ten, exact(0)),
    ] {
        assert!(app.request_frame_step(session, direction, step, now, || {}));
        let (_, editor) = app.frame_context().unwrap();
        assert_eq!(editor.selection.valid_position(&media), Some(expected));
        assert_eq!(editor.selection.step(), FrameStep::Two);
        let request = editor.selection.request(&media).unwrap();
        assert_eq!(request.position, expected);
        assert!(
            request
                .output
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .ends_with(&expected.display_timestamp().filename_component())
        );
        assert!(editor.pending_step.is_none());
        assert!(
            matches!(editor.preview.state(), PreviewState::Debouncing { request, ready_at } if request.position == expected && *ready_at == now)
        );
        assert!(!app.frame_work.index_owned_by(session));
    }
    assert!(!app.request_frame_step(
        session,
        FrameDirection::Previous,
        FrameStep::One,
        now,
        || {}
    ));
    assert!(!app.request_frame_step(
        session + 1,
        FrameDirection::Next,
        FrameStep::One,
        now,
        || {}
    ));

    // Seed pending work at another position using controlled completion, not a real process.
    app.edit_frame_position(session, None, Some(5000), PositionSettle::Debounced, now);
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    editor.selection.set_step(FrameStep::One);
    assert!(matches!(
        editor.request_step(&media, FrameDirection::Next),
        Some(FrameNavigation::NeedsNeighborhood(_))
    ));
    let pending_index = editor
        .schedule_index(&media, FrameTimestamp::from_milliseconds(5000).into())
        .unwrap()
        .unwrap();
    // Blurring the unchanged field must not cancel the pending step.
    app.edit_frame_position(session, None, None, PositionSettle::Immediate, now);
    assert!(app.frame_context().unwrap().1.pending_step.is_some());
    assert!(!app.select_frame_step(session, FrameStep::Five));
    assert!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .request(&media)
            .is_some()
    );
    assert!(app.request_frame_step(session, FrameDirection::Next, FrameStep::One, now, || {}));
    assert_eq!(app.frame_context().unwrap().1.queued_steps.len(), 1);
    app.edit_frame_position(session, None, Some(6000), PositionSettle::Debounced, now);
    assert!(!app.settle_frame_step(
        session,
        pending_index,
        Err(FrameIndexError::Cancelled),
        now,
        || {}
    ));
    assert_eq!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .valid_position(&media),
        Some(FrameTimestamp::from_milliseconds(6000).into())
    );
    assert!(app.frame_context().unwrap().1.pending_step.is_none());

    assert!(app.frame_context().unwrap().1.queued_steps.is_empty());

    // A current completion resolves exactly and a query failure leaves the timestamp intact.
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    editor.selection.set_step(FrameStep::One);
    assert!(matches!(
        editor.request_step(&media, FrameDirection::Next),
        Some(FrameNavigation::NeedsNeighborhood(_))
    ));
    let index = editor
        .schedule_index(&media, FrameTimestamp::from_milliseconds(6000).into())
        .unwrap()
        .unwrap();
    assert!(app.settle_frame_step(session, index, Err(FrameIndexError::NoFrames), now, || {}));
    let (_, editor) = app.frame_context().unwrap();
    assert_eq!(editor.step_error, Some(FrameIndexError::NoFrames));
    assert!(editor.pending_step.is_none());
    assert_eq!(
        editor.selection.valid_position(&media),
        Some(FrameTimestamp::from_milliseconds(6000).into())
    );

    let (_, editor, _) = app.frame_parts_mut().unwrap();
    assert!(matches!(
        editor.request_step(&media, FrameDirection::Next),
        Some(FrameNavigation::NeedsNeighborhood(_))
    ));
    let index = editor
        .schedule_index(&media, FrameTimestamp::from_milliseconds(6000).into())
        .unwrap()
        .unwrap();
    assert!(app.settle_frame_step(session, index, Ok(br#"{"frames":[{"best_effort_timestamp":180000},{"best_effort_timestamp":180001}],"streams":[{"time_base":"1/30000"}]}"#.to_vec()), now, || {}));
    let (_, editor) = app.frame_context().unwrap();
    assert_eq!(editor.selection.valid_position(&media), Some(exact(180001)));
    assert!(editor.step_error.is_none());
    assert!(editor.pending_step.is_none());
    assert!(
        matches!(editor.preview.state(), PreviewState::Debouncing { request, ready_at } if request.position == exact(180001) && *ready_at == now)
    );
    app.edit_frame_position(session, None, Some(9000), PositionSettle::Debounced, now);
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    editor.request_step(&media, FrameDirection::Next);
    let index = editor
        .schedule_index(&media, FrameTimestamp::from_milliseconds(9000).into())
        .unwrap()
        .unwrap();
    app.enter_workspace(Operation::Remux);
    assert!(!app.select_frame_step(session, FrameStep::Five));
    assert!(!app.settle_frame_step(
        session,
        index.clone(),
        Err(FrameIndexError::NoFrames),
        now,
        || {}
    ));
    app.enter_workspace(Operation::FrameCapture);
    let (_, editor) = app.frame_context().unwrap();
    assert!(editor.pending_step.is_none());
    assert_eq!(
        editor.selection.valid_position(&media),
        Some(FrameTimestamp::from_milliseconds(9000).into())
    );
    assert!(!app.settle_frame_step(session, index, Err(FrameIndexError::NoFrames), now, || {}));
}

#[test]
fn file_capture_admission_and_withdrawal_use_exact_position_not_retained_preview() {
    use crate::{
        app::{
            Application, Operation,
            dialogs::{
                DialogOutcome, DialogTarget, FileDialogCompletion, FileDialogRequest,
                InputDialogOrigin, OutputDraft,
            },
            discovery::{MediaToolsDiscovery, MediaToolsState},
        },
        queue::QueuedOperation,
    };
    use ::media::frame_capture::model::{FrameCaptureFormat, FrameTimeBase, ResolvedFramePosition};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("source.mkv");
    std::fs::write(&path, b"source fixture").unwrap();
    let media = ::media::media::probe::parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            root.path().join("missing-ffmpeg"),
            root.path().join("missing-ffprobe"),
        ))),
        ..Application::default()
    };
    app.open_test_source(
        SourceIdentity::read(&path).unwrap(),
        media.clone(),
        Operation::FrameCapture,
    );
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id)
        .unwrap();
    let now = Instant::now();
    let exact = FramePosition::from(
        ResolvedFramePosition::new(1001, FrameTimeBase::new(1, 30_000).unwrap()).unwrap(),
    );
    app.resume_frame_position(now);
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    let old = editor.preview.take_due_request(now).unwrap();
    assert!(editor.settle_preview(
        session,
        old,
        Ok(PreviewImage::from_rgba([1, 1], vec![255; 4]).unwrap())
    ));
    editor.selection.set_position(&media, exact);
    app.edit_frame_position(session, None, None, PositionSettle::Immediate, now);
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    let current = editor.preview.take_due_request(now).unwrap();
    assert_eq!(current.position, exact);
    assert!(editor.settle_preview(
        session,
        current,
        Err(PreviewExtractionError::Decode("fixture failure".into()))
    ));
    assert_ne!(editor.preview.retained_image().unwrap().0, exact);
    let draft = app.frame_draft_mut(session).unwrap();
    assert!(
        draft
            .output_path()
            .ends_with("source-frame-00-00-00-033.png")
    );
    draft.set_format(FrameCaptureFormat::Jpeg);
    draft.set_output_filename_stem("".into());
    let FileDialogRequest::SaveOutput { options, .. } =
        OutputDraft::FrameCapture(draft).request(session)
    else {
        panic!("save output")
    };
    assert_eq!(options.initial_directory, Some(root.path().to_owned()));
    assert!(app.start_blocker().is_some());
    assert!(app.queue.scheduler().jobs().is_empty());
    let origin = InputDialogOrigin::capture(&app);
    let settle = |app: &mut Application, id, outcome| {
        app.settle_native_dialog(
            origin,
            FileDialogCompletion {
                target: DialogTarget::FrameCaptureOutput { session_id: id },
                outcome,
            },
            || {},
        )
    };
    settle(&mut app, session, DialogOutcome::Cancelled);
    assert!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .output_filename_stem()
            .is_empty()
    );
    let output = root.path().join("chosen still.jpg");
    settle(
        &mut app,
        session + 1,
        DialogOutcome::Selected(output.clone()),
    );
    assert!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .output_filename_stem()
            .is_empty()
    );
    settle(&mut app, session, DialogOutcome::Selected(output.clone()));
    app.queue
        .admit_pending(app.discovery.upscale_capabilities())
        .unwrap();
    let first = app.queue.scheduler().jobs()[0].operation().clone();
    let id = app.queue.scheduler().jobs()[0].id();
    let QueuedOperation::FrameCapture(request) = &first else {
        panic!("frame request")
    };
    assert_eq!(request.position, exact);
    assert_eq!(request.output, output);
    assert_eq!(request.format, FrameCaptureFormat::Jpeg);
    assert!(
        app.frame_draft_mut(session).is_none(),
        "admitted output remains immutable"
    );
    assert!(app.enter_queue());
    assert!(app.open_waiting_job(id));
    let (_, editor) = app.frame_context().unwrap();
    assert_eq!(editor.selection.valid_position(&media), Some(exact));
    assert_eq!(editor.selection.output_path(), output);
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn clipboard_capture_is_exact_independent_and_retires_until_settlement() {
    use crate::app::{
        Application, Operation,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    use ::media::frame_capture::model::{FrameTimeBase, ResolvedFramePosition};
    use std::{ffi::OsString, time::Duration};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let identity = SourceIdentity::read(&path).unwrap();
    let media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "unused-ffmpeg",
            "unused-ffprobe",
        ))),
        ..Application::default()
    };
    app.open_test_source(identity, media.clone(), Operation::FrameCapture);
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id)
        .unwrap();
    let exact = FramePosition::from(
        ResolvedFramePosition::new(1001, FrameTimeBase::new(1, 30_000).unwrap()).unwrap(),
    );
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    editor.selection.set_position(&media, exact);
    // Pending invalid output does not prevent copying the selected frame.
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    editor.selection.set_output_filename_stem(OsString::new());
    assert!(!editor.selection.can_capture(&media));
    let request = editor.copy_request(&media).unwrap().unwrap();
    assert_eq!(request.position, exact);
    assert!(app.frame_copy_allowed(session));
    assert!(!app.frame_copy_allowed(session + 1));
    let (tx, rx) = mpsc::channel();
    app.source_workspace_editor_any_mut()
        .unwrap()
        .frame_capture
        .copy_status = FrameCopyStatus::Copying;
    app.frame_work
        .start_copy_publication(session, request.clone(), vec![], None, move || {
            tx.send(()).unwrap();
        })
        .unwrap();
    assert!(!app.frame_copy_allowed(session));
    assert!(!app.queue_start_allowed());
    assert_eq!(app.start_blocker().as_deref(), Some("Copying frame."));
    assert!(!app.start_frame_copy(
        session,
        MediaProcessWake::new(|_| panic!("repeated copy must not launch"))
    ));
    assert!(app.enter_queue());
    assert!(app.frame_work.copy_active());
    assert!(!app.queue_start_allowed());
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(app.poll_frame_copy(None, || panic!("retired copy must not publish")));
    assert!(app.queue_start_allowed());
    assert!(!app.frame_work.copy_active());
    assert_eq!(
        app.source_workspace_editor()
            .unwrap()
            .frame_capture
            .copy_status,
        FrameCopyStatus::Idle
    );
    assert!(app.operation_action_error.is_none());
    assert!(app.queue.scheduler().jobs().is_empty());
    app.show_workspace(Operation::FrameCapture);
    app.source_workspace_editor_any_mut()
        .unwrap()
        .frame_capture
        .copy_status = FrameCopyStatus::Copying;
    app.settle_frame_copy(session, Some(&request), Ok(()));
    assert_eq!(
        app.source_workspace_editor()
            .unwrap()
            .frame_capture
            .copy_status,
        FrameCopyStatus::Copied
    );
    app.edit_frame_position(
        session,
        None,
        Some(500),
        PositionSettle::Immediate,
        Instant::now(),
    );
    assert_eq!(
        app.source_workspace_editor()
            .unwrap()
            .frame_capture
            .copy_status,
        FrameCopyStatus::Idle
    );
    app.settle_frame_copy(
        session,
        Some(&request),
        Err(CopyFrameError::Clipboard("obsolete".into())),
    );
    assert!(app.operation_action_error.is_none());
    assert!(
        app.source_workspace_editor()
            .unwrap()
            .frame_capture
            .selection
            .output_filename_stem()
            .is_empty()
    );
}

#[test]
fn shutdown_retires_clipboard_work_and_drains_its_completion() {
    use crate::app::{
        Application, Operation,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let identity = SourceIdentity::read(&path).unwrap();
    let media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "unused-ffmpeg",
            "unused-ffprobe",
        ))),
        ..Application::default()
    };
    app.open_test_source(identity, media.clone(), Operation::FrameCapture);
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    let session = editor.session_id;
    let request = editor.copy_request(&media).unwrap().unwrap();
    editor.copy_status = FrameCopyStatus::Copying;
    let (wake_tx, wake_rx) = mpsc::channel();
    // An invalid PNG exercises the actual worker without touching the host clipboard.
    app.frame_work
        .start_copy_publication(session, request, Vec::new(), None, move || {
            wake_tx.send(()).unwrap();
        })
        .unwrap();
    assert!(app.begin_shutdown());
    assert!(app.frame_work.copy_active());
    assert!(!app.frame_copy_allowed(session));
    assert!(!app.queue_start_allowed());
    wake_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    assert!(app.poll_shutdown(MediaProcessWake::default));
    assert!(!app.frame_work.copy_active());
    assert!(app.operation_action_error.is_none());
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn clipboard_preflight_reports_missing_dimensions_without_launch() {
    use crate::app::{
        Application, Operation,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let identity = SourceIdentity::read(&path).unwrap();
    let mut media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    media.video_streams[0].width = None;
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "unused-ffmpeg",
            "unused-ffprobe",
        ))),
        ..Application::default()
    };
    app.open_test_source(identity, media, Operation::FrameCapture);
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id)
        .unwrap();
    assert!(app.start_frame_copy(
        session,
        MediaProcessWake::new(|_| panic!("invalid request must not launch"))
    ));
    assert!(!app.frame_work.copy_active());
    assert_eq!(
        app.source_workspace_editor()
            .unwrap()
            .frame_capture
            .copy_status,
        FrameCopyStatus::Failed
    );
    assert!(app.operation_action_error.is_some());
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn frame_capture_long_jump_counts_exact_frames_across_cache_eviction() {
    use ::media::frame_capture::model::{FrameTimeBase, FrameTimestamp, ResolvedFramePosition};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let source = SourceIdentity::read(&path).unwrap();
    let mut media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    media.duration = Some(std::time::Duration::from_secs(60));
    let mut editor = FrameCaptureEditorState::new(1, Some(source), &media);
    let base = FrameTimeBase::new(1, 30_000).unwrap();
    // Deliberately irregular frame intervals, all within 60 seconds.
    let ticks: Vec<_> = (0..1800).map(|i| i * 1000 + (i % 3) * 7).collect();
    let frames: Vec<_> = ticks
        .iter()
        .map(|tick| serde_json::json!({"best_effort_timestamp": tick}))
        .collect();
    let bytes = serde_json::to_vec(
        &serde_json::json!({"frames": frames, "streams": [{"time_base": "1/30000"}]}),
    )
    .unwrap();
    let exact =
        |index: usize| FramePosition::from(ResolvedFramePosition::new(ticks[index], base).unwrap());
    let initial = FramePosition::from(FrameTimestamp::ZERO);
    editor.selection.set_position(&media, initial);
    let step = FrameStep::custom(100).unwrap();
    editor.selection.set_step(step);
    for (direction, from, to) in [
        (FrameDirection::Next, initial, exact(1000)),
        (FrameDirection::Previous, exact(1000), exact(0)),
    ] {
        let mut outcome = editor
            .request_step_by(&media, direction, step.tenfold().unwrap())
            .unwrap();
        let limit = editor.pending_step.unwrap().query_limit;
        let mut queries = 0;
        loop {
            assert_eq!(editor.selection.valid_position(&media), Some(from));
            match outcome {
                FrameNavigation::NeedsNeighborhood(anchor) => {
                    queries += 1;
                    assert!(
                        queries <= limit,
                        "jump did not resolve within its query budget"
                    );
                    if let Some(request) = editor.schedule_index(&media, anchor).unwrap() {
                        assert!(editor.settle_index(1, request, Ok(bytes.clone())));
                    }
                    outcome = editor.pending_outcome().unwrap();
                }
                FrameNavigation::Resolved(position) => {
                    assert_eq!(FramePosition::from(position), to);
                    assert!(editor.apply_resolved_step(&media, position.into()));
                    break;
                }
                FrameNavigation::Boundary => {
                    panic!("valid exact target reached an unexpected boundary")
                }
            }
        }
        assert!(queries > ::media::frame_capture::frame_index::NEIGHBORHOOD_CACHE_CAPACITY);
        assert_eq!(editor.selection.valid_position(&media), Some(to));
        assert_eq!(editor.selection.step(), step);
        assert!(editor.pending_step.is_none());
    }
}

#[test]
fn playback_start_failure_retains_selection_and_preview() {
    use crate::app::{
        Application, Operation,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.mp4");
    std::fs::write(&path, b"disposable source").unwrap();
    let source = SourceIdentity::read(&path).unwrap();
    let media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            dir.path().join("missing-ffmpeg"),
            "unused-ffprobe",
        ))),
        ..Application::default()
    };
    app.open_test_source(source, media.clone(), Operation::FrameCapture);
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id)
        .unwrap();
    let now = Instant::now();
    let (_, editor, _) = app.frame_parts_mut().unwrap();
    let position = editor.selection.valid_position(&media).unwrap();
    editor.schedule_preview(&media, Some(position), PositionSettle::Immediate, now);
    let request = editor.preview.take_due_request(now).unwrap();
    let pixels = PreviewImage::from_rgba([1, 1], vec![255; 4]).unwrap();
    assert!(editor.preview.settle(request, Ok(pixels.clone())));
    assert!(!app.frame_playback_allowed(session + 1));
    assert!(app.frame_playback_allowed(session));
    let (notify, wakes) = mpsc::channel();
    let wake = move || {
        let _ = notify.send(());
    };
    assert!(app.toggle_frame_playback(session, now, wake.clone()));
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while app.frame_work.playback_active() {
        wakes
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        app.poll_frame_position(Instant::now(), wake.clone());
    }
    let (_, editor) = app.frame_context().unwrap();
    assert!(editor.playback_error.is_some());
    assert_eq!(editor.selection.valid_position(&media), Some(position));
    assert_eq!(editor.preview.retained_image(), Some((position, &pixels)));
}

#[test]
fn paused_playback_reuses_decoded_frames_for_stepping_and_scrubbing() {
    use crate::app::{
        Application, Operation,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    use ::media::frame_capture::model::{FrameTimeBase, FrameTimestamp};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let source = SourceIdentity::read(&path).unwrap();
    let media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "unavailable-ffmpeg",
            "unavailable-ffprobe",
        ))),
        ..Application::default()
    };
    app.open_test_source(source, media.clone(), Operation::FrameCapture);
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id)
        .unwrap();
    let now = Instant::now();
    let position =
        |ticks| ResolvedFramePosition::new(ticks, FrameTimeBase::new(1, 1000).unwrap()).unwrap();
    let pixels = |red| PreviewImage::from_rgba([1, 1], vec![red, 0, 0, 255]).unwrap();
    let previous = pixels(10);
    let selected = pixels(20);
    let upcoming = pixels(30);
    let editor = &mut app.source_workspace_editor_any_mut().unwrap().frame_capture;
    editor.selection.set_position(&media, position(120).into());
    editor.schedule_preview(
        &media,
        Some(position(120).into()),
        PositionSettle::Immediate,
        now,
    );
    let request = editor.preview.take_due_request(now).unwrap();
    editor.preview.settle(request, Ok(selected.clone()));
    editor.retain_playback_history(
        &media,
        PlaybackHistory {
            positions: vec![position(80), position(120), position(200)],
            frames: vec![
                (position(80).into(), previous.clone()),
                (position(120).into(), selected.clone()),
                (position(200).into(), upcoming.clone()),
            ],
        },
        false,
    );
    assert_eq!(
        editor.preview.retained_image(),
        Some((position(120).into(), &selected))
    );
    assert!(app.request_frame_step(session, FrameDirection::Next, FrameStep::One, now, || {}));
    assert_eq!(
        app.frame_context().unwrap().1.preview.retained_image(),
        Some((position(200).into(), &upcoming))
    );
    // A scrub between two PTS values selects the actual next decoded frame even
    // though neither decoder remains active. Its requested timestamp is preserved.
    assert_eq!(
        app.edit_frame_position(session, None, Some(75), PositionSettle::Immediate, now),
        Some(now)
    );
    // The history does not cover 75 ms, so this must not guess a frame.
    assert!(matches!(
        app.frame_context().unwrap().1.preview.state(),
        PreviewState::Debouncing { .. }
    ));
    assert_eq!(
        app.edit_frame_position(session, None, Some(100), PositionSettle::Immediate, now),
        None
    );
    let editor = app.frame_context().unwrap().1;
    assert_eq!(
        editor.preview.retained_image(),
        Some((FrameTimestamp::from_milliseconds(100).into(), &selected))
    );
    assert_eq!(
        app.edit_frame_position(session, None, Some(80), PositionSettle::Immediate, now),
        None
    );
    assert_eq!(
        app.frame_context().unwrap().1.preview.retained_image(),
        Some((FrameTimestamp::from_milliseconds(80).into(), &previous))
    );
    assert!(!app.frame_work.preview_stream.active());
    assert!(!app.frame_work.index_owned_by(session));
}

#[test]
#[ignore = "requires FFmpeg and FFprobe on PATH"]
fn real_preview_lookahead_resolves_forward_and_reverse_steps_from_decoded_run() {
    use crate::app::{
        Application, Operation,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    use ::media::frame_capture::model::{FrameTimeBase, FrameTimestamp, ResolvedFramePosition};
    use std::time::Duration;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lookahead.mkv");
    let tools = MediaTools::new("ffmpeg", "ffprobe");
    assert!(
        std::process::Command::new(&tools.ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x48:rate=25:duration=12",
                "-c:v",
                "ffv1"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let media = ::media::media::probe::probe_media(&tools, &path).unwrap();
    let source = SourceIdentity::read(&path).unwrap();
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "ffmpeg",
            "unavailable-ffprobe",
        ))),
        ..Application::default()
    };
    app.open_test_source(source, media.clone(), Operation::FrameCapture);
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id)
        .unwrap();
    let (sender, receiver) = mpsc::channel();
    let wake = move || {
        let _ = sender.send(());
    };
    let now = Instant::now();
    app.resume_frame_position(now).unwrap();
    app.poll_frame_position(now, wake.clone());
    let deadline = Instant::now() + Duration::from_secs(15);
    while app
        .frame_work
        .preview_stream_state
        .as_ref()
        .is_some_and(|stream| stream.decoded < stream.limit)
        || app.frame_work.index_owned_by(session)
    {
        receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        app.poll_frame_position(Instant::now(), wake.clone());
    }
    let editor = app.frame_context().unwrap().1;
    assert!(matches!(editor.preview.state(), PreviewState::Ready { .. }));
    assert_eq!(
        editor.preview.retained_image().unwrap().0,
        FrameTimestamp::ZERO.into()
    );
    assert_eq!(
        editor.selection.valid_position(&media),
        Some(FrameTimestamp::ZERO.into())
    );
    let first_pixels = editor.preview.retained_image().unwrap().1.clone();
    assert!(app.frame_work.preview_stream.active());
    let position = |ticks| {
        FramePosition::from(
            ResolvedFramePosition::new(ticks, FrameTimeBase::new(1, 1000).unwrap()).unwrap(),
        )
    };
    for (direction, step, expected) in [
        (FrameDirection::Next, FrameStep::Ten, position(400)),
        (FrameDirection::Previous, FrameStep::Ten, position(0)),
    ] {
        assert!(app.request_frame_step(session, direction, step, Instant::now(), wake.clone()));
        let editor = app.frame_context().unwrap().1;
        assert_eq!(editor.selection.valid_position(&media), Some(expected));
        assert!(
            matches!(editor.preview.state(), PreviewState::Ready { request, .. } if request.position == expected)
        );
        assert_eq!(editor.preview.retained_image().unwrap().0, expected);
        app.poll_frame_position(Instant::now(), wake.clone());
        assert!(app.frame_work.preview_stream.active());
        assert!(!app.frame_work.index_owned_by(session));
    }
    assert!(
        app.frame_context()
            .unwrap()
            .1
            .preview
            .retained_image()
            .unwrap()
            .1
            .shares_pixels(&first_pixels)
    );
    // Submit twenty-four ten-frame jumps without waiting for any worker completion.
    // The live decoder crosses its original read-ahead window repeatedly; all
    // accepted clicks must settle in order without a process restart.
    for _ in 0..24 {
        assert!(app.request_frame_step(
            session,
            FrameDirection::Next,
            FrameStep::Ten,
            Instant::now(),
            wake.clone()
        ));
    }
    // A direction change behind pending forward work is relative to the final
    // forward target, not the last visible position when the click occurred.
    assert!(app.request_frame_step(
        session,
        FrameDirection::Previous,
        FrameStep::Ten,
        Instant::now(),
        wake.clone()
    ));
    let deadline = Instant::now() + Duration::from_secs(15);
    while app.frame_context().unwrap().1.pending_step.is_some()
        || !app.frame_context().unwrap().1.queued_steps.is_empty()
        || app
            .frame_work
            .preview_stream_state
            .as_ref()
            .is_some_and(|stream| stream.decoded < stream.limit)
    {
        receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        app.poll_frame_position(Instant::now(), wake.clone());
    }
    let editor = app.frame_context().unwrap().1;
    assert_eq!(
        editor.selection.valid_position(&media),
        Some(position(9200))
    );
    assert_eq!(editor.preview.retained_image().unwrap().0, position(9200));
    assert!(editor.step_error.is_none());
    let stream = app.frame_work.preview_stream_state.as_ref().unwrap();
    assert!(stream.decoded >= 241);
    assert!(app.frame_work.preview_stream.active());
    assert!(!app.frame_work.index_owned_by(session));
    // A timestamp between two decoded PTS values reuses the exact next frame,
    // rather than launching a new seek for a different cache-key variant.
    let exact_pixels = app
        .frame_context()
        .unwrap()
        .1
        .preview
        .retained_image()
        .unwrap()
        .1
        .clone();
    assert_eq!(
        app.edit_frame_position(
            session,
            None,
            Some(9190),
            PositionSettle::Immediate,
            Instant::now()
        ),
        None
    );
    let editor = app.frame_context().unwrap().1;
    assert!(matches!(editor.preview.state(), PreviewState::Ready { .. }));
    assert!(
        editor
            .preview
            .retained_image()
            .unwrap()
            .1
            .shares_pixels(&exact_pixels)
    );
    assert!(app.frame_work.preview_stream.active());
    // A completely cold forward jump must be resolved by the decoder itself.
    // No FFprobe is available after initial source inspection.
    let now = Instant::now();
    app.edit_frame_position(session, None, Some(10800), PositionSettle::Debounced, now);
    assert!(app.request_frame_step(
        session,
        FrameDirection::Next,
        FrameStep::custom(15).unwrap(),
        now,
        wake.clone()
    ));
    let deadline = Instant::now() + Duration::from_secs(15);
    while app.frame_context().unwrap().1.pending_step.is_some()
        || app
            .frame_work
            .preview_stream_state
            .as_ref()
            .is_some_and(|stream| stream.decoded < stream.limit)
    {
        receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        app.poll_frame_position(Instant::now(), wake.clone());
    }
    let editor = app.frame_context().unwrap().1;
    assert_eq!(
        editor.selection.valid_position(&media),
        Some(position(11400))
    );
    assert_eq!(editor.preview.retained_image().unwrap().0, position(11400));
    assert!(editor.step_error.is_none());
    assert!(!app.frame_work.index_owned_by(session));
    // A newer timestamp edit supersedes a cold jump without publishing its result.
    app.edit_frame_position(
        session,
        None,
        Some(600),
        PositionSettle::Debounced,
        Instant::now(),
    );
    assert!(app.request_frame_step(
        session,
        FrameDirection::Next,
        FrameStep::One,
        Instant::now(),
        wake.clone()
    ));
    app.edit_frame_position(
        session,
        None,
        Some(800),
        PositionSettle::Debounced,
        Instant::now(),
    );
    assert_eq!(
        app.frame_context()
            .unwrap()
            .1
            .selection
            .valid_position(&media),
        Some(FrameTimestamp::from_milliseconds(800).into())
    );
    assert!(app.frame_context().unwrap().1.pending_step.is_none());
    assert!(!app.frame_work.preview_stream.active());
}

#[test]
fn admitted_queue_entry_keeps_preview_interactions_but_rejects_frame_output_edits() {
    use crate::app::{Application, Operation, queue::entries::EntrySeed};
    use ::media::media::batch::BatchInspectedMedia;

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ffprobe/complete_inventory.json");
    let identity = SourceIdentity::read(&path).unwrap();
    let media = parse_ffprobe_json(
        &path,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap();
    let mut app = Application {
        discovery: crate::app::discovery::MediaToolsDiscovery::with_state(
            crate::app::discovery::MediaToolsState::Ready(::media::media::tools::MediaTools::new(
                "unused-ffmpeg",
                "unused-ffprobe",
            )),
        ),
        ..Application::default()
    };
    let session_id = app.session_ids.allocate();
    let entry = app
        .queue
        .entries
        .import(
            path.clone(),
            EntrySeed {
                session_id,
                operation: Operation::FrameCapture,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    assert!(app.queue.entries.settle(
        entry,
        Ok(BatchInspectedMedia {
            source_identity: identity,
            media: media.clone(),
        }),
    ));
    app.source_entry = Some(entry);
    app.enter_workspace(Operation::FrameCapture);
    assert!(app.source_workspace_is_editable());
    let admission = app
        .queue
        .admit_pending(app.discovery.upscale_capabilities());
    assert!(admission.is_ok(), "{admission:?}");
    assert!(!app.source_workspace_is_editable());

    let session = app.frame_context().unwrap().1.session_id;
    let admitted = app.queue.scheduler().jobs()[0].operation().clone();
    assert!(app.frame_draft_mut(session).is_none());
    assert!(app.select_frame_step(session, FrameStep::Five));
    assert!(
        app.edit_frame_position(
            session,
            None,
            Some(500),
            PositionSettle::Immediate,
            Instant::now(),
        )
        .is_some()
    );
    let (_, editor) = app.frame_context().unwrap();
    assert_eq!(editor.selection.step(), FrameStep::Five);
    assert_eq!(
        editor.selection.valid_position(&media),
        Some(::media::frame_capture::model::FrameTimestamp::from_milliseconds(500).into())
    );
    assert_eq!(app.queue.scheduler().jobs()[0].operation(), &admitted);
}

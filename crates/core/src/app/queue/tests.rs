use super::*;
use crate::queue::QueueJobFailure;
use ::media::media::process::MediaProcessEvent;
use std::sync::Mutex;

#[test]
fn completed_queue_output_resolves_published_file_only_for_success() {
    let completed = QueueJobState::Completed {
        output: PathBuf::from("exports/output (1).mkv"),
    };
    assert_eq!(
        completed_output(&completed),
        Some(Path::new("exports/output (1).mkv"))
    );
    for state in [
        QueueJobState::Waiting,
        QueueJobState::Running {
            output: PathBuf::from("exports/staging.mkv"),
        },
        QueueJobState::Cancelled,
        QueueJobState::Failed(QueueJobFailure::SourceChanged),
    ] {
        assert!(completed_output(&state).is_none());
    }
}

#[test]
fn queue_wakes_are_observable_before_notification_and_retired_events_are_drained() {
    let first = JobId::new(1);
    let second = JobId::new(2);
    let (sender, receiver) = mpsc::channel();
    let receiver = Mutex::new(receiver);
    let wake = queue_execution_wake(
        first,
        sender,
        MediaProcessWake::new(move |event| {
            assert_eq!(event, MediaProcessEvent::Progress);
            assert_eq!(receiver.lock().unwrap().try_recv().unwrap().job_id, first);
        }),
    );
    wake.notify(MediaProcessEvent::Progress);
    let workflow = QueueWorkflow::default();
    let sender = workflow.sender.clone();
    let stale = queue_execution_wake(first, sender.clone(), MediaProcessWake::default());
    let current = queue_execution_wake(second, sender, MediaProcessWake::default());
    stale.notify(MediaProcessEvent::Terminal);
    assert!(!workflow.drain_current_events(Some(second)));
    current.notify(MediaProcessEvent::Terminal);
    stale.notify(MediaProcessEvent::Progress);
    assert!(workflow.drain_current_events(Some(second)));
    assert!(!workflow.drain_current_events(Some(first)));
    current.notify(MediaProcessEvent::Progress);
    assert!(!workflow.drain_current_events(None));
}

#[test]
fn output_action_failure_preserves_the_recorded_path_in_feedback() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("numbered (1).mkv");
    let mut app = Application::default();
    for action in [OutputAction::Open, OutputAction::Reveal] {
        assert!(!app.settle_output_action(
            action,
            &output,
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "missing output"
            ))
        ));
        let message = app.queue_action_error.take().unwrap();
        assert!(message.contains(match action {
            OutputAction::Open => "Open output failed",
            OutputAction::Reveal => "Show in folder failed",
        }));
        assert!(message.contains(output.to_string_lossy().as_ref()));
        assert!(app.settle_output_action(action, &output, Ok(())));
        assert!(app.queue_action_error.is_none());
    }
}

fn start_test_app(directory: &Path) -> Application {
    use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
    use ::media::media::tools::MediaTools;
    Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            directory.join("missing-ffmpeg"),
            directory.join("missing-ffprobe"),
        ))),
        ..Application::default()
    }
}

fn add_start_entry(
    app: &mut Application,
    directory: &Path,
    name: &str,
    session: u64,
) -> entries::QueueEntryId {
    let source_path = directory.join(format!("{name}.mkv"));
    std::fs::write(&source_path, b"source fixture").unwrap();
    let mut media = crate::test_fixtures::remux::media();
    media.path = source_path.clone();
    let identity = SourceIdentity::read(&source_path).unwrap();
    let mut editor =
        OperationEditorState::new(session, Some(identity.clone()), media, Operation::Remux);
    editor
        .remux
        .set_custom_output_path(directory.join(format!("{name}-output.mkv")));
    let id = app.queue.entries.insert_ready(identity, editor).unwrap();
    app.queue.entries.settle_readiness_for_test();
    id
}

#[test]
fn start_uses_the_entire_intended_set_from_either_route() {
    for from_workspace in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = start_test_app(directory.path());
        let first = add_start_entry(&mut app, directory.path(), "first", 1);
        app.source_entry = Some(first);
        app.show_workspace(Operation::Remux);
        assert_eq!(app.start_label(), "Start processing");
        assert!(app.start_blocker().is_none());
        let second = add_start_entry(&mut app, directory.path(), "second", 2);
        assert!(app.queue.entries.move_pending(second, true));
        assert_eq!(app.start_label(), "Start queue");
        if !from_workspace {
            assert!(app.enter_queue());
        }
        assert_eq!(app.start_label(), "Start queue");
        assert!(app.start_blocker().is_none());
        assert!(!app.poll_media_queue(|| panic!("unexpected launch")));
        assert!(app.queue.scheduler().jobs().is_empty());
        assert!(matches!(
            app.queue_action(QueueAction::Start, MediaProcessWake::default),
            QueueEffect::Handled(true)
        ));
        assert_eq!(app.queue.pending_entry_count(), 0);
        assert!(app.queue.entry_editor_mut(first).is_none());
        assert!(app.queue.entry_editor_mut(second).is_none());
        let jobs = app.queue.scheduler().jobs();
        assert_eq!(jobs.len(), 2);
        for (job, name) in jobs.iter().zip(["second", "first"]) {
            assert!(
                matches!(job.operation(), QueuedOperation::Remux(request) if request.output == directory.path().join(format!("{name}-output.mkv")))
            );
            assert!(matches!(
                job.state(),
                QueueJobState::Failed(QueueJobFailure::ProcessStart(_))
            ));
        }
        assert!(matches!(
            app.queue_action(QueueAction::Start, || panic!("no work left")),
            QueueEffect::Handled(false)
        ));
    }
}

#[test]
fn start_rejects_unready_entries_without_consuming_ids_or_admitting_a_subset() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let first = add_start_entry(&mut app, directory.path(), "first", 1);
    let second = add_start_entry(&mut app, directory.path(), "second", 2);
    app.source_entry = Some(first);
    app.show_workspace(Operation::Remux);
    app.queue
        .entry_editor_mut(second)
        .unwrap()
        .remux
        .set_custom_output_path(directory.path().join("missing/invalid.mkv"));
    assert!(app.start_blocker().unwrap().contains("second.mkv"));
    assert!(matches!(
        app.queue_action(QueueAction::Start, || panic!("invalid set must not launch")),
        QueueEffect::Handled(false)
    ));
    assert!(app.queue.scheduler().jobs().is_empty());
    assert_eq!(app.queue.pending_entry_count(), 2);
    assert!(app.queue.entry_editor_mut(first).is_some());
    app.queue
        .entry_editor_mut(second)
        .unwrap()
        .remux
        .set_custom_output_path(directory.path().join("second-output.mkv"));
    assert!(app.start_blocker().is_none());
    assert!(matches!(
        app.queue_action(QueueAction::Start, MediaProcessWake::default),
        QueueEffect::Handled(true)
    ));
    assert_eq!(app.queue.scheduler().jobs()[0].id(), JobId::new(1));
}

#[test]
fn start_includes_retained_waiting_jobs_but_never_admits_while_inspection_is_pending() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let first = add_start_entry(&mut app, directory.path(), "waiting", 1);
    let admitted = app
        .queue
        .admit_pending(app.discovery.upscale_capabilities())
        .unwrap();
    let waiting = admitted[0].1;
    let second_path = directory.path().join("inspecting.mkv");
    std::fs::write(&second_path, b"fixture").unwrap();
    let second = app
        .queue
        .entries
        .import(
            second_path.clone(),
            entries::EntrySeed {
                session_id: 2,
                operation: Operation::Remux,
                defaults: crate::settings::operations::OperationDefaults::default(),
                output_directory: None,
            },
        )
        .unwrap();
    assert!(app.enter_queue());
    assert_eq!(app.start_label(), "Start queue");
    assert!(app.start_blocker().unwrap().contains("inspection"));
    assert!(matches!(
        app.queue_action(QueueAction::Start, || panic!("inspection must block Start")),
        QueueEffect::Handled(false)
    ));
    assert_eq!(app.queue.scheduler().jobs()[0].id(), waiting);
    assert_eq!(
        app.queue.scheduler().jobs()[0].state(),
        &QueueJobState::Waiting
    );
    assert_eq!(app.queue.pending_entry_count(), 1);
    let mut media = crate::test_fixtures::remux::media();
    media.path = second_path.clone();
    assert!(app.queue.entries.settle(
        second,
        Ok(::media::media::batch::BatchInspectedMedia {
            source_identity: SourceIdentity::read(&second_path).unwrap(),
            media,
        })
    ));
    app.queue
        .entry_editor_mut(second)
        .unwrap()
        .remux
        .set_custom_output_path(directory.path().join("inspected-output.mkv"));
    app.queue.entries.settle_readiness_for_test();
    assert!(!app.poll_media_queue(|| panic!("inspection must not start processing")));
    assert!(app.start_blocker().is_none());
    assert!(matches!(
        app.queue_action(QueueAction::Start, MediaProcessWake::default),
        QueueEffect::Handled(true)
    ));
    let jobs = app.queue.scheduler().jobs();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].id(), waiting);
    assert_eq!(jobs[1].id(), JobId::new(2));
    assert!(app.queue.entry_editor_mut(first).is_none());
    assert!(app.queue.entry_editor_mut(second).is_none());
}

#[test]
fn unfinished_work_count_includes_pending_entries_and_waiting_jobs_once() {
    use crate::{app::editor::OperationEditorState, queue::QueuedOperation};
    use ::media::{media::intake::SourceIdentity, remux::model::RemuxRequest};

    let directory = tempfile::tempdir().unwrap();
    let source_path = directory.path().join("source.mkv");
    let queued_path = directory.path().join("queued.mkv");
    std::fs::write(&source_path, b"source fixture").unwrap();
    std::fs::write(&queued_path, b"queued fixture").unwrap();

    let mut source_media = crate::test_fixtures::remux::media();
    source_media.path = source_path.clone();
    let source_identity = SourceIdentity::read(&source_path).unwrap();
    let mut editor = OperationEditorState::new(
        1,
        Some(source_identity.clone()),
        source_media,
        Operation::Remux,
    );
    editor
        .remux
        .set_custom_output_path(directory.path().join("source-output.mkv"));

    let mut app = Application::default();
    let entry = app
        .queue
        .entries
        .insert_ready(source_identity.clone(), editor)
        .unwrap();
    app.source_entry = Some(entry);
    app.show_workspace(Operation::Remux);
    assert_eq!(app.unfinished_work_count(), 1);

    let mut queued_media = crate::test_fixtures::remux::media();
    queued_media.path = queued_path.clone();
    let queued_identity = SourceIdentity::read(&queued_path).unwrap();
    app.queue
        .enqueue(
            &queued_identity,
            &queued_media,
            QueuedOperation::Remux(RemuxRequest {
                input: queued_path,
                output: directory.path().join("queued-output.mkv"),
                container: ::media::media::container::MediaContainer::Matroska,
            }),
        )
        .unwrap();

    assert_eq!(app.unfinished_work_count(), 2);
}

#[test]
fn pending_actions_duplicate_configuration_and_remove_only_confirmed_targets() {
    use crate::app::ShellOrigin;
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    app.show_queue(ShellOrigin::NoSource);
    let first = add_start_entry(&mut app, directory.path(), "first", 100);
    let second = add_start_entry(&mut app, directory.path(), "second", 101);
    let original = app.queue.entry_editor(first).unwrap().clone();
    assert!(app.duplicate_waiting(WaitingTarget::Pending(first)));
    let copy = app.queue.entries.pending_ids().last().unwrap();
    assert_ne!(copy, first);
    let editor = app.queue.entry_editor(copy).unwrap();
    assert_ne!(editor.session_id, original.session_id);
    assert_eq!(editor.frame_capture.session_id, editor.session_id);
    assert_eq!(editor.remux, original.remux);
    assert_eq!(editor.audio_mix, original.audio_mix);
    assert_eq!(editor.upscale, original.upscale);
    assert_eq!(editor.audio_extract, original.audio_extract);
    assert_eq!(
        editor.frame_capture.selection,
        original.frame_capture.selection
    );
    assert_eq!(editor.active_operation, original.active_operation);
    app.show_workspace(crate::app::Operation::Remux);
    assert!(!app.move_pending_entry(copy, true));
    assert!(!app.confirm_queue_removal(QueueRemoval::One(WaitingTarget::Pending(second))));
    assert_eq!(
        app.queue().pending_entry_ids().collect::<Vec<_>>(),
        [first, second, copy]
    );
    app.show_queue(ShellOrigin::NoSource);
    assert!(app.move_pending_entry(copy, true));
    assert_eq!(
        app.queue().pending_entry_ids().collect::<Vec<_>>(),
        [first, copy, second]
    );
    app.queue
        .entry_editor_mut(copy)
        .unwrap()
        .remux
        .set_custom_output_path(directory.path().join("copy.mkv"));
    assert_eq!(app.queue.entry_editor(first).unwrap().remux, original.remux);
    assert!(app.queue.scheduler().jobs().is_empty());
    let all = app.queue.removal_all().unwrap();
    let late = add_start_entry(&mut app, directory.path(), "late", 102);
    assert!(app.confirm_queue_removal(QueueRemoval::One(WaitingTarget::Pending(second))));
    assert!(!app.confirm_queue_removal(QueueRemoval::One(WaitingTarget::Pending(second))));
    assert!(app.confirm_queue_removal(all));
    assert_eq!(app.queue().pending_entry_ids().collect::<Vec<_>>(), [late]);
    assert!(original.media.path.exists());
    assert!(directory.path().join("second.mkv").exists());
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn remove_all_preserves_finished_history_and_rejects_active_or_terminal_targets() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let terminal = add_start_entry(&mut app, directory.path(), "terminal", 100);
    let terminal_job = app
        .queue
        .admit_pending(Some(
            ::media::upscale::draft::UpscaleEncoderCapabilities::Checking,
        ))
        .unwrap()[0]
        .1;
    assert!(app.queue.scheduler_mut().cancel_queue());
    let waiting = add_start_entry(&mut app, directory.path(), "waiting", 101);
    let waiting_job = app
        .queue
        .admit_pending(Some(
            ::media::upscale::draft::UpscaleEncoderCapabilities::Checking,
        ))
        .unwrap()[0]
        .1;
    let pending = add_start_entry(&mut app, directory.path(), "pending", 102);
    let snapshot = app.queue.removal_all().unwrap();
    assert!(
        !app.queue
            .confirm_removal(QueueRemoval::One(WaitingTarget::Admitted(terminal_job)))
    );
    assert!(
        app.queue
            .duplicate_waiting(WaitingTarget::Admitted(terminal_job), 103)
            .is_err()
    );
    assert!(app.queue.confirm_removal(snapshot));
    assert_eq!(app.queue.scheduler().jobs().len(), 1);
    assert_eq!(app.queue.scheduler().jobs()[0].id(), terminal_job);
    assert!(app.queue.entry_editor(terminal).is_some());
    assert!(app.queue.entry_editor(waiting).is_none());
    assert!(app.queue.entry_editor(pending).is_none());
    assert!(!app.queue.can_remove(WaitingTarget::Admitted(waiting_job)));
    assert!(app.queue.removal_all().is_none());
    for name in ["terminal", "waiting", "pending"] {
        assert!(directory.path().join(format!("{name}.mkv")).exists());
    }
}

#[test]
fn idle_waiting_edit_reuses_entry_and_start_admits_updated_draft() {
    use crate::app::ShellOrigin;
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let entry = add_start_entry(&mut app, directory.path(), "idle", 100);
    let job = app
        .queue
        .admit_pending(app.discovery.upscale_capabilities())
        .unwrap()[0]
        .1;
    app.show_queue(ShellOrigin::NoSource);
    assert!(app.open_waiting_job(job));
    assert_eq!(app.source_entry, Some(entry));
    assert!(app.queue.scheduler().jobs().is_empty());
    let output = directory.path().join("edited-output.mkv");
    app.source_workspace_editor_mut()
        .unwrap()
        .remux
        .set_custom_output_path(output.clone());
    app.queue.entries.settle_readiness_for_test();
    assert!(matches!(
        app.queue_action(QueueAction::Start, MediaProcessWake::default),
        QueueEffect::Handled(true)
    ));
    assert_eq!(app.queue.pending_entry_count(), 0);
    let readmitted = &app.queue.scheduler().jobs()[0];
    assert_ne!(readmitted.id(), job);
    assert_eq!(readmitted.operation().output(), output);
    assert!(app.queue.entry_editor_mut(entry).is_none());
}

#[test]
fn editing_one_waiting_job_leaves_other_entries_and_requests_unchanged() {
    use crate::app::ShellOrigin;
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let first = add_start_entry(&mut app, directory.path(), "first", 100);
    let second = add_start_entry(&mut app, directory.path(), "second", 101);
    let admitted = app
        .queue
        .admit_pending(app.discovery.upscale_capabilities())
        .unwrap();
    let first_job = admitted[0].1;
    let second_job = admitted[1].1;
    let second_request = app.queue.scheduler().jobs()[1].operation().clone();
    let pending = add_start_entry(&mut app, directory.path(), "pending", 102);
    let pending_draft = app.queue.entry_editor(pending).unwrap().remux.clone();

    app.show_queue(ShellOrigin::NoSource);
    assert!(app.open_waiting_job(first_job));
    assert_eq!(app.source_entry, Some(first));
    let output = directory.path().join("edited.mkv");
    let session = app.remux_context().unwrap().0;
    app.remux_draft_mut(session)
        .unwrap()
        .set_custom_output_path(output.clone());

    assert_eq!(
        app.queue.entry_editor(first).unwrap().remux.output_path(),
        output
    );
    assert_eq!(
        app.queue.entry_editor(pending).unwrap().remux,
        pending_draft
    );
    let jobs = app.queue.scheduler().jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id(), second_job);
    assert_eq!(jobs[0].operation(), &second_request);
    assert!(app.queue.entry_editor_mut(second).is_none());
    assert_eq!(
        app.queue.pending_entry_ids().collect::<Vec<_>>(),
        [first, pending]
    );
}

#[test]
fn shutdown_cancels_pre_admission_entries_and_waits_for_inflight_inspection() {
    use ::media::media::batch::BatchInspectedMedia;
    use std::time::Duration;

    let directory = tempfile::tempdir().unwrap();
    let mut app = Application::default();
    assert!(!app.has_unfinished_work());
    let ready = add_start_entry(&mut app, directory.path(), "ready", 1);
    let active_path = directory.path().join("inspecting.mkv");
    let deferred_path = directory.path().join("deferred.mkv");
    let mut pending = Vec::new();
    for (session_id, path) in [(2, &active_path), (3, &deferred_path)] {
        std::fs::write(path, b"source fixture").unwrap();
        let id = app
            .queue
            .entries
            .import(
                path.clone(),
                entries::EntrySeed {
                    session_id,
                    operation: Operation::Remux,
                    defaults: Default::default(),
                    output_directory: None,
                },
            )
            .unwrap();
        pending.push(id);
    }
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let (wake_tx, wake_rx) = mpsc::channel();
    let owner = BatchInspectionOwner::spawn_with(
        vec![active_path.clone()],
        move || {
            let _ = wake_tx.send(());
        },
        move |path| {
            started_tx.send(()).unwrap();
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            let mut media = crate::test_fixtures::remux::media();
            media.path = path.to_owned();
            Ok(BatchInspectedMedia {
                source_identity: SourceIdentity::read(path).unwrap(),
                media,
            })
        },
    )
    .unwrap();
    app.queue.inspection = Some(QueueInspectionSession {
        owner: Some(owner),
        active_entries: vec![pending[0]],
        pending: VecDeque::from([(deferred_path.clone(), pending[1])]),
        tools: MediaTools::new(
            directory.path().join("ffmpeg"),
            directory.path().join("ffprobe"),
        ),
        wake: Arc::new(|| {}),
    });
    started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(app.unfinished_work_count(), 3);
    assert!(app.has_unfinished_work());
    assert!(app.begin_shutdown());
    assert_eq!(app.unfinished_work_count(), 0);
    assert_eq!(
        app.queue.entries.cancelled_ids().collect::<Vec<_>>(),
        vec![ready, pending[0], pending[1]]
    );
    assert!(app.queue.inspection.as_ref().unwrap().pending.is_empty());
    assert!(!app.poll_shutdown(Default::default));
    release_tx.send(()).unwrap();
    wake_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(app.poll_shutdown(Default::default));
    assert!(!app.queue.is_inspecting());
    assert!(app.queue.scheduler().jobs().is_empty());
    assert_eq!(std::fs::read(active_path).unwrap(), b"source fixture");
    assert_eq!(std::fs::read(deferred_path).unwrap(), b"source fixture");
}

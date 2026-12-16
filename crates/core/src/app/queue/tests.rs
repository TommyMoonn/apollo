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
    for action in [OutputAction::Open, OutputAction::Reveal] {
        let message = action.failure(
            &output,
            std::io::Error::new(std::io::ErrorKind::NotFound, "missing output"),
        );
        assert!(message.contains(match action {
            OutputAction::Open => "Open output failed",
            OutputAction::Reveal => "Show in folder failed",
        }));
        assert!(message.contains(output.to_string_lossy().as_ref()));
        assert!(message.contains("missing output"));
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

fn retry_fixture(directory: &Path) -> (Application, JobId) {
    let mut app = start_test_app(directory);
    add_start_entry(&mut app, directory, "original", 1);
    let id = app
        .queue
        .admit_pending(app.discovery.upscale_capabilities())
        .unwrap()[0]
        .1;
    assert!(app.queue.scheduler.cancel_queue());
    assert!(app.enter_queue());
    (app, id)
}

fn begin_retry(app: &mut Application, id: JobId) -> Box<RetryCheck> {
    let QueueEffect::CheckRetry(check) = app.queue_action(QueueAction::Retry(id), || {
        panic!("retry must not start processing")
    }) else {
        panic!("expected a background check")
    };
    check
}

#[test]
fn retry_reads_only_on_validation_and_settles_once_across_navigation() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, id) = retry_fixture(directory.path());
    let original = app.queue.scheduler.jobs()[0].clone();
    let output = original.operation().output();
    std::fs::write(output, b"occupied").unwrap();
    let first = begin_retry(&mut app, id);
    let duplicate = begin_retry(&mut app, id);
    let (release, held) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        held.recv_timeout(ADMISSION_TIMEOUT).unwrap();
        first.validate()
    });
    assert!(app.enter_settings());
    std::fs::remove_file(output).unwrap();
    app.return_from_settings();
    release.send(()).unwrap();
    let first = worker.join().unwrap();
    let duplicate = duplicate.validate();
    app.settle_retry(first).unwrap();
    assert!(
        app.settle_retry(duplicate)
            .unwrap_err()
            .contains("queue changed")
    );
    assert_eq!(app.queue.scheduler.jobs()[0], original);
    assert_eq!(app.queue.scheduler.jobs().len(), 2);
    assert_eq!(
        app.queue.scheduler.jobs()[1].state(),
        &QueueJobState::Waiting
    );
    assert_eq!(app.queue.scheduler.run_state(), QueueRunState::Stopped);
}

#[test]
fn retry_reports_a_source_removed_after_the_click() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, id) = retry_fixture(directory.path());
    let check = begin_retry(&mut app, id);
    std::fs::remove_file(app.queue.scheduler.jobs()[0].media().path.clone()).unwrap();
    assert!(
        app.settle_retry(check.validate())
            .unwrap_err()
            .contains("unavailable")
    );
    assert_eq!(app.queue.scheduler.jobs().len(), 1);
}

#[test]
fn retry_discards_both_success_and_failure_after_queue_changes() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, id) = retry_fixture(directory.path());
    let success = begin_retry(&mut app, id).validate();
    let output = app.queue.scheduler.jobs()[0]
        .operation()
        .output()
        .to_owned();
    std::fs::write(&output, b"occupied").unwrap();
    let failure = begin_retry(&mut app, id).validate();
    assert!(failure.result.is_err());
    add_start_entry(&mut app, directory.path(), "another", 2);
    for result in [success, failure] {
        assert!(
            app.settle_retry(result)
                .unwrap_err()
                .contains("queue changed")
        );
    }
    assert_eq!(app.queue.scheduler.jobs().len(), 1);
    assert_eq!(std::fs::read(output).unwrap(), b"occupied");
}

#[test]
fn retry_cannot_restore_cleared_history_or_append_during_shutdown() {
    for shutdown in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, id) = retry_fixture(directory.path());
        let checked = begin_retry(&mut app, id).validate();
        if shutdown {
            assert!(app.begin_shutdown());
        } else {
            assert!(app.confirm_queue_action(app.queue.finished_targets()));
        }
        let before = app.queue.scheduler.jobs().to_vec();
        app.settle_retry(checked).unwrap();
        assert_eq!(app.queue.scheduler.jobs(), before);
    }
}

const ADMISSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

fn admission_wake() -> (MediaProcessWake, mpsc::Receiver<()>) {
    let (sender, receiver) = mpsc::channel();
    let wake = MediaProcessWake::new(move |event| {
        assert_eq!(event, MediaProcessEvent::Terminal);
        let _ = sender.send(());
    });
    (wake, receiver)
}

fn request_start(app: &mut Application) -> mpsc::Receiver<()> {
    let (wake, completed) = admission_wake();
    assert!(matches!(
        app.queue_action(QueueAction::Start, || wake.clone()),
        QueueEffect::Handled(true)
    ));
    assert!(app.admission_active());
    completed
}

fn settle_start(app: &mut Application, completed: mpsc::Receiver<()>) {
    completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    assert!(app.poll_media_queue(MediaProcessWake::default));
    assert!(!app.admission_active());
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
        let completed = request_start(&mut app);
        completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
        let (sender, terminal) = mpsc::channel();
        let wake = MediaProcessWake::new(move |_| {
            let _ = sender.send(());
        });
        assert!(app.poll_media_queue(|| wake.clone()));
        assert!(!app.admission_active());
        while app.queue.scheduler().is_running() {
            terminal.recv_timeout(ADMISSION_TIMEOUT).unwrap();
            app.poll_media_queue(|| wake.clone());
        }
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
fn known_failures_outweigh_earlier_inspection_and_follow_queue_order() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    app.queue
        .entries
        .import(
            directory.path().join("pending.mkv"),
            entries::EntrySeed {
                session_id: 1,
                operation: Operation::Remux,
                defaults: Default::default(),
                output_directory: None,
            },
        )
        .unwrap();
    let second = add_start_entry(&mut app, directory.path(), "second", 2);
    let third = add_start_entry(&mut app, directory.path(), "third", 3);
    for id in [second, third] {
        app.queue
            .entry_editor_mut(id)
            .unwrap()
            .remux
            .set_custom_output_path(directory.path().join(format!("missing/{}.mkv", id.get())));
    }
    app.queue.entries.settle_readiness_for_test();
    let blocked = app.start_status().unwrap();
    assert_eq!((blocked.attention, blocked.checking), (2, 1));
    assert_eq!(blocked.first_fix, Some(WaitingTarget::Pending(second)));
    assert!(blocked.message().contains("second.mkv"));
    app.source_entry = Some(third);
    app.show_workspace(Operation::Remux);
    assert!(app.open_start_fix(WaitingTarget::Pending(second)));
    assert_eq!(app.fix_origin(), Some(FixOrigin::Source));
    assert_eq!(app.source_workspace_entry_id(), Some(second));
    app.close_source();
    assert_eq!(app.active_operation(), Some(Operation::Remux));
    assert_eq!(app.source_workspace_entry_id(), Some(third));
    assert!(app.enter_queue());
    assert!(app.move_pending_entry(third, true));
    assert!(!app.open_start_fix(WaitingTarget::Pending(second)));
    assert_eq!(
        app.start_status().unwrap().first_fix,
        Some(WaitingTarget::Pending(third))
    );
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
    assert_eq!(app.start_status().unwrap().checking, 1);
    app.queue.entries.settle_readiness_for_test();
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
    app.queue.entries.settle_readiness_for_test();
    assert!(app.start_blocker().is_none());
    let completed = request_start(&mut app);
    settle_start(&mut app, completed);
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
    assert_eq!(app.start_blocker().as_deref(), Some("Checking 1 file"));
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
    let completed = request_start(&mut app);
    settle_start(&mut app, completed);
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
    let completed = request_start(&mut app);
    settle_start(&mut app, completed);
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
fn removing_active_inspection_requests_cancellation_before_releasing_ownership() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.mkv");
    std::fs::write(&path, b"source").unwrap();
    let mut app = Application::default();
    let id = app
        .queue
        .entries
        .import(
            path.clone(),
            entries::EntrySeed {
                session_id: 1,
                operation: Operation::Remux,
                defaults: Default::default(),
                output_directory: None,
            },
        )
        .unwrap();
    let (started, running) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let held = Mutex::new(held);
    let (observed, cancellation) = mpsc::channel();
    let (wake, notified) = mpsc::channel();
    let timeout = Duration::from_secs(10);
    let pool = InspectionPool::spawn_with(
        move || {
            let _ = wake.send(());
        },
        move |_, token| {
            started.send(()).unwrap();
            held.lock().unwrap().recv_timeout(timeout).unwrap();
            observed
                .send(token.load(std::sync::atomic::Ordering::Acquire))
                .unwrap();
            Err("retired".into())
        },
    )
    .unwrap();
    let mut session = QueueInspectionSession::new(None, Arc::new(|| {}));
    let token = pool.submit(0, path, Vec::new(), None).unwrap();
    session.active[0] = Some(ActiveInspection {
        id,
        attempt: app.queue.entries.inspection_attempt(id).unwrap(),
        cancellation: token,
    });
    session.pool = Some(pool);
    app.queue.inspection = Some(session);
    running.recv_timeout(timeout).unwrap();
    assert!(
        app.queue
            .confirm_removal(QueueRemoval::One(WaitingTarget::Pending(id)))
    );
    app.queue.poll_inspection(None, None);
    assert!(app.queue.is_inspecting());
    assert!(!app.queue.entry_exists(id));
    release.send(()).unwrap();
    assert!(cancellation.recv_timeout(timeout).unwrap());
    while app.queue.is_inspecting() {
        notified.recv_timeout(timeout).unwrap();
        app.queue.poll_inspection(None, None);
    }
    assert!(!app.queue.entry_exists(id));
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
    let (cancelled_tx, cancelled_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let (wake_tx, wake_rx) = mpsc::channel();
    let pool = InspectionPool::spawn_with(
        move || {
            let _ = wake_tx.send(());
        },
        move |path, cancellation| {
            started_tx.send(()).unwrap();
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            cancelled_tx
                .send(cancellation.load(std::sync::atomic::Ordering::Acquire))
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
    let mut session = QueueInspectionSession::new(
        Some(MediaTools::new(
            directory.path().join("ffmpeg"),
            directory.path().join("ffprobe"),
        )),
        Arc::new(|| {}),
    );
    let cancellation = pool
        .submit(0, active_path.clone(), Vec::new(), None)
        .unwrap();
    session.active[0] = Some(ActiveInspection {
        id: pending[0],
        attempt: app.queue.entries.inspection_attempt(pending[0]).unwrap(),
        cancellation,
    });
    session
        .pending
        .push_back((deferred_path.clone(), pending[1]));
    session.pool = Some(pool);
    app.queue.inspection = Some(session);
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
    assert!(cancelled_rx.recv_timeout(Duration::from_secs(10)).unwrap());
    loop {
        wake_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        if app.poll_shutdown(Default::default) {
            break;
        }
    }
    assert!(!app.queue.is_inspecting());
    assert!(app.queue.scheduler().jobs().is_empty());
    assert_eq!(std::fs::read(active_path).unwrap(), b"source fixture");
    assert_eq!(std::fs::read(deferred_path).unwrap(), b"source fixture");
}

/// Hold the real validation boundary independently of the foreground. No sleep,
/// real storage delay, or FFmpeg process is needed to exercise the race.
fn hold_admission(
    app: &mut Application,
    validate_first: bool,
) -> (mpsc::Sender<()>, mpsc::Receiver<()>) {
    let snapshot =
        entries::admission::Snapshot::capture(&app.queue, app.discovery.upscale_capabilities())
            .unwrap();
    let (wake, completed) = admission_wake();
    let (started, running) = mpsc::channel();
    let (release, held) = mpsc::channel();
    app.queue
        .admission
        .start_with(snapshot, wake, move |snapshot, cancelled| {
            let validated = validate_first.then(|| snapshot.validate(cancelled));
            started.send(()).unwrap();
            held.recv_timeout(ADMISSION_TIMEOUT).unwrap();
            validated.unwrap_or_else(|| snapshot.validate(cancelled))
        })
        .unwrap();
    running.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    (release, completed)
}

#[test]
fn start_pauses_playback_and_rechecks_the_frame_draft_after_decoder_exit() {
    for edit in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = start_test_app(directory.path());
        let path = directory.path().join("clip.mkv");
        std::fs::write(&path, b"source fixture").unwrap();
        let media = ::media::media::probe::parse_ffprobe_json(
            &path,
            include_bytes!("../../../../../tests/fixtures/ffprobe/complete_inventory.json"),
        )
        .unwrap();
        app.open_test_source(
            SourceIdentity::read(&path).unwrap(),
            media,
            Operation::FrameCapture,
        );
        app.queue.entries.settle_readiness_for_test();
        let session = app.frame_context().unwrap().1.session_id;
        let (tx, rx) = mpsc::channel();
        assert!(
            app.toggle_frame_playback(session, std::time::Instant::now(), move || {
                let _ = tx.send(());
            })
        );
        assert!(app.playback_active());
        let completed = request_start(&mut app);
        assert!(!app.playback_active());
        assert!(!app.frame_playback_allowed(session));
        assert!(!app.frame_copy_allowed(session));
        if edit {
            app.frame_draft_mut(session)
                .unwrap()
                .set_output_filename_stem("changed".into());
        }
        assert!(app.enter_queue());
        while !app.frame_work.playback_settled() {
            rx.recv_timeout(ADMISSION_TIMEOUT).unwrap();
        }
        settle_start(&mut app, completed);
        assert_eq!(app.queue.scheduler().jobs().len(), usize::from(!edit));
        if edit {
            assert!(app.queue_action_error().unwrap().contains("start again"));
            assert_eq!(app.queue.pending_entry_count(), 1);
        }
    }
}

#[test]
fn held_admission_blocks_double_start_but_allows_navigation_and_commits_once() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let first = add_start_entry(&mut app, directory.path(), "first", 1);
    add_start_entry(&mut app, directory.path(), "second", 2);
    app.source_entry = Some(first);
    app.show_workspace(Operation::Remux);
    let (release, completed) = hold_admission(&mut app, false);
    assert!(app.start_blocker().is_some());
    assert!(matches!(
        app.queue_action(QueueAction::Start, || panic!("duplicate Start")),
        QueueEffect::Handled(false)
    ));
    assert!(app.enter_queue());
    assert!(app.open_queue_entry(first));
    assert!(app.enter_queue());
    assert!(!app.poll_media_queue(|| panic!("cannot launch before validation")));
    assert!(app.queue.scheduler().jobs().is_empty());
    assert_eq!(app.queue.pending_entry_count(), 2);
    release.send(()).unwrap();
    settle_start(&mut app, completed);
    assert_eq!(
        app.queue
            .scheduler()
            .jobs()
            .iter()
            .map(QueuedJob::id)
            .collect::<Vec<_>>(),
        [JobId::new(1), JobId::new(2)]
    );
    assert_eq!(app.queue.pending_entry_count(), 0);
    assert!(!app.poll_media_queue(|| panic!("cannot launch twice")));
}

#[test]
fn held_admission_rejects_edited_removed_reordered_and_restored_drafts() {
    for mutation in [
        "edit",
        "restore",
        "remove",
        "reorder",
        "reorder back",
        "add",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = start_test_app(directory.path());
        let first = add_start_entry(&mut app, directory.path(), "first", 1);
        let second = add_start_entry(&mut app, directory.path(), "second", 2);
        app.show_queue(super::super::ShellOrigin::NoSource);
        let (release, completed) = hold_admission(&mut app, true);
        match mutation {
            "edit" | "restore" => {
                app.queue
                    .entry_editor_mut(first)
                    .unwrap()
                    .remux
                    .set_custom_output_path(directory.path().join("changed.mkv"));
                if mutation == "restore" {
                    app.queue
                        .entry_editor_mut(first)
                        .unwrap()
                        .remux
                        .set_custom_output_path(directory.path().join("first-output.mkv"));
                }
            }
            "remove" => assert!(
                app.confirm_queue_removal(QueueRemoval::One(WaitingTarget::Pending(second)))
            ),
            "reorder" | "reorder back" => {
                assert!(app.move_pending_entry(second, true));
                if mutation == "reorder back" {
                    assert!(app.move_pending_entry(second, false));
                }
            }
            "add" => {
                add_start_entry(&mut app, directory.path(), "third", 3);
            }
            _ => unreachable!(),
        }
        release.send(()).unwrap();
        completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
        assert!(
            app.poll_media_queue(|| panic!("stale result must not launch")),
            "{mutation}"
        );
        assert!(!app.admission_active());
        assert!(app.queue.scheduler().jobs().is_empty(), "{mutation}");
        assert!(app.queue_action_error().unwrap().contains("changed"));
        assert!(app.queue.entry_is_editable(first));
        let completed = request_start(&mut app);
        settle_start(&mut app, completed);
        assert_eq!(app.queue.scheduler().jobs()[0].id(), JobId::new(1));
    }
}

#[test]
fn start_validation_failure_on_last_entry_preserves_every_draft_and_job_id() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let first = add_start_entry(&mut app, directory.path(), "first", 1);
    let second = add_start_entry(&mut app, directory.path(), "second", 2);
    // Advisory checks are already settled. The authoritative worker must catch
    // the replacement despite the existing ready projection.
    let path = directory.path().join("second.mkv");
    std::fs::write(&path, b"replacement with different length").unwrap();
    assert!(app.start_blocker().is_none());
    let completed = request_start(&mut app);
    completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    assert!(app.poll_media_queue(|| panic!("failed set must not launch")));
    // The rejected source is reported through its own refreshed evidence.
    app.queue.entries.settle_readiness_for_test();
    assert!(
        app.start_blocker()
            .is_some_and(|reason| reason.contains("second.mkv: Source changed"))
    );
    assert!(app.queue.scheduler().jobs().is_empty());
    assert!(app.queue.entry_is_editable(first) && app.queue.entry_is_editable(second));
    assert!(!directory.path().join("first-output.mkv").exists());
    assert!(app.queue.entries.remove_pending(second));
    let completed = request_start(&mut app);
    settle_start(&mut app, completed);
    assert_eq!(app.queue.scheduler().jobs()[0].id(), JobId::new(1));
}

#[test]
fn retained_waiting_request_is_validated_and_order_revision_is_checked() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    add_start_entry(&mut app, directory.path(), "waiting-a", 1);
    add_start_entry(&mut app, directory.path(), "waiting-b", 2);
    let retained = app
        .queue
        .admit_pending(app.discovery.upscale_capabilities())
        .unwrap();
    let waiting = app.queue.scheduler().jobs().to_vec();
    add_start_entry(&mut app, directory.path(), "pending", 3);
    let (release, completed) = hold_admission(&mut app, true);
    assert!(
        app.queue
            .scheduler
            .move_waiting(retained[1].1, WaitingJobMove::Earlier)
            .unwrap()
    );
    assert!(
        app.queue
            .scheduler
            .move_waiting(retained[1].1, WaitingJobMove::Later)
            .unwrap()
    );
    release.send(()).unwrap();
    completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    assert!(app.poll_media_queue(|| panic!("retired order must not launch")));
    assert_eq!(app.queue.scheduler().jobs(), waiting);
    std::fs::remove_file(directory.path().join("waiting-b.mkv")).unwrap();
    assert!(app.start_blocker().is_none());
    let completed = request_start(&mut app);
    completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    assert!(app.poll_media_queue(|| panic!("missing waiting source must block whole set")));
    assert!(app.queue_action_error().unwrap().contains("waiting-b.mkv"));
    assert_eq!(app.queue.scheduler().jobs(), waiting);
    assert_eq!(app.queue.pending_entry_count(), 1);
}

#[test]
fn cancel_start_retires_even_a_successful_result_and_waits_for_worker() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let entry = add_start_entry(&mut app, directory.path(), "pending", 1);
    let (release, completed) = hold_admission(&mut app, true);
    assert!(matches!(
        app.queue_action(QueueAction::CancelAdmission, || panic!(
            "cancel must not launch"
        )),
        QueueEffect::Handled(true)
    ));
    assert!(app.admission_active() && app.admission_retired());
    assert!(app.queue.entry_is_editable(entry));
    assert!(matches!(
        app.queue_action(QueueAction::Start, || panic!(
            "retired worker still owns slot"
        )),
        QueueEffect::Handled(false)
    ));
    release.send(()).unwrap();
    completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    assert!(app.poll_media_queue(|| panic!("retired success must not launch")));
    assert!(!app.admission_active());
    assert!(app.queue.scheduler().jobs().is_empty());
    let completed = request_start(&mut app);
    settle_start(&mut app, completed);
    assert_eq!(app.queue.scheduler().jobs()[0].id(), JobId::new(1));
}

#[test]
fn cancel_queue_and_shutdown_retire_admission_before_any_launch() {
    for shutdown in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = start_test_app(directory.path());
        let entry = add_start_entry(&mut app, directory.path(), "pending", 1);
        let (release, completed) = hold_admission(&mut app, true);
        if shutdown {
            assert!(app.begin_shutdown());
            assert!(!app.poll_shutdown(|| panic!("closing cannot launch")));
        } else {
            assert!(app.confirm_queue_action(app.queue.cancellation_targets()));
        }
        release.send(()).unwrap();
        completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
        if shutdown {
            assert!(app.poll_shutdown(|| panic!("closing cannot launch")));
        } else {
            assert!(app.poll_media_queue(|| panic!("cancelled queue cannot launch")));
        }
        assert!(!app.admission_active());
        assert!(app.queue.scheduler().jobs().is_empty());
        assert_eq!(app.queue.pending_entry_count(), 0);
        assert_eq!(
            app.queue.entries.cancelled_ids().collect::<Vec<_>>(),
            [entry]
        );
    }
}

#[test]
fn admission_worker_failure_releases_slot_without_admitting_anything() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    add_start_entry(&mut app, directory.path(), "pending", 1);
    let snapshot =
        entries::admission::Snapshot::capture(&app.queue, app.discovery.upscale_capabilities())
            .unwrap();
    let (wake, completed) = admission_wake();
    app.queue
        .admission
        .start_with(snapshot, wake, |_, _| panic!("controlled worker failure"))
        .unwrap();
    completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    assert!(app.poll_media_queue(|| panic!("failed worker must not launch")));
    assert!(!app.admission_active());
    assert!(
        app.queue_action_error()
            .unwrap()
            .contains("stopped unexpectedly")
    );
    assert_eq!(app.queue.pending_entry_count(), 1);
    assert!(app.queue.scheduler().jobs().is_empty());
    let completed = request_start(&mut app);
    settle_start(&mut app, completed);
    assert_eq!(app.queue.scheduler().jobs()[0].id(), JobId::new(1));
}

#[cfg(unix)]
#[test]
fn start_rechecks_destination_aliases_after_advisory_readiness() {
    use std::os::unix::fs::symlink;
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let mut app = start_test_app(root);
    let first = add_start_entry(&mut app, root, "first", 1);
    let second = add_start_entry(&mut app, root, "second", 2);
    let left = root.join("left");
    let right = root.join("right");
    let alias = root.join("alias");
    std::fs::create_dir(&left).unwrap();
    std::fs::create_dir(&right).unwrap();
    symlink(&right, &alias).unwrap();
    for (entry, output) in [
        (first, left.join("output.mkv")),
        (second, alias.join("output.mkv")),
    ] {
        app.queue
            .entry_editor_mut(entry)
            .unwrap()
            .remux
            .set_custom_output_path(output);
    }
    app.queue.entries.settle_readiness_for_test();
    assert!(app.start_blocker().is_none());
    std::fs::remove_file(&alias).unwrap();
    symlink(&left, &alias).unwrap();
    assert!(app.start_blocker().is_none());
    let completed = request_start(&mut app);
    completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    assert!(app.poll_media_queue(|| panic!("aliased destinations must block launch")));
    assert!(app.queue_action_error().unwrap().contains("second.mkv"));
    assert!(
        app.queue_action_error()
            .unwrap()
            .contains("Another pending entry")
    );
    assert!(app.queue.scheduler().jobs().is_empty());
    assert_eq!(app.queue.pending_entry_count(), 2);
    assert_eq!(std::fs::read_dir(&left).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&right).unwrap().count(), 0);
}

#[test]
fn start_rejects_a_destination_removed_after_advisory_readiness() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let mut app = start_test_app(root);
    add_start_entry(&mut app, root, "first", 1);
    let second = add_start_entry(&mut app, root, "second", 2);
    let removed = root.join("output-parent");
    std::fs::create_dir(&removed).unwrap();
    app.queue
        .entry_editor_mut(second)
        .unwrap()
        .remux
        .set_custom_output_path(removed.join("output.mkv"));
    app.queue.entries.settle_readiness_for_test();
    std::fs::remove_dir(&removed).unwrap();
    assert!(app.start_blocker().is_none());
    let completed = request_start(&mut app);
    completed.recv_timeout(ADMISSION_TIMEOUT).unwrap();
    assert!(app.poll_media_queue(|| panic!("missing destination must block launch")));
    assert!(app.queue_action_error().unwrap().contains("second.mkv"));
    assert!(app.queue.scheduler().jobs().is_empty());
    assert_eq!(app.queue.pending_entry_count(), 2);
    assert!(!removed.exists());
    assert!(!root.join("first-output.mkv").exists());
}

#[test]
fn inspection_replenishes_vacant_slots_with_bounded_selection_priority() {
    use ::media::media::batch::BatchInspectedMedia;
    use std::{collections::HashSet, sync::atomic::AtomicUsize, time::Duration};
    let timeout = Duration::from_secs(10);
    let directory = tempfile::tempdir().unwrap();
    let mut workflow = QueueWorkflow::default();
    let paths: Vec<_> = (0..7)
        .map(|index| {
            let path = directory.path().join(format!("{index}.mkv"));
            std::fs::write(&path, b"fixture").unwrap();
            path
        })
        .collect();
    let ids: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            workflow
                .entries
                .import(
                    path.clone(),
                    entries::EntrySeed {
                        session_id: index as u64,
                        operation: Operation::Remux,
                        defaults: Default::default(),
                        output_directory: None,
                    },
                )
                .unwrap()
        })
        .collect();
    let (started, running) = mpsc::channel();
    let (permits, gates): (Vec<_>, Vec<_>) = (0..paths.len())
        .map(|_| {
            let (tx, rx) = mpsc::channel();
            (tx, Mutex::new(rx))
        })
        .unzip();
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let worker_active = active.clone();
    let worker_peak = peak.clone();
    let (wake, notified) = mpsc::channel();
    let (cancelled, cancellation_observed) = mpsc::channel();
    let pool = InspectionPool::spawn_with(
        move || {
            let _ = wake.send(());
        },
        move |path, cancellation| {
            let index: usize = path.file_stem().unwrap().to_str().unwrap().parse().unwrap();
            let current = worker_active.fetch_add(1, Ordering::AcqRel) + 1;
            worker_peak.fetch_max(current, Ordering::AcqRel);
            started.send(index).unwrap();
            gates[index].lock().unwrap().recv_timeout(timeout).unwrap();
            worker_active.fetch_sub(1, Ordering::AcqRel);
            if index == 0 {
                cancelled
                    .send(cancellation.load(Ordering::Acquire))
                    .unwrap();
                return Err("cancelled after cleanup".into());
            }
            if index == 1 {
                return Err("probe failed".into());
            }
            assert!(!cancellation.load(Ordering::Acquire));
            let mut media = crate::test_fixtures::remux::media();
            media.path = path.to_owned();
            Ok(BatchInspectedMedia {
                source_identity: SourceIdentity::read(path).unwrap(),
                media,
            })
        },
    )
    .unwrap();
    let mut session =
        QueueInspectionSession::new(Some(MediaTools::new("ffmpeg", "ffprobe")), Arc::new(|| {}));
    session.pool = Some(pool);
    session
        .pending
        .extend(paths.iter().cloned().zip(ids.iter().copied()));
    workflow.inspection = Some(session);
    workflow.poll_inspection(None, None);
    assert_eq!(
        HashSet::from([
            running.recv_timeout(timeout).unwrap(),
            running.recv_timeout(timeout).unwrap()
        ]),
        HashSet::from([0, 1])
    );
    // B fails while A stays held. Selected E should start immediately.
    permits[1].send(()).unwrap();
    notified.recv_timeout(timeout).unwrap();
    workflow.poll_inspection(None, Some(ids[4]));
    assert_eq!(running.recv_timeout(timeout).unwrap(), 4);
    assert_eq!(workflow.entry_error(ids[1]), Some("probe failed"));
    assert!(workflow.entry_is_inspecting(ids[0]));
    // Remove a queued entry; it must never start.
    assert!(workflow.confirm_removal(QueueRemoval::One(WaitingTarget::Pending(ids[3]))));
    // A second priority request cannot starve the oldest eligible entry.
    permits[4].send(()).unwrap();
    notified.recv_timeout(timeout).unwrap();
    workflow.poll_inspection(None, Some(ids[6]));
    assert_eq!(running.recv_timeout(timeout).unwrap(), 2);
    permits[2].send(()).unwrap();
    notified.recv_timeout(timeout).unwrap();
    workflow.poll_inspection(None, Some(ids[6]));
    assert_eq!(running.recv_timeout(timeout).unwrap(), 6);
    permits[6].send(()).unwrap();
    notified.recv_timeout(timeout).unwrap();
    workflow.poll_inspection(None, None);
    assert_eq!(running.recv_timeout(timeout).unwrap(), 5);
    assert!(workflow.entry_is_inspecting(ids[0]));
    assert_eq!(
        workflow.pending_entry_ids().collect::<Vec<_>>(),
        vec![ids[0], ids[1], ids[2], ids[4], ids[5], ids[6]]
    );
    // Cancellation cannot retire A's owner before its cleanup. The other
    // slot can still finish normally while A is held.
    assert!(workflow.confirm_removal(QueueRemoval::One(WaitingTarget::Pending(ids[0]))));
    permits[5].send(()).unwrap();
    notified.recv_timeout(timeout).unwrap();
    workflow.poll_inspection(None, None);
    assert!(workflow.entry_editor(ids[5]).is_some());
    assert!(workflow.is_inspecting());
    permits[0].send(()).unwrap();
    assert!(cancellation_observed.recv_timeout(timeout).unwrap());
    while workflow.is_inspecting() {
        notified.recv_timeout(timeout).unwrap();
        workflow.poll_inspection(None, None);
    }
    assert!(running.try_recv().is_err());
    assert_eq!(peak.load(Ordering::Acquire), MAX_BATCH_INSPECTIONS);
    assert_eq!(active.load(Ordering::Acquire), 0);
    assert!(!workflow.entry_exists(ids[0]));
    assert_eq!(
        workflow.pending_entry_ids().collect::<Vec<_>>(),
        vec![ids[1], ids[2], ids[4], ids[5], ids[6]]
    );
    for index in [2, 4, 5, 6] {
        assert_eq!(
            workflow.entry_editor(ids[index]).unwrap().media.path,
            paths[index]
        );
    }
}

#[test]
fn intake_and_navigation_do_not_wait_for_a_held_identity_read() {
    use crate::app::{
        NavigationState,
        dialogs::InputDialogOrigin,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    use ::media::media::batch::BatchInspectedMedia;
    use std::time::Duration;

    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("held.mkv");
    let second = directory.path().join("next.mkv");
    for path in [&first, &second] {
        std::fs::write(path, b"source").unwrap();
    }
    let tools = MediaTools::new("missing-ffmpeg", "missing-ffprobe");
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(tools.clone())),
        ..Application::default()
    };
    let (started, running) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let held = Mutex::new(held);
    let (wake, notified) = mpsc::channel();
    let timeout = Duration::from_secs(10);
    let blocked = first.clone();
    let pool = InspectionPool::spawn_with(
        move || {
            let _ = wake.send(());
        },
        move |path, _| {
            if path == blocked {
                started.send(()).unwrap();
                held.lock().unwrap().recv_timeout(timeout).unwrap();
            }
            let identity = SourceIdentity::read(path).map_err(|error| error.to_string())?;
            let mut media = crate::test_fixtures::remux::media();
            media.path = path.to_path_buf();
            Ok(BatchInspectedMedia {
                source_identity: identity,
                media,
            })
        },
    )
    .unwrap();
    let mut session = QueueInspectionSession::new(Some(tools), Arc::new(|| {}));
    session.pool = Some(pool);
    app.queue.inspection = Some(session);
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![first.clone()], || {});
    running.recv_timeout(timeout).unwrap();
    let first_id = app.source_workspace_entry_id().unwrap();
    assert_eq!(app.source_workspace_path(), Some(first.as_path()));
    assert!(app.source_workspace_is_inspecting());
    assert!(app.source_workspace_media().is_none());
    assert!(app.enter_queue());
    assert!(matches!(app.navigation(), NavigationState::Queue { .. }));
    app.return_from_queue();
    app.accept_source_paths(
        InputDialogOrigin::capture(&app),
        vec![second.clone()],
        || {},
    );
    let second_id = app.source_workspace_entry_id().unwrap();
    assert_ne!(first_id, second_id);
    assert_eq!(app.source_workspace_path(), Some(second.as_path()));
    while app.source_workspace_is_inspecting() {
        notified.recv_timeout(timeout).unwrap();
        app.poll_background(Default::default);
    }
    assert_eq!(app.source_workspace_media().unwrap().path, second);
    assert!(app.queue.entry_is_inspecting(first_id));
    assert!(app.enter_queue());
    assert!(app.confirm_queue_removal(QueueRemoval::One(WaitingTarget::Pending(first_id))));
    app.return_from_queue();
    release.send(()).unwrap();
    while app.queue.is_inspecting() {
        notified.recv_timeout(timeout).unwrap();
        app.poll_background(Default::default);
    }
    assert_eq!(app.source_workspace_entry_id(), Some(second_id));
    assert_eq!(app.source_workspace_media().unwrap().path, second);
    assert!(!app.queue.entry_exists(first_id));
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[cfg(unix)]
#[test]
fn inspection_cache_survives_idle_sessions_without_reusing_drafts_or_stale_tool_metadata() {
    use std::{os::unix::fs::PermissionsExt, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.mkv");
    let probe = dir.path().join("ffprobe");
    let count = dir.path().join("ffprobe.count");
    std::fs::write(&source, b"source fixture").unwrap();
    let write_probe = |duration: &str| {
        let script = format!(
            "#!/bin/sh\nprintf x >> \"$0.count\"\nprintf '%s' '{{\"streams\":[{{\"index\":0,\"codec_type\":\"video\",\"codec_name\":\"h264\",\"width\":1280,\"height\":720}}],\"format\":{{\"duration\":\"{duration}\"}}}}'\n"
        );
        std::fs::write(&probe, script).unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    write_probe("2");
    let tools = MediaTools::new(dir.path().join("ffmpeg"), &probe);
    let mut workflow = QueueWorkflow::default();
    let import = |workflow: &mut QueueWorkflow, session| {
        let (wake, notified) = mpsc::channel();
        let id = workflow
            .import_paths(
                vec![source.clone()],
                QueueImportSeed {
                    session_ids: vec![session],
                    operation: Operation::Remux,
                    defaults: Default::default(),
                    output_directory: None,
                },
                Some(tools.clone()),
                move || {
                    let _ = wake.send(());
                },
            )
            .unwrap()[0];
        workflow.poll_inspection(Some(&tools), Some(id));
        while workflow.is_inspecting() {
            notified.recv_timeout(Duration::from_secs(10)).unwrap();
            workflow.poll_inspection(Some(&tools), Some(id));
        }
        id
    };
    let first = import(&mut workflow, 1);
    let custom = dir.path().join("custom.mp4");
    workflow
        .entries
        .editor_mut(first)
        .unwrap()
        .remux
        .set_custom_output_path(custom.clone());
    assert!(workflow.entries.remove_pending(first));
    let reopened = import(&mut workflow, 2);
    let editor = workflow.entries.editor(reopened).unwrap();
    assert_eq!(editor.session_id, 2);
    assert_ne!(editor.remux.output_path(), custom);
    assert_eq!(editor.media.duration, Some(Duration::from_secs(2)));
    assert_eq!(std::fs::read(&count).unwrap(), b"x");
    write_probe("300");
    let refreshed = import(&mut workflow, 3);
    assert_ne!(refreshed, reopened);
    assert_eq!(
        workflow.entries.editor(reopened).unwrap().media.duration,
        Some(Duration::from_secs(2))
    );
    assert_eq!(
        workflow.entries.editor(refreshed).unwrap().media.duration,
        Some(Duration::from_secs(300))
    );
    assert_eq!(std::fs::read(&count).unwrap(), b"xx");
}

mod inspection_retry;

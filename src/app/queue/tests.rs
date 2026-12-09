use super::*;
use crate::media::process::MediaProcessEvent;
use crate::queue::QueueJobFailure;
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
    use crate::native::OutputAction;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("numbered (1).mkv");
    let mut app = Application::default();
    for action in [OutputAction::Open, OutputAction::Reveal] {
        assert!(!app.settle_output_action(action, &output, action.run(&output)));
        let message = app.queue_action_error.take().unwrap();
        assert!(message.contains(action.label()));
        assert!(message.contains(output.to_string_lossy().as_ref()));
        assert!(app.settle_output_action(action, &output, Ok(())));
        assert!(app.queue_action_error.is_none());
    }
}

#[test]
fn process_now_admits_the_selected_pending_entry_and_starts_it() {
    use crate::{
        app::{
            discovery::{MediaToolsDiscovery, MediaToolsState},
            editor::OperationEditorState,
        },
        media::{intake::SourceIdentity, tools::MediaTools},
        queue::{QueueJobFailure, QueueJobState, QueuedOperation},
    };

    let directory = tempfile::tempdir().unwrap();
    let source_path = directory.path().join("source.mkv");
    std::fs::write(&source_path, b"source fixture").unwrap();
    let mut media = crate::remux::draft::tests::media();
    media.path = source_path.clone();
    let identity = SourceIdentity::read(&source_path).unwrap();
    let output = directory.path().join("selected-output.mkv");
    let mut editor = OperationEditorState::new(1, Some(identity.clone()), media, Operation::Remux);
    editor.remux.set_custom_output_path(output.clone());

    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            directory.path().join("missing-ffmpeg"),
            directory.path().join("missing-ffprobe"),
        ))),
        ..Application::default()
    };
    let entry = app.queue.entries.insert_ready(identity, editor).unwrap();
    app.source_entry = Some(entry);
    app.show_workspace(Operation::Remux);

    assert!(app.source_entry_process_now_allowed(entry));
    assert!(app.process_source_entry_now(entry, MediaProcessWake::default));

    assert_eq!(app.queue.pending_entry_count(), 0);
    assert!(app.queue.entry_editor_mut(entry).is_none());
    let job = &app.queue.scheduler().jobs()[0];
    assert!(matches!(
        job.operation(),
        QueuedOperation::Remux(request) if request.output == output
    ));
    assert!(matches!(
        job.state(),
        QueueJobState::Failed(QueueJobFailure::ProcessStart(_))
    ));
}

#[test]
fn process_now_allows_other_pending_entries_but_requires_an_idle_scheduler() {
    use crate::{
        app::{
            discovery::{MediaToolsDiscovery, MediaToolsState},
            editor::OperationEditorState,
        },
        media::{intake::SourceIdentity, tools::MediaTools},
    };

    let directory = tempfile::tempdir().unwrap();
    let first_path = directory.path().join("first.mkv");
    let second_path = directory.path().join("second.mkv");
    std::fs::write(&first_path, b"first fixture").unwrap();
    std::fs::write(&second_path, b"second fixture").unwrap();

    let mut first_media = crate::remux::draft::tests::media();
    first_media.path = first_path.clone();
    let first_identity = SourceIdentity::read(&first_path).unwrap();
    let first_editor = OperationEditorState::new(
        1,
        Some(first_identity.clone()),
        first_media,
        Operation::Remux,
    );
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            directory.path().join("missing-ffmpeg"),
            directory.path().join("missing-ffprobe"),
        ))),
        ..Application::default()
    };
    let first = app
        .queue
        .entries
        .insert_ready(first_identity, first_editor)
        .unwrap();
    app.source_entry = Some(first);
    app.show_workspace(Operation::Remux);
    assert!(app.source_entry_process_now_allowed(first));

    let mut second_media = crate::remux::draft::tests::media();
    second_media.path = second_path.clone();
    let second_identity = SourceIdentity::read(&second_path).unwrap();
    let second_editor = OperationEditorState::new(
        2,
        Some(second_identity.clone()),
        second_media.clone(),
        Operation::Remux,
    );
    app.queue
        .entries
        .insert_ready(second_identity.clone(), second_editor)
        .unwrap();
    assert!(app.source_entry_process_now_allowed(first));

    app.queue
        .enqueue(
            &second_identity,
            &second_media,
            QueuedOperation::Remux(crate::remux::model::RemuxRequest {
                input: second_path,
                output: directory.path().join("queued-output.mkv"),
                container: crate::media::container::MediaContainer::Matroska,
            }),
        )
        .unwrap();
    assert!(!app.source_entry_process_now_allowed(first));
}

#[test]
fn unfinished_work_count_includes_pending_entries_and_waiting_jobs_once() {
    use crate::{
        app::editor::OperationEditorState, media::intake::SourceIdentity, queue::QueuedOperation,
        remux::model::RemuxRequest,
    };

    let directory = tempfile::tempdir().unwrap();
    let source_path = directory.path().join("source.mkv");
    let queued_path = directory.path().join("queued.mkv");
    std::fs::write(&source_path, b"source fixture").unwrap();
    std::fs::write(&queued_path, b"queued fixture").unwrap();

    let mut source_media = crate::remux::draft::tests::media();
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

    let mut queued_media = crate::remux::draft::tests::media();
    queued_media.path = queued_path.clone();
    let queued_identity = SourceIdentity::read(&queued_path).unwrap();
    app.queue
        .enqueue(
            &queued_identity,
            &queued_media,
            QueuedOperation::Remux(RemuxRequest {
                input: queued_path,
                output: directory.path().join("queued-output.mkv"),
                container: crate::media::container::MediaContainer::Matroska,
            }),
        )
        .unwrap();

    assert_eq!(app.unfinished_work_count(), 2);

    let mut legacy_source = Application::default();
    legacy_source.source.restore(queued_identity, queued_media);
    assert_eq!(legacy_source.unfinished_work_count(), 0);
}

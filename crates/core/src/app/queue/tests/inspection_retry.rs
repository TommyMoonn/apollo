//! Retry inspection after missing tools, failed probes and changed sources.
use super::*;
use crate::app::{
    dialogs::InputDialogOrigin,
    discovery::{MediaToolsDiscovery, MediaToolsState},
};
use ::media::media::batch::BatchInspectedMedia;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Condvar, atomic::AtomicUsize},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(10);

type Replies = Arc<(
    Mutex<HashMap<usize, VecDeque<Result<MediaFile, String>>>>,
    Condvar,
)>;

/// Inspection pool whose every call is held until the test replies to it.
/// Calls are numbered in start order so concurrent attempts stay distinct.
struct Inspector {
    replies: Replies,
    started: mpsc::Receiver<(usize, PathBuf)>,
    notified: mpsc::Receiver<()>,
}

impl Inspector {
    fn install(app: &mut Application, tools: Option<MediaTools>) -> Self {
        assert!(
            !app.queue.is_inspecting(),
            "previous inspection owner is idle"
        );
        let (started_tx, started) = mpsc::channel();
        let (wake, notified) = mpsc::channel();
        let replies: Replies = Arc::default();
        let worker_replies = replies.clone();
        let calls = AtomicUsize::new(0);
        let pool = InspectionPool::spawn_with(
            move || {
                let _ = wake.send(());
            },
            move |path, _| {
                let call = calls.fetch_add(1, Ordering::AcqRel);
                started_tx.send((call, path.to_path_buf())).unwrap();
                let (lock, changed) = &*worker_replies;
                let mut replies = lock.lock().unwrap();
                let reply = loop {
                    if let Some(reply) = replies.get_mut(&call).and_then(VecDeque::pop_front) {
                        break reply;
                    }
                    let (next, wait) = changed.wait_timeout(replies, TIMEOUT).unwrap();
                    assert!(!wait.timed_out(), "inspection reply was never sent");
                    replies = next;
                };
                let mut media = reply?;
                media.path = path.to_path_buf();
                Ok(BatchInspectedMedia {
                    source_identity: SourceIdentity::read(path).map_err(|e| e.to_string())?,
                    media,
                })
            },
        )
        .unwrap();
        let mut session = QueueInspectionSession::new(tools, Arc::new(|| {}));
        session.pool = Some(pool);
        app.queue.inspection = Some(session);
        Self {
            replies,
            started,
            notified,
        }
    }

    fn started(&self) -> (usize, PathBuf) {
        self.started.recv_timeout(TIMEOUT).unwrap()
    }

    fn assert_idle(&self) {
        assert!(self.started.try_recv().is_err(), "unexpected inspection");
    }

    fn reply(&self, call: usize, result: Result<MediaFile, String>) {
        let (lock, changed) = &*self.replies;
        lock.lock()
            .unwrap()
            .entry(call)
            .or_default()
            .push_back(result);
        changed.notify_all();
    }

    fn settle(&self, app: &mut Application, until: impl Fn(&Application) -> bool) {
        while !until(app) {
            self.notified.recv_timeout(TIMEOUT).unwrap();
            app.poll_background(|| panic!("inspection never starts processing"));
        }
    }

    /// Let the idle pool retire so a later attempt can use a fresh inspector.
    fn drain(&self, app: &mut Application) {
        self.settle(app, |app| !app.queue.is_inspecting());
    }
}

fn tools(directory: &Path) -> MediaTools {
    MediaTools::new(directory.join("ffmpeg.exe"), directory.join("ffprobe.exe"))
}

fn ready(directory: &Path) -> Application {
    Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(tools(directory))),
        ..Application::default()
    }
}

fn source(directory: &Path, name: &str) -> PathBuf {
    let path = directory.join(name);
    std::fs::write(&path, b"source fixture").unwrap();
    path
}

fn assert_not_processing(app: &Application) {
    assert!(app.queue.scheduler().jobs().is_empty());
    assert!(!app.queue.scheduler().is_started());
}

#[test]
fn tool_repair_resumes_inspection_once_and_retry_keeps_entry_session_and_edits() {
    let directory = tempfile::tempdir().unwrap();
    let path = source(directory.path(), "source.mkv");
    let mut app = Application::default();
    let inspector = Inspector::install(&mut app, None);
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![path.clone()], || {});
    let id = app.source_workspace_entry_id().unwrap();
    let session = app.source_workspace_session_id().unwrap();
    assert_eq!(
        app.queue.pending_entry_rows(None)[0].status,
        "Waiting for media tools"
    );
    // Already waiting: a retry cannot add a second owner.
    assert!(!app.can_retry_inspection(id));
    if app.active_operation() != Some(Operation::AudioExtract) {
        assert!(app.select_operation(Operation::AudioExtract));
    }
    app.audio_extract_draft_mut(session)
        .unwrap()
        .1
        .set_output_filename_stem("kept-name".into());
    app.poll_background(|| panic!("no processing"));
    inspector.assert_idle();

    app.discovery =
        MediaToolsDiscovery::with_state(MediaToolsState::Ready(tools(directory.path())));
    app.poll_background(|| panic!("tool repair resumes inspection only"));
    let (call, started) = inspector.started();
    assert_eq!(started, path);
    app.poll_background(|| panic!("no processing"));
    inspector.assert_idle();
    inspector.reply(call, Err("probe failed".into()));
    inspector.settle(&mut app, |app| !app.source_workspace_is_inspecting());
    assert_eq!(
        app.source_workspace_error().as_deref(),
        Some("probe failed")
    );
    assert!(app.source_workspace_can_retry_inspection());
    assert!(app.queue.pending_entry_rows(None)[0].retry_inspection);
    inspector.drain(&mut app);

    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    assert!(app.retry_inspection(id, || {}));
    // Repeated activation coalesces into the attempt already queued.
    assert!(!app.retry_inspection(id, || {}));
    assert!(!app.source_workspace_can_retry_inspection());
    let (call, started) = inspector.started();
    assert_eq!(started, path);
    inspector.reply(call, Ok(crate::test_fixtures::audio_extract::media()));
    inspector.settle(&mut app, |app| app.source_workspace_media().is_some());
    assert_eq!(app.source_workspace_entry_id(), Some(id));
    assert_eq!(app.source_workspace_session_id(), Some(session));
    assert_eq!(
        app.audio_extract_context()
            .unwrap()
            .2
            .output_filename_stem(),
        "kept-name"
    );
    assert_eq!(app.queue.pending_entry_count(), 1);
    inspector.drain(&mut app);
    inspector.assert_idle();
    assert_not_processing(&app);
}

#[test]
fn obsolete_attempt_cannot_overwrite_the_retried_result() {
    let directory = tempfile::tempdir().unwrap();
    let path = source(directory.path(), "source.mkv");
    let mut app = ready(directory.path());
    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![path.clone()], || {});
    let id = app.source_workspace_entry_id().unwrap();
    let (obsolete, _) = inspector.started();
    // Another owner settled the entry while its worker is still held.
    assert!(app.queue.entries.settle(id, Err("worker lost".into())));
    assert!(app.retry_inspection(id, || {}));
    let (current, started) = inspector.started();
    assert_eq!(started, path);
    let mut retried = crate::test_fixtures::remux::media();
    retried.duration = Some(Duration::from_secs(2));
    inspector.reply(current, Ok(retried));
    inspector.settle(&mut app, |app| app.source_workspace_media().is_some());
    let mut obsolete_media = crate::test_fixtures::remux::media();
    obsolete_media.duration = Some(Duration::from_secs(99));
    inspector.reply(obsolete, Ok(obsolete_media));
    inspector.drain(&mut app);
    assert_eq!(
        app.source_workspace_media().unwrap().duration,
        Some(Duration::from_secs(2))
    );
    assert_not_processing(&app);
}

#[test]
fn changed_source_reinspects_the_same_draft_and_never_substitutes_tracks() {
    let directory = tempfile::tempdir().unwrap();
    let path = source(directory.path(), "source.mkv");
    let mut app = ready(directory.path());
    let mut media = crate::test_fixtures::audio_extract::media();
    media.path = path.clone();
    let id = app.open_test_source(
        SourceIdentity::read(&path).unwrap(),
        media.clone(),
        Operation::AudioExtract,
    );
    let session = app.source_workspace_session_id().unwrap();
    {
        let editor = app.queue.entry_editor_mut(id).unwrap();
        assert!(editor.audio_extract.select_stream(&media, 7));
        editor
            .audio_extract
            .set_output_filename_stem("named".into());
    }
    app.queue.entries.settle_readiness_for_test();
    assert!(!app.source_workspace_can_retry_inspection());

    std::fs::write(&path, b"rewritten source fixture").unwrap();
    app.queue.entries.retry_readiness(id);
    app.queue.entries.settle_readiness_for_test();
    assert!(
        app.source_readiness_error()
            .is_some_and(|error| error.contains("Source changed"))
    );
    assert!(app.source_workspace_can_retry_inspection());

    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    assert!(app.retry_inspection(id, || {}));
    assert!(app.source_workspace_is_reinspecting());
    assert!(app.start_blocker().is_some());
    // The draft stays editable while its source is inspected again.
    app.audio_extract_draft_mut(session)
        .unwrap()
        .1
        .set_format(::media::audio_extract::model::AudioExtractFormat::Flac);
    let (call, _) = inspector.started();
    let mut changed = media.clone();
    changed.audio_streams[1].codec = Some("aac".into());
    inspector.reply(call, Ok(changed));
    inspector.settle(&mut app, |app| !app.source_workspace_is_reinspecting());
    inspector.drain(&mut app);

    assert_eq!(app.source_workspace_entry_id(), Some(id));
    assert_eq!(app.source_workspace_session_id(), Some(session));
    let editor = app.queue.entry_editor(id).unwrap();
    assert_eq!(editor.audio_extract.selected_stream_index(), None);
    assert_eq!(editor.audio_extract.output_filename_stem(), "named");
    assert_eq!(
        editor.audio_extract.format(),
        ::media::audio_extract::model::AudioExtractFormat::Flac
    );
    // A changed selected track clears the mix rather than dropping it silently.
    assert_eq!(editor.audio_mix.selected_count(), 0);
    app.queue.entries.settle_readiness_for_test();
    assert_eq!(app.source_readiness_error(), None);
    assert!(
        app.start_blocker()
            .is_some_and(|reason| reason.contains("Select one audio track"))
    );

    // An unchanged track keeps its selection across another re-inspection.
    let current = app.queue.entry_editor(id).unwrap().media.clone();
    assert!(
        app.queue
            .entry_editor_mut(id)
            .unwrap()
            .audio_extract
            .select_stream(&current, 3)
    );
    std::fs::write(&path, b"rewritten again").unwrap();
    app.queue.entries.retry_readiness(id);
    app.queue.entries.settle_readiness_for_test();
    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    assert!(app.retry_inspection(id, || {}));
    let (call, _) = inspector.started();
    inspector.reply(call, Ok(current));
    inspector.drain(&mut app);
    assert_eq!(
        app.queue
            .entry_editor(id)
            .unwrap()
            .audio_extract
            .selected_stream_index(),
        Some(3)
    );
    app.queue.entries.settle_readiness_for_test();
    assert_eq!(app.start_blocker(), None);
    assert_not_processing(&app);
}

#[test]
fn missing_source_failure_stays_retryable_and_removal_retires_the_attempt() {
    let directory = tempfile::tempdir().unwrap();
    let path = source(directory.path(), "source.mkv");
    let mut app = ready(directory.path());
    let mut media = crate::test_fixtures::remux::media();
    media.path = path.clone();
    let id = app.open_test_source(
        SourceIdentity::read(&path).unwrap(),
        media,
        Operation::Remux,
    );
    std::fs::remove_file(&path).unwrap();
    app.queue.entries.settle_readiness_for_test();
    assert!(app.source_workspace_can_retry_inspection());

    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    assert!(app.retry_inspection(id, || {}));
    let (call, _) = inspector.started();
    inspector.reply(call, Err("The selected file no longer exists.".into()));
    inspector.drain(&mut app);
    app.queue.entries.settle_readiness_for_test();
    assert_eq!(
        app.source_readiness_error(),
        Some("The selected file no longer exists.")
    );
    assert!(app.source_workspace_can_retry_inspection());

    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    assert!(app.retry_inspection(id, || {}));
    let (call, _) = inspector.started();
    assert!(app.enter_queue());
    assert!(app.confirm_queue_removal(QueueRemoval::One(WaitingTarget::Pending(id))));
    assert!(!app.can_retry_inspection(id));
    std::fs::write(&path, b"restored").unwrap();
    inspector.reply(call, Ok(crate::test_fixtures::remux::media()));
    inspector.drain(&mut app);
    assert!(!app.queue.entry_exists(id));
    assert_eq!(app.queue.pending_entry_count(), 0);
    assert_not_processing(&app);
}

#[test]
fn close_during_retry_waits_for_the_attempt_without_processing() {
    let directory = tempfile::tempdir().unwrap();
    let path = source(directory.path(), "source.mkv");
    let mut app = ready(directory.path());
    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![path], || {});
    let id = app.source_workspace_entry_id().unwrap();
    let (call, _) = inspector.started();
    inspector.reply(call, Err("probe failed".into()));
    inspector.drain(&mut app);

    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    assert!(app.retry_inspection(id, || {}));
    let (call, _) = inspector.started();
    assert!(app.begin_shutdown());
    assert!(!app.retry_inspection(id, || {}));
    assert!(!app.poll_shutdown(|| panic!("closing never processes")));
    inspector.reply(call, Ok(crate::test_fixtures::remux::media()));
    loop {
        inspector.notified.recv_timeout(TIMEOUT).unwrap();
        if app.poll_shutdown(|| panic!("closing never processes")) {
            break;
        }
    }
    assert_eq!(app.unfinished_work_count(), 0);
    assert!(app.queue.entry_editor(id).is_none());
    assert_not_processing(&app);
}

#[test]
fn duplicate_paths_and_failed_replacement_keep_one_owner_and_the_newer_selection() {
    let directory = tempfile::tempdir().unwrap();
    let accepted = source(directory.path(), "accepted.mkv");
    let replacement = source(directory.path(), "replacement.mkv");
    let newer = source(directory.path(), "newer.mkv");
    let mut app = ready(directory.path());
    let mut media = crate::test_fixtures::remux::media();
    media.path = accepted.clone();
    let accepted_id = app.open_test_source(
        SourceIdentity::read(&accepted).unwrap(),
        media,
        Operation::Remux,
    );
    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    app.accept_source_paths(
        InputDialogOrigin::capture(&app),
        vec![replacement.clone()],
        || {},
    );
    let replacement_id = app.source_workspace_entry_id().unwrap();
    let (call, _) = inspector.started();
    inspector.reply(call, Err("probe failed".into()));
    inspector.settle(&mut app, |app| app.source_workspace_error().is_some());
    // The failed replacement never disturbs the accepted draft.
    assert_eq!(
        app.queue.entry_editor(accepted_id).unwrap().media.path,
        accepted
    );
    assert!(app.source_workspace_can_retry_inspection());
    inspector.drain(&mut app);

    // Re-adding the failed path twice retries the same entry exactly once.
    let inspector = Inspector::install(&mut app, Some(tools(directory.path())));
    assert!(app.enter_queue());
    app.accept_source_paths(
        InputDialogOrigin::capture(&app),
        vec![replacement.clone(), replacement.clone()],
        || {},
    );
    assert_eq!(
        app.queue.pending_entry_ids().collect::<Vec<_>>(),
        [accepted_id, replacement_id]
    );
    let (replacement_call, started) = inspector.started();
    assert_eq!(started, replacement);
    assert!(!app.retry_inspection(replacement_id, || {}));

    // A newer selection is not replaced when the held retry settles.
    app.return_from_queue();
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![newer.clone()], || {});
    let newer_id = app.source_workspace_entry_id().unwrap();
    let (newer_call, started) = inspector.started();
    assert_eq!(started, newer);
    inspector.reply(replacement_call, Ok(crate::test_fixtures::remux::media()));
    inspector.settle(&mut app, |app| {
        app.queue.entry_editor(replacement_id).is_some()
    });
    assert_eq!(app.source_workspace_entry_id(), Some(newer_id));
    assert!(app.source_workspace_is_inspecting());
    inspector.reply(newer_call, Ok(crate::test_fixtures::remux::media()));
    inspector.drain(&mut app);
    assert_eq!(app.source_workspace_media().unwrap().path, newer);
    inspector.assert_idle();
    assert_eq!(app.queue.pending_entry_count(), 3);
    assert_not_processing(&app);
}

#[test]
fn start_rejecting_a_changed_source_surfaces_retry_inspection_without_admitting() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = start_test_app(directory.path());
    let id = add_start_entry(&mut app, directory.path(), "changed", 1);
    assert!(app.enter_queue());
    std::fs::write(
        directory.path().join("changed.mkv"),
        b"rewritten after inspection",
    )
    .unwrap();
    assert!(!app.can_retry_inspection(id));
    let completed = request_start(&mut app);
    settle_start(&mut app, completed);
    // The row and Start explanation carry the failure; no duplicate feedback.
    assert!(app.queue_action_error().is_none());
    app.queue.entries.settle_readiness_for_test();
    assert!(
        app.start_blocker()
            .is_some_and(|reason| reason.contains("Source changed"))
    );
    let row = &app
        .queue
        .pending_entry_rows(app.discovery.upscale_capabilities())[0];
    assert!(row.status.contains("Source changed"));
    assert!(row.retry_inspection);
    assert!(app.can_retry_inspection(id));
    assert_not_processing(&app);
}

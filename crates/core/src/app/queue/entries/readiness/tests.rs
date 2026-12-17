use super::*;
use crate::app::{Operation, OperationEditorState, queue::QueueWorkflow};
use ::media::{
    media::model::{MediaFile, MediaStream, StreamKind},
    upscale::draft::UpscaleEncoderCapabilities,
};
use std::{fs, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(10);
fn entry(queue: &mut QueueWorkflow, root: &Path, name: &str, session: u64) -> QueueEntryId {
    let path = root.join(format!("{name}.mp4"));
    fs::write(&path, b"source").unwrap();
    let identity = SourceIdentity::read(&path).unwrap();
    let media = MediaFile {
        path,
        duration: Some(Duration::from_secs(10)),
        streams: vec![MediaStream {
            stream_index: 0,
            kind: StreamKind::Video,
            codec: Some("h264".into()),
        }],
        video_streams: Vec::new(),
        audio_streams: Vec::new(),
    };
    let mut editor =
        OperationEditorState::new(session, Some(identity.clone()), media, Operation::Remux);
    editor
        .remux
        .set_custom_output_path(root.join(format!("{name}-output.mp4")));
    queue.entries.insert_ready(identity, editor).unwrap()
}
fn output(queue: &mut QueueWorkflow, id: QueueEntryId, path: PathBuf) {
    queue
        .entries
        .editor_mut(id)
        .unwrap()
        .remux
        .set_custom_output_path(path);
}
fn status(queue: &QueueWorkflow, id: QueueEntryId) -> Option<EntryReadiness> {
    queue
        .readiness_projection(Some(UpscaleEncoderCapabilities::Checking))
        .readiness
        .iter()
        .find_map(|(entry, state)| (*entry == id).then(|| state.clone()))
}

#[test]
fn held_check_does_not_block_edits_and_superseded_revisions_cannot_enable_start() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut queue = QueueWorkflow::default();
    let id = entry(&mut queue, root, "first", 1);
    let (started, running) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let (wake, notified) = mpsc::channel();
    queue.entries.dispatch_readiness(
        None,
        move || wake.send(()).unwrap(),
        move |request| {
            let result = request.validate();
            started.send(()).unwrap();
            blocked.recv_timeout(TIMEOUT).unwrap();
            result
        },
    );
    running.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(status(&queue, id), Some(EntryReadiness::Checking));
    assert!(
        queue
            .pending_start_blocker(Some(UpscaleEncoderCapabilities::Checking))
            .is_some()
    );
    // An A -> B -> A edit must retire the first A revision too.
    output(&mut queue, id, root.join("missing/output.mp4"));
    queue
        .entries
        .dispatch_readiness(None, || {}, |_| panic!("same entry dispatched twice"));
    output(&mut queue, id, root.join("new-name.mp4"));
    queue
        .entries
        .dispatch_readiness(None, || {}, |_| panic!("same entry dispatched twice"));
    assert_eq!(status(&queue, id), Some(EntryReadiness::Checking));
    release.send(()).unwrap();
    notified.recv_timeout(TIMEOUT).unwrap();
    assert!(queue.entries.poll_readiness());
    assert_eq!(status(&queue, id), Some(EntryReadiness::Checking));
    queue.entries.settle_readiness_for_test();
    assert_eq!(status(&queue, id), Some(EntryReadiness::Ready));
    // Once accepted, a rename in the same parent requires no new filesystem work.
    output(&mut queue, id, root.join("another-name.mp4"));
    assert!(
        !queue
            .entries
            .refresh_readiness(None, || panic!("unchanged parent must not check"))
    );
    assert!(!queue.entries.readiness_active());
    assert_eq!(status(&queue, id), Some(EntryReadiness::Ready));
    queue
        .entries
        .editor_mut(id)
        .unwrap()
        .remux
        .set_output_filename_stem("".into());
    assert!(matches!(
        status(&queue, id),
        Some(EntryReadiness::NotReady(_))
    ));
    assert!(
        !queue
            .entries
            .refresh_readiness(None, || panic!("empty stem must not change parent"))
    );
    assert!(!queue.entries.readiness_active());
    queue
        .entries
        .editor_mut(id)
        .unwrap()
        .remux
        .set_output_filename_stem("restored".into());
    assert_eq!(status(&queue, id), Some(EntryReadiness::Ready));
    assert!(queue.scheduler().jobs().is_empty());
}

#[test]
fn removed_entry_cannot_settle_and_next_entry_is_checked() {
    let temp = tempfile::tempdir().unwrap();
    let mut queue = QueueWorkflow::default();
    let first = entry(&mut queue, temp.path(), "first", 1);
    let second = entry(&mut queue, temp.path(), "second", 2);
    let (release, blocked) = mpsc::channel();
    let (wake, notified) = mpsc::channel();
    queue.entries.dispatch_readiness(
        None,
        move || wake.send(()).unwrap(),
        move |request| {
            blocked.recv_timeout(TIMEOUT).unwrap();
            request.validate()
        },
    );
    assert!(queue.entries.remove_pending(first));
    release.send(()).unwrap();
    notified.recv_timeout(TIMEOUT).unwrap();
    assert!(queue.entries.poll_readiness());
    assert_eq!(status(&queue, first), None);
    assert_eq!(status(&queue, second), Some(EntryReadiness::Checking));
    queue.entries.settle_readiness_for_test();
    assert_eq!(status(&queue, second), Some(EntryReadiness::Ready));
}

#[test]
fn filesystem_failures_settle_and_explicit_retry_rechecks_same_parent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut queue = QueueWorkflow::default();
    let id = entry(&mut queue, root, "first", 1);
    let folder = root.join("destination");
    fs::create_dir(&folder).unwrap();
    output(&mut queue, id, folder.join("output.mp4"));
    fs::remove_dir(&folder).unwrap();
    queue.entries.settle_readiness_for_test();
    assert!(
        matches!(status(&queue,id), Some(EntryReadiness::NotReady(reason)) if reason.contains("Output folder"))
    );
    fs::create_dir(&folder).unwrap();
    assert!(
        !queue
            .entries
            .refresh_readiness(None, || panic!("no implicit retry loop"))
    );
    assert!(!queue.entries.readiness_active());
    queue.entries.retry_readiness(id);
    assert_eq!(status(&queue, id), Some(EntryReadiness::Checking));
    queue.entries.settle_readiness_for_test();
    assert_eq!(status(&queue, id), Some(EntryReadiness::Ready));
    fs::write(root.join("first.mp4"), b"different length").unwrap();
    queue.entries.retry_readiness(id);
    queue.entries.settle_readiness_for_test();
    assert!(
        matches!(status(&queue,id), Some(EntryReadiness::NotReady(reason)) if reason.contains("Source changed"))
    );
    assert!(queue.scheduler().jobs().is_empty());
}

#[test]
fn worker_panic_is_actionable_and_retry_can_settle() {
    let temp = tempfile::tempdir().unwrap();
    let mut queue = QueueWorkflow::default();
    let id = entry(&mut queue, temp.path(), "first", 1);
    let (wake, notified) = mpsc::channel();
    queue.entries.dispatch_readiness(
        None,
        move || wake.send(()).unwrap(),
        |_| panic!("worker failure"),
    );
    notified.recv_timeout(TIMEOUT).unwrap();
    assert!(queue.entries.poll_readiness());
    assert!(
        matches!(status(&queue,id), Some(EntryReadiness::NotReady(reason)) if reason.contains("Readiness check failed"))
    );
    queue.entries.retry_readiness(id);
    queue.entries.settle_readiness_for_test();
    assert_eq!(status(&queue, id), Some(EntryReadiness::Ready));
}

#[cfg(unix)]
#[test]
fn accepted_parent_aliases_block_conflicts_without_more_filesystem_reads() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut queue = QueueWorkflow::default();
    let first = entry(&mut queue, root, "first", 1);
    let second = entry(&mut queue, root, "second", 2);
    let folder = root.join("destination");
    let alias = root.join("alias");
    fs::create_dir(&folder).unwrap();
    std::os::unix::fs::symlink(&folder, &alias).unwrap();
    output(&mut queue, first, folder.join("output.mp4"));
    output(&mut queue, second, alias.join("output.mp4"));
    queue.entries.settle_readiness_for_test();
    assert_eq!(status(&queue, first), Some(EntryReadiness::Ready));
    assert!(
        matches!(status(&queue,second), Some(EntryReadiness::NotReady(reason)) if reason.contains("Another pending entry"))
    );
    // The projection must use accepted evidence even if the alias disappears.
    fs::remove_file(&alias).unwrap();
    assert!(
        matches!(status(&queue,second), Some(EntryReadiness::NotReady(reason)) if reason.contains("Another pending entry"))
    );
    output(&mut queue, second, alias.join("different.mp4"));
    assert_eq!(status(&queue, second), Some(EntryReadiness::Ready));
    assert!(
        queue
            .admit_pending(Some(UpscaleEncoderCapabilities::Checking))
            .is_err()
    );
    assert!(queue.scheduler().jobs().is_empty());
}

#[test]
fn shutdown_retires_pending_checks_and_waits_for_both_active_reads() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = crate::app::Application::default();
    let first = entry(&mut app.queue, temp.path(), "first", 1);
    let second = entry(&mut app.queue, temp.path(), "second", 2);
    let third = entry(&mut app.queue, temp.path(), "third", 3);
    output(&mut app.queue, second, temp.path().join("other/output.mp4"));
    let (wake, notified) = mpsc::channel();
    let releases = [first, second].map(|id| {
        let (release, blocked) = mpsc::channel();
        let wake = wake.clone();
        app.queue.entries.dispatch_readiness(
            Some(id),
            move || wake.send(()).unwrap(),
            move |request| {
                blocked.recv_timeout(TIMEOUT).unwrap();
                request.validate()
            },
        );
        release
    });
    assert!(app.begin_shutdown());
    assert!(!app.poll_shutdown(|| panic!("no processing during shutdown")));
    assert!(!app.refresh_readiness(|| panic!("no new validation during shutdown")));
    releases[1].send(()).unwrap();
    notified.recv_timeout(TIMEOUT).unwrap();
    assert!(!app.poll_shutdown(|| panic!("no processing during shutdown")));
    releases[0].send(()).unwrap();
    notified.recv_timeout(TIMEOUT).unwrap();
    assert!(app.poll_shutdown(|| panic!("no processing during shutdown")));
    for id in [first, second, third] {
        assert_eq!(status(&app.queue, id), Some(EntryReadiness::Cancelled));
    }
}

#[cfg(unix)]
#[test]
fn admitted_destination_evidence_reserves_alias_until_job_is_removed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut queue = QueueWorkflow::default();
    let folder = root.join("destination");
    let alias = root.join("alias");
    fs::create_dir(&folder).unwrap();
    std::os::unix::fs::symlink(&folder, &alias).unwrap();
    let first = entry(&mut queue, root, "first", 1);
    output(&mut queue, first, folder.join("output.mp4"));
    queue.entries.settle_readiness_for_test();
    let job = queue
        .admit_pending(Some(UpscaleEncoderCapabilities::Checking))
        .unwrap()[0]
        .1;
    let second = entry(&mut queue, root, "second", 2);
    output(&mut queue, second, alias.join("output.mp4"));
    queue.entries.settle_readiness_for_test();
    assert!(
        matches!(status(&queue,second), Some(EntryReadiness::NotReady(reason)) if reason.contains("reserved"))
    );
    assert!(queue.confirm_removal(crate::app::queue::QueueRemoval::One(
        crate::app::queue::WaitingTarget::Admitted(job)
    )));
    assert_eq!(status(&queue, second), Some(EntryReadiness::Ready));
    assert!(!queue.entries.refresh_readiness(None, || panic!(
        "reservation removal does not invalidate filesystem evidence"
    )));
}

#[test]
fn stalled_parent_leaves_a_slot_for_independent_work_and_selection_yields_to_fifo() {
    let temp = tempfile::tempdir().unwrap();
    let mut queue = QueueWorkflow::default();
    let root = temp.path();
    let first = entry(&mut queue, root, "first", 1);
    let sibling = entry(&mut queue, root, "sibling", 2);
    let local = entry(&mut queue, root, "local", 3);
    let selected = entry(&mut queue, root, "selected", 4);
    for id in [first, sibling] {
        output(&mut queue, id, root.join(format!("slow/{}.mp4", id.get())));
    }
    let (release, blocked) = mpsc::channel();
    let (wake, notified) = mpsc::channel();
    let signal = wake.clone();
    queue.entries.dispatch_readiness(
        Some(selected),
        move || signal.send(()).unwrap(),
        Request::validate,
    );
    queue.entries.dispatch_readiness(
        Some(local),
        move || wake.send(()).unwrap(),
        move |request| {
            assert_eq!(request.entry, first);
            blocked.recv_timeout(TIMEOUT).unwrap();
            request.validate()
        },
    );
    notified.recv_timeout(TIMEOUT).unwrap();
    queue.entries.poll_readiness();
    assert_eq!(status(&queue, selected), Some(EntryReadiness::Ready));
    let (done, ready) = mpsc::channel();
    queue
        .entries
        .refresh_readiness(None, move || done.send(()).unwrap());
    ready.recv_timeout(TIMEOUT).unwrap();
    queue.entries.poll_readiness();
    assert_eq!(status(&queue, local), Some(EntryReadiness::Ready));
    assert_eq!(status(&queue, sibling), Some(EntryReadiness::Checking));
    release.send(()).unwrap();
    notified.recv_timeout(TIMEOUT).unwrap();
    queue.entries.poll_readiness();
    assert!(matches!(
        status(&queue, first),
        Some(EntryReadiness::NotReady(_))
    ));
    queue.entries.settle_readiness_for_test();
    assert!(matches!(
        status(&queue, sibling),
        Some(EntryReadiness::NotReady(_))
    ));
}

#[test]
fn batch_shares_only_parent_evidence_and_start_still_rechecks_the_folder() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut queue = QueueWorkflow::default();
    let folder = root.join("output");
    fs::create_dir(&folder).unwrap();
    let first = entry(&mut queue, root, "a", 1);
    let second = entry(&mut queue, root, "b", 2);
    let changed = entry(&mut queue, root, "c", 3);
    for id in [first, second, changed] {
        output(&mut queue, id, folder.join(format!("{}.mp4", id.get())));
    }
    let (wake, notified) = mpsc::channel();
    queue
        .entries
        .dispatch_readiness(None, move || wake.send(()).unwrap(), Request::validate);
    notified.recv_timeout(TIMEOUT).unwrap();
    assert!(queue.entries.poll_readiness());
    fs::remove_dir(&folder).unwrap();
    fs::write(root.join("c.mp4"), b"replaced source").unwrap();
    queue.entries.settle_readiness_for_test();
    assert_eq!(status(&queue, second), Some(EntryReadiness::Ready));
    assert!(
        matches!(status(&queue,changed),Some(EntryReadiness::NotReady(reason)) if reason.contains("Source changed"))
    );
    assert!(queue.entries.remove_pending(changed));
    assert!(
        queue
            .admit_pending(Some(UpscaleEncoderCapabilities::Checking))
            .is_err()
    );
    assert!(queue.scheduler().jobs().is_empty());
    queue.entries.retry_readiness(second);
    queue.entries.settle_readiness_for_test();
    assert!(
        matches!(status(&queue,second),Some(EntryReadiness::NotReady(reason)) if reason.contains("Output folder"))
    );
}

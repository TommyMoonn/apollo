use super::*;
use crate::queue::QueueRunState;
use ::media::{
    media::{
        container::MediaContainer,
        model::{MediaStream, StreamKind},
    },
    remux::model::RemuxRequest,
};
use std::{fs, path::Path, time::Duration};

const CHECKING: Option<UpscaleEncoderCapabilities<'static>> =
    Some(UpscaleEncoderCapabilities::Checking);

fn source(directory: &Path, name: &str) -> MediaFile {
    let path = directory.join(name);
    fs::write(&path, b"source").unwrap();
    MediaFile {
        path,
        duration: Some(Duration::from_secs(10)),
        streams: vec![MediaStream {
            stream_index: 0,
            kind: StreamKind::Video,
            codec: Some("h264".to_owned()),
        }],
        video_streams: Vec::new(),
        audio_streams: Vec::new(),
    }
}

fn readiness(queue: &QueueWorkflow, id: QueueEntryId) -> Option<EntryReadiness> {
    queue
        .entries
        .readiness(&queue.scheduler, CHECKING)
        .into_iter()
        .find_map(|(entry, state)| (entry == id).then_some(state))
}

fn inspected(media: &MediaFile) -> BatchInspectedMedia {
    BatchInspectedMedia {
        source_identity: SourceIdentity::read(&media.path).unwrap(),
        media: media.clone(),
    }
}

fn import(entries: &mut QueueEntries, media: &MediaFile, session_id: u64) -> QueueEntryId {
    let mut defaults = OperationDefaults::default();
    defaults.remux.container = MediaContainer::Mp4;
    entries
        .import(
            media.path.clone(),
            EntrySeed {
                session_id,
                operation: Operation::Remux,
                defaults,
                output_directory: None,
            },
        )
        .unwrap()
}

fn ready(entries: &mut QueueEntries, media: &MediaFile, session_id: u64) -> QueueEntryId {
    let id = import(entries, media, session_id);
    assert!(entries.settle(id, Ok(inspected(media))));
    entries.settle_readiness_for_test();
    id
}

#[test]
fn inspection_settlement_preserves_order_and_ignores_retired_results() {
    let directory = tempfile::tempdir().unwrap();
    let first = source(directory.path(), "first.mp4");
    let second = source(directory.path(), "second.mp4");
    let mut queue = QueueWorkflow::default();
    let first_id = import(&mut queue.entries, &first, 1);
    let second_id = import(&mut queue.entries, &second, 2);
    assert_eq!(
        readiness(&queue, first_id),
        Some(EntryReadiness::Inspecting)
    );
    assert!(queue.entries.settle(second_id, Ok(inspected(&second))));
    assert!(queue.entries.remove_pending(first_id));
    let replacement = import(&mut queue.entries, &first, 3);
    assert_ne!(first_id, replacement);
    assert!(!queue.entries.settle(first_id, Ok(inspected(&first))));
    assert!(
        !queue
            .entries
            .settle(second_id, Err("late failure".to_owned()))
    );
    assert_eq!(
        queue.entries.pending_ids().collect::<Vec<_>>(),
        vec![second_id, replacement]
    );
    assert_eq!(queue.entries.path(second_id), Some(second.path.as_path()));
    assert_eq!(
        queue.entries.editor(second_id).unwrap().remux.container(),
        MediaContainer::Mp4
    );
    queue.entries.settle_readiness_for_test();
    assert_eq!(readiness(&queue, second_id), Some(EntryReadiness::Ready));
    assert!(queue.scheduler.jobs().is_empty());
}

#[test]
fn changed_destination_evidence_is_checking_until_authoritative_admission() {
    let directory = tempfile::tempdir().unwrap();
    let media = source(directory.path(), "source.mp4");
    let mut queue = QueueWorkflow::default();
    let id = ready(&mut queue.entries, &media, 1);

    queue
        .entries
        .editor_mut(id)
        .unwrap()
        .remux
        .set_custom_output_path(directory.path().join("missing").join("output.mp4"));

    assert_eq!(readiness(&queue, id), Some(EntryReadiness::Checking));
    assert!(queue.pending_start_blocker(CHECKING).is_some());
    assert!(queue.admit_pending(CHECKING).is_err());
    assert!(queue.scheduler.jobs().is_empty());
}

#[test]
fn equivalent_pending_imports_reuse_the_entry_but_admitted_history_does_not() {
    let directory = tempfile::tempdir().unwrap();
    let media = source(directory.path(), "source.mp4");
    let mut entries = QueueEntries::default();
    let first = import(&mut entries, &media, 1);
    let seed = |session_id| EntrySeed {
        session_id,
        operation: Operation::Remux,
        defaults: OperationDefaults::default(),
        output_directory: None,
    };
    let (reused, created) = entries
        .import_or_reuse(media.path.clone(), seed(2))
        .unwrap();
    assert_eq!(reused, first);
    assert!(!created);
    assert_eq!(entries.pending_count(), 1);

    assert!(entries.settle(first, Ok(inspected(&media))));
    let (provisional, created) = entries
        .import_or_reuse(media.path.clone(), seed(3))
        .unwrap();
    assert!(created);
    assert_ne!(provisional, first);
    assert!(entries.merge_inspection(
        provisional,
        first.get(),
        &SourceIdentity::read(&media.path).unwrap(),
        None,
    ));
    assert_eq!(entries.take_merges(), vec![(provisional, first)]);
    assert_eq!(entries.pending_count(), 1);

    let mut queue = QueueWorkflow {
        entries,
        ..QueueWorkflow::default()
    };
    queue.admit_pending(CHECKING).unwrap();
    let (new_entry, created) = queue
        .entries
        .import_or_reuse(media.path.clone(), seed(4))
        .unwrap();
    assert!(created);
    assert_ne!(new_entry, first);
    assert!(!queue.entries.merge_inspection(
        new_entry,
        first.get(),
        &SourceIdentity::read(&media.path).unwrap(),
        None,
    ));
    assert!(queue.entries.settle(new_entry, Ok(inspected(&media))));
    assert_eq!(queue.entries.pending_count(), 1);
}

#[test]
fn out_of_order_alias_settlement_keeps_the_first_queue_position_and_retained_draft() {
    let directory = tempfile::tempdir().unwrap();
    let media = source(directory.path(), "same.mp4");
    let other = source(directory.path(), "other.mp4");
    let mut entries = QueueEntries::default();
    let first = import(&mut entries, &media, 1);
    let middle = import(&mut entries, &other, 2);
    let later = import(&mut entries, &media, 3);
    assert!(entries.settle(later, Ok(inspected(&media))));
    let output = directory.path().join("custom.mp4");
    entries
        .editor_mut(later)
        .unwrap()
        .remux
        .set_custom_output_path(output.clone());
    assert!(entries.merge_inspection(
        first,
        later.get(),
        &SourceIdentity::read(&media.path).unwrap(),
        None,
    ));
    assert_eq!(
        entries.pending_ids().collect::<Vec<_>>(),
        vec![later, middle]
    );
    assert_eq!(entries.editor(later).unwrap().session_id, 3);
    assert_eq!(entries.editor(later).unwrap().remux.output_path(), output);
    assert_eq!(entries.take_merges(), vec![(first, later)]);
}

#[test]
fn readiness_projects_lexical_destination_aliases_without_resolving_the_filesystem() {
    let directory = tempfile::tempdir().unwrap();
    let first = source(directory.path(), "first.mp4");
    let second = source(directory.path(), "second.mp4");
    let mut queue = QueueWorkflow::default();
    let a = ready(&mut queue.entries, &first, 1);
    let b = ready(&mut queue.entries, &second, 2);
    let shared = directory.path().join("shared.mp4");
    queue
        .entries
        .editor_mut(a)
        .unwrap()
        .remux
        .set_custom_output_path(shared.clone());
    queue
        .entries
        .editor_mut(b)
        .unwrap()
        .remux
        .set_custom_output_path(directory.path().join(".").join("shared.mp4"));

    assert!(matches!(
        readiness(&queue, b),
        Some(EntryReadiness::NotReady(_))
    ));
    assert!(queue.admit_pending(CHECKING).is_err());
    assert!(queue.scheduler.jobs().is_empty());
}

#[test]
fn changed_or_failed_inspection_retains_unready_entry() {
    let directory = tempfile::tempdir().unwrap();
    let media = source(directory.path(), "source.mp4");
    let mut queue = QueueWorkflow::default();
    let changed = import(&mut queue.entries, &media, 1);
    assert!(queue.entries.settle(
        changed,
        Err("The source changed during media inspection.".into())
    ));
    let failed = import(&mut queue.entries, &media, 2);
    assert!(queue.entries.settle(failed, Err("probe failed".to_owned())));
    assert!(
        matches!(readiness(&queue, changed), Some(EntryReadiness::NotReady(reason)) if reason.contains("changed"))
    );
    assert_eq!(
        readiness(&queue, failed),
        Some(EntryReadiness::NotReady("probe failed".to_owned()))
    );
    assert!(queue.entries.editor(changed).is_none());
    assert!(queue.admit_pending(CHECKING).is_err());
    assert!(queue.scheduler.jobs().is_empty());
}

#[test]
fn admission_is_atomic_and_preserves_drafts_order_and_job_mapping() {
    let directory = tempfile::tempdir().unwrap();
    let first = source(directory.path(), "first.mp4");
    let second = source(directory.path(), "second.mp4");
    let mut queue = QueueWorkflow::default();
    let a = ready(&mut queue.entries, &first, 1);
    let b = import(&mut queue.entries, &second, 2);
    assert_eq!(
        queue.admit_pending(CHECKING),
        Err(EntryAdmissionError::Entry(b, EntryReadiness::Inspecting))
    );
    assert!(queue.entries.settle(b, Ok(inspected(&second))));
    queue.entries.editor_mut(b).unwrap().active_operation = Operation::AudioExtract;
    assert!(
        matches!(queue.admit_pending(CHECKING), Err(EntryAdmissionError::Entry(id, EntryReadiness::NotReady(_))) if id == b)
    );
    assert_eq!(
        queue.entries.editor(b).unwrap().active_operation,
        Operation::AudioExtract
    );
    assert!(queue.scheduler.jobs().is_empty());
    queue.entries.editor_mut(b).unwrap().active_operation = Operation::Remux;
    assert!(queue.entries.move_pending(b, true));
    assert!(queue.admit_pending(None).is_err());
    let admitted = queue.admit_pending(CHECKING).unwrap();
    assert_eq!(admitted, vec![(b, JobId::new(1)), (a, JobId::new(2))]);
    assert_eq!(queue.scheduler.run_state(), QueueRunState::Stopped);
    assert_eq!(
        queue
            .scheduler
            .waiting_jobs()
            .map(|job| job.media().path.clone())
            .collect::<Vec<_>>(),
        vec![second.path, first.path]
    );
    for (entry, job) in admitted {
        assert_eq!(queue.entries.entry_for_job(job), Some(entry));
        assert_eq!(
            readiness(&queue, entry),
            Some(EntryReadiness::Admitted(job))
        );
        assert!(queue.entries.editor_mut(entry).is_none());
        assert!(!queue.entries.remove_pending(entry));
    }
    assert!(queue.admit_pending(CHECKING).unwrap().is_empty());
    assert_eq!(queue.scheduler.jobs().len(), 2);
    assert_eq!(queue.entries.pending_ids().count(), 0);
}

#[test]
fn destination_conflicts_and_stale_waiting_sources_block_the_entire_set() {
    let directory = tempfile::tempdir().unwrap();
    let first = source(directory.path(), "first.mp4");
    let second = source(directory.path(), "second.mp4");
    let mut queue = QueueWorkflow::default();
    let a = ready(&mut queue.entries, &first, 1);
    let b = ready(&mut queue.entries, &second, 2);
    let output = directory.path().join("shared.mp4");
    for id in [a, b] {
        queue
            .entries
            .editor_mut(id)
            .unwrap()
            .remux
            .set_custom_output_path(output.clone());
    }
    assert!(matches!(
        readiness(&queue, b),
        Some(EntryReadiness::NotReady(_))
    ));
    assert!(matches!(
        queue.admit_pending(CHECKING),
        Err(EntryAdmissionError::Batch { entry: Some(id), error })
            if id == b && matches!(*error, BatchEnqueueError::DuplicateDestination { index: 1 })
    ));
    assert!(queue.scheduler.jobs().is_empty());
    queue
        .entries
        .editor_mut(b)
        .unwrap()
        .remux
        .set_custom_output_path(directory.path().join("missing/other.mp4"));
    assert_eq!(readiness(&queue, b), Some(EntryReadiness::Checking));
    assert!(queue.admit_pending(CHECKING).is_err());
    let legacy = source(directory.path(), "legacy.mp4");
    let legacy_id = queue
        .enqueue(
            &SourceIdentity::read(&legacy.path).unwrap(),
            &legacy,
            QueuedOperation::Remux(RemuxRequest {
                input: legacy.path.clone(),
                output: directory.path().join("legacy.mkv"),
                container: MediaContainer::Matroska,
            }),
        )
        .unwrap();
    assert_eq!(legacy_id.get(), 1);
    fs::write(&legacy.path, b"changed source length").unwrap();
    queue
        .entries
        .editor_mut(b)
        .unwrap()
        .remux
        .set_custom_output_path(directory.path().join("other.mp4"));
    assert!(
        matches!(queue.admit_pending(CHECKING), Err(EntryAdmissionError::Waiting(id, _)) if id == legacy_id)
    );
    assert_eq!(queue.scheduler.jobs().len(), 1);
    assert!(queue.scheduler.remove_waiting(legacy_id));
    assert_eq!(
        queue.admit_pending(CHECKING).unwrap(),
        vec![(a, JobId::new(2)), (b, JobId::new(3))]
    );
}

#[test]
fn scheduler_history_keeps_the_entry_id_and_read_only_source_editor() {
    let directory = tempfile::tempdir().unwrap();
    let media = source(directory.path(), "source.mkv");
    let mut queue = QueueWorkflow::default();
    let entry = ready(&mut queue.entries, &media, 1);
    let job = queue.admit_pending(CHECKING).unwrap()[0].1;
    assert!(queue.cancel());
    assert_eq!(queue.entries.entry_for_job(job), Some(entry));
    assert!(queue.scheduler.jobs()[0].state().is_terminal());
    assert!(queue.entries.editor(entry).is_some());
    assert!(queue.entries.editor_mut(entry).is_none());
    assert_eq!(queue.entries.pending_ids().count(), 0);
    assert_eq!(queue.scheduler.clear_finished(), 1);
    queue.entries.reconcile_scheduler(&queue.scheduler);
    assert!(queue.entries.entry_for_job(job).is_none());
    let new_entry = ready(&mut queue.entries, &media, 2);
    assert_ne!(entry, new_entry);
    assert_eq!(
        queue.admit_pending(CHECKING).unwrap(),
        vec![(new_entry, JobId::new(2))]
    );
    assert!(media.path.exists());
}

#[test]
fn encoder_readiness_does_not_admit_auto_before_discovery_or_reset_the_draft() {
    use ::media::{media::model::VideoStream, upscale::model::VideoEncoderSelection};

    let directory = tempfile::tempdir().unwrap();
    let output_directory = directory.path().join("exports");
    fs::create_dir(&output_directory).unwrap();
    let mut media = source(directory.path(), "video.mp4");
    media.video_streams.push(VideoStream {
        stream_index: 0,
        codec: Some("h264".to_owned()),
        width: Some(320),
        height: Some(180),
        frame_rate: None,
        format: Default::default(),
    });
    let mut queue = QueueWorkflow::default();
    let id = queue
        .entries
        .import(
            media.path.clone(),
            EntrySeed {
                session_id: 1,
                operation: Operation::VideoUpscale,
                defaults: OperationDefaults::default(),
                output_directory: Some(output_directory.clone()),
            },
        )
        .unwrap();
    assert!(queue.entries.settle(id, Ok(inspected(&media))));
    assert!(matches!(
        readiness(&queue, id),
        Some(EntryReadiness::Checking)
    ));
    assert!(queue.admit_pending(CHECKING).is_err());
    assert_eq!(
        queue
            .entries
            .editor(id)
            .unwrap()
            .upscale
            .encoder_selection(),
        VideoEncoderSelection::Auto
    );
    queue
        .entries
        .editor_mut(id)
        .unwrap()
        .upscale
        .set_encoder_selection(VideoEncoderSelection::Cpu);
    queue.entries.settle_readiness_for_test();
    assert_eq!(readiness(&queue, id), Some(EntryReadiness::Ready));
    assert_eq!(
        queue.admit_pending(CHECKING).unwrap(),
        vec![(id, JobId::new(1))]
    );
    let job = &queue.scheduler.jobs()[0];
    assert_eq!(
        job.operation().output().parent(),
        Some(output_directory.as_path())
    );
    assert!(
        matches!(job.operation(), QueuedOperation::Upscale(request) if request.encoder_settings.selection() == VideoEncoderSelection::Cpu)
    );
}

#[test]
fn cancelled_inspection_and_drafts_are_history_not_admission_candidates() {
    let directory = tempfile::tempdir().unwrap();
    let first = source(directory.path(), "first.mp4");
    let second = source(directory.path(), "second.mp4");
    let mut queue = QueueWorkflow::default();
    let inspecting = import(&mut queue.entries, &first, 1);
    let draft = ready(&mut queue.entries, &second, 2);
    let cancellation = queue.cancellation_targets();
    let late = ready(&mut queue.entries, &source(directory.path(), "late.mp4"), 3);
    // Capturing a confirmation alone has no effect. Dismissing discards only the snapshot.
    assert_eq!(queue.pending_entry_count(), 3);
    assert!(queue.confirm_destructive(cancellation));
    assert!(!queue.entries.settle(inspecting, Ok(inspected(&first))));
    assert!(queue.entries.editor_mut(draft).is_none());
    assert_eq!(
        queue.entries.cancelled_ids().collect::<Vec<_>>(),
        [inspecting, draft]
    );
    assert_eq!(queue.entries.pending_ids().collect::<Vec<_>>(), [late]);
    assert_eq!(queue.pending_entry_rows(CHECKING).len(), 1);
    let clear = queue.finished_targets();
    assert!(queue.entries.cancel_pending(late));
    assert!(queue.confirm_destructive(clear));
    assert_eq!(queue.entries.cancelled_ids().collect::<Vec<_>>(), [late]);
    assert!(queue.admit_pending(CHECKING).unwrap().is_empty());
    assert!(first.path.exists() && second.path.exists());
}

#[test]
fn candidate_lookup_tracks_out_of_order_aliases_and_retires_removed_drafts() {
    let temp = tempfile::tempdir().unwrap();
    let media = source(temp.path(), "source.mkv");
    let other = source(temp.path(), "other.mkv");
    let identity = inspected(&media).source_identity;
    let probe = inspected(&other).source_identity;
    let mut entries = QueueEntries::default();
    let first = import(&mut entries, &media, 1);
    let second = import(&mut entries, &media, 2);
    let concurrent = entries.reusable_candidates();
    for id in [second, first] {
        assert!(entries.settle_with_output(id, Ok(inspected(&media)), None, Some(probe.clone())));
    }
    let aliases = concurrent(&identity);
    assert_eq!(
        aliases.iter().map(|a| a.entry).collect::<Vec<_>>(),
        [first.get(), second.get()]
    );
    assert!(entries.reusable_candidates()(&probe).is_empty());
    assert!(entries.has_new_reuse_candidate(&identity, &[first.get()], Some(&probe)));
    assert!(entries.remove_pending(second));
    assert!(!entries.has_new_reuse_candidate(&identity, &[first.get()], Some(&probe)));
    assert_eq!(entries.reusable_candidates()(&identity).len(), 1);
}

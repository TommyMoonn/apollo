use super::*;
use crate::{
    app::discovery::{MediaToolsDiscovery, MediaToolsState},
    media::{model::StreamKind, probe::parse_ffprobe_json, tools::MediaTools},
};
use std::{
    fs,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

static NEXT_DIRECTORY: AtomicUsize = AtomicUsize::new(0);
fn temp_file(label: &str) -> (PathBuf, PathBuf) {
    let directory = loop {
        let directory = std::env::temp_dir().join(format!(
            "apollo-batch-{label}-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&directory) {
            Ok(()) => break directory,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("could not create fixture: {error}"),
        }
    };
    let path = directory.join("recording.mkv");
    fs::write(&path, b"media").unwrap();
    (directory, path)
}
fn media(path: &Path) -> MediaFile {
    parse_ffprobe_json(
        path,
        include_bytes!("../../../tests/fixtures/ffprobe/one_audio.json"),
    )
    .unwrap()
}
fn ready_batch_source(media: MediaFile) -> BatchSourceState {
    BatchSourceState::Ready {
        source_identity: SourceIdentity::read(&media.path).unwrap(),
        media,
    }
}
fn app() -> Application {
    Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "missing-ffmpeg",
            "missing-ffprobe",
        ))),
        ..Application::default()
    }
}
fn assert_no_batch_execution(app: &Application) {
    assert!(app.queue.scheduler().jobs().is_empty());
    assert!(!app.queue.scheduler().is_running());
}
#[test]
fn audio_extract_batch_requires_explicit_selection_for_multi_track_sources() {
    let (first_directory, first_path) = temp_file("batch-audio-first");
    let (second_directory, second_path) = temp_file("batch-audio-second");
    let first_media = media(&first_path);
    let second_media = parse_ffprobe_json(
        &second_path,
        include_bytes!("../../../tests/fixtures/ffprobe/multiple_audio.json"),
    )
    .unwrap();
    let mut batch = BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::AudioExtract,
        defaults: Some(BatchDefaults::AudioExtract {
            format: AudioExtractFormat::Original,
            track_policy: BatchTrackPolicy::ReviewMultiple,
        }),
        items: vec![
            BatchItem {
                id: BatchItemId(0),
                path: first_path,
                included: true,
                source: ready_batch_source(first_media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            },
            BatchItem {
                id: BatchItemId(1),
                path: second_path,
                included: true,
                source: ready_batch_source(second_media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            },
        ],
        error: None,
        append_error: None,
    };

    refresh_batch_items(&mut batch, None);

    assert_eq!(batch.items[0].readiness, BatchReadiness::Ready);
    assert_eq!(batch.items[1].readiness, BatchReadiness::NeedsAttention);
    assert_eq!(
        batch.items[1].reason.as_deref(),
        Some("Select one audio track.")
    );
    assert!(batch.items[0].operation.is_some());
    assert!(batch.items[1].operation.is_none());
    fs::remove_dir_all(first_directory).unwrap();
    fs::remove_dir_all(second_directory).unwrap();
}

#[test]
fn excluded_video_only_first_source_does_not_block_audio_extract_defaults() {
    let (first_directory, first_path) = temp_file("batch-video-only-first");
    let (second_directory, second_path) = temp_file("batch-audio-valid-second");
    let mut first_media = media(&first_path);
    first_media
        .streams
        .retain(|stream| stream.kind != StreamKind::Audio);
    first_media.audio_streams.clear();
    let second_media = media(&second_path);
    let mut app = app();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::AudioExtract,
        defaults: Some(BatchDefaults::AudioExtract {
            format: AudioExtractFormat::Original,
            track_policy: BatchTrackPolicy::ReviewMultiple,
        }),
        items: vec![
            BatchItem {
                id: BatchItemId(0),
                path: first_path,
                included: false,
                source: ready_batch_source(first_media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            },
            BatchItem {
                id: BatchItemId(1),
                path: second_path.clone(),
                included: true,
                source: ready_batch_source(second_media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            },
        ],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    refresh_batch_items(app.batch_setup.as_mut().unwrap(), None);

    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    app.batch_edit
        .as_mut()
        .unwrap()
        .audio_extract
        .set_format(AudioExtractFormat::Flac);
    assert!(app.save_batch_edit());

    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(batch.items[0].readiness, BatchReadiness::Incompatible);
    assert_eq!(batch.items[0].reason.as_deref(), Some("No audio tracks."));
    assert_eq!(batch.items[1].readiness, BatchReadiness::Ready);
    assert!(matches!(
        batch.items[1].operation.as_ref(),
        Some(QueuedOperation::AudioExtract(request))
            if request.input == second_path && request.format == AudioExtractFormat::Flac
    ));
    assert_no_batch_execution(&app);
    fs::remove_dir_all(first_directory).unwrap();
    fs::remove_dir_all(second_directory).unwrap();
}

#[test]
fn operation_switch_protects_only_custom_shared_settings() {
    let (directory, path) = temp_file("operation-switch");
    let mut app = app();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::AudioMix,
        defaults: None,
        items: vec![BatchItem {
            id: BatchItemId(0),
            path: path.clone(),
            included: true,
            source: BatchSourceState::Inspecting,
            operation: None,
            readiness: BatchReadiness::Inspecting,
            reason: None,
            overridden: false,
        }],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    // Applying the unmodified shared editor before inspection is not an edit.
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    app.batch_setup.as_mut().unwrap().items[0].source = ready_batch_source(media(&path));
    for operation in Operation::ALL {
        app.select_batch_operation(operation);
        let batch = app.batch_setup.as_ref().unwrap();
        assert!(batch.defaults.is_some(), "{operation:?}");
        assert!(!batch.has_custom_settings(), "{operation:?}");
        assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
        assert!(app.save_batch_edit());
        assert!(
            !app.batch_setup.as_ref().unwrap().has_custom_settings(),
            "{operation:?}"
        );
    }

    app.select_batch_operation(Operation::Remux);
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_container(MediaContainer::Mp4);
    assert!(app.finish_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());

    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_container(MediaContainer::Mp4);
    assert!(app.save_batch_edit());
    assert!(app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_container(MediaContainer::Matroska);
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());

    assert_no_batch_execution(&app);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn batch_override_cancel_is_non_mutating_and_save_updates_only_the_item() {
    let (directory, path) = temp_file("batch-override");
    let source = media(&path);
    let mut app = app();
    let selection = crate::remux::draft::RemuxDraft::new(&source);
    let original = QueuedOperation::Remux(selection.request(&source));
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::Remux,
        defaults: Some(BatchDefaults::Remux {
            container: MediaContainer::Matroska,
        }),
        items: vec![BatchItem {
            id: BatchItemId(0),
            path: path.clone(),
            included: true,
            source: ready_batch_source(source),
            operation: Some(original.clone()),
            readiness: BatchReadiness::Ready,
            reason: None,
            overridden: false,
        }],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(0))));
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());

    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(0))));
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_custom_output_path(directory.join("cancelled.mkv"));
    assert!(app.finish_batch_edit());
    assert_eq!(
        app.batch_setup.as_ref().unwrap().items[0].operation,
        Some(original.clone())
    );

    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(0))));
    let saved_output = directory.join("saved.mkv");
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_custom_output_path(saved_output.clone());
    assert!(app.save_batch_edit());
    assert_eq!(
        app.batch_setup.as_ref().unwrap().items[0]
            .operation
            .as_ref()
            .map(QueuedOperation::output),
        Some(saved_output.as_path())
    );
    assert!(app.batch_setup.as_ref().unwrap().has_custom_settings());
    let saved_operation = app.batch_setup.as_ref().unwrap().items[0].operation.clone();
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_container(MediaContainer::Mp4);
    assert!(app.save_batch_edit());
    let item = &app.batch_setup.as_ref().unwrap().items[0];
    assert!(item.overridden);
    assert_eq!(item.operation, saved_operation);
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_container(MediaContainer::Matroska);
    assert!(app.save_batch_edit());
    assert!(app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(0))));
    assert!(app.reset_batch_override());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert_no_batch_execution(&app);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn frame_capture_defaults_apply_before_per_source_timestamp_validation() {
    let (first_directory, first_path) = temp_file("batch-short-video-first");
    let (second_directory, second_path) = temp_file("batch-long-video-second");
    let mut first_media = media(&first_path);
    first_media.duration = Some(Duration::from_secs(5));
    let mut second_media = media(&second_path);
    second_media.duration = Some(Duration::from_secs(20));
    let mut app = app();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::FrameCapture,
        defaults: Some(BatchDefaults::FrameCapture {
            timestamp: FrameTimestamp::ZERO,
            format: FrameCaptureFormat::Png,
        }),
        items: vec![
            BatchItem {
                id: BatchItemId(0),
                path: first_path,
                included: true,
                source: ready_batch_source(first_media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            },
            BatchItem {
                id: BatchItemId(1),
                path: second_path,
                included: true,
                source: ready_batch_source(second_media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            },
        ],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();

    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let edit = app.batch_edit.as_mut().unwrap();
    let representative = edit.media.clone();
    edit.frame_capture
        .set_timestamp_text(&representative, "00:00:10.000".to_owned());
    edit.frame_capture.set_format(FrameCaptureFormat::Jpeg);
    assert!(app.save_batch_edit());

    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(batch.items[0].readiness, BatchReadiness::NeedsAttention);
    assert!(
        batch.items[0]
            .reason
            .as_deref()
            .unwrap()
            .contains("source duration")
    );
    assert_eq!(batch.items[1].readiness, BatchReadiness::Ready);
    assert!(matches!(
        batch.items[1].operation.as_ref(),
        Some(QueuedOperation::FrameCapture(request))
            if request.position.to_string() == "00:00:10.000"
                && request.format == FrameCaptureFormat::Jpeg
    ));
    assert_no_batch_execution(&app);
    fs::remove_dir_all(first_directory).unwrap();
    fs::remove_dir_all(second_directory).unwrap();
}

const TIMEOUT: Duration = Duration::from_secs(10);

fn inspected(path: &Path) -> Result<crate::media::batch::BatchInspectedMedia, String> {
    Ok(crate::media::batch::BatchInspectedMedia {
        source_identity: SourceIdentity::read(path).map_err(|error| error.to_string())?,
        media: media(path),
    })
}

fn settle_inspections(app: &mut Application, wakes: &mpsc::Receiver<()>) {
    let deadline = Instant::now() + TIMEOUT;
    while app.batch_inspecting() {
        app.poll_background(|| panic!("batch inspection must not start a stopped queue"));
        if app.batch_inspecting() {
            wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    }
}

#[test]
fn queue_round_trip_preserves_batch_inspection_and_return_origin() {
    let (first_dir, first) = temp_file("queue-batch-first");
    let (second_dir, second) = temp_file("queue-batch-second");
    let mut app = app();
    app.enter_workspace(Operation::Remux);
    app.settings.interface.default_operation = crate::settings::DefaultOperation::LastUsed;
    app.settings.remember_operation(Operation::AudioExtract);
    let (wake_tx, wake_rx) = mpsc::channel();
    assert!(
        app.start_batch_paths_with(vec![first.clone(), second.clone()], |paths| {
            BatchInspectionOwner::spawn_with(
                paths,
                move || {
                    let _ = wake_tx.send(());
                },
                inspected,
            )
        })
    );
    assert_eq!(
        app.batch_setup.as_ref().unwrap().operation,
        Operation::AudioExtract
    );
    let before_settings = app.batch_setup.clone();
    assert!(app.enter_settings());
    assert!(app.batch_inspecting());
    app.settings.interface.default_operation = crate::settings::DefaultOperation::VideoUpscale;
    assert_eq!(app.batch_setup, before_settings);
    app.return_from_settings();
    assert_eq!(app.navigation(), crate::app::NavigationState::BatchSetup);
    assert_eq!(app.batch_setup, before_settings);
    app.enter_queue();
    assert_eq!(
        app.queue_origin(),
        Some(crate::app::ShellOrigin::BatchSetup)
    );
    assert!(app.batch_inspecting());
    assert!(app.batch_setup.is_some());
    assert!(!app.start_batch_paths_with(vec![first, second], |_| panic!(
        "must retain the existing batch"
    )));
    assert!(app.enter_settings());
    assert!(app.batch_inspecting());
    assert!(app.batch_setup.is_some());
    settle_inspections(&mut app, &wake_rx);
    let retained = app.batch_setup.clone().unwrap();
    assert!(
        retained
            .items
            .iter()
            .all(|item| matches!(item.source, BatchSourceState::Ready { .. }))
    );
    app.return_from_settings();
    assert_eq!(
        app.queue_origin(),
        Some(crate::app::ShellOrigin::BatchSetup)
    );
    assert_eq!(app.batch_setup.as_ref(), Some(&retained));
    app.return_from_queue();
    assert_eq!(app.navigation(), crate::app::NavigationState::BatchSetup);
    assert_eq!(app.batch_setup.as_ref(), Some(&retained));
    app.select_batch_operation(Operation::FrameCapture);
    assert_eq!(app.settings.last_operation(), Operation::FrameCapture);
    assert!(app.finish_batch_setup());
    assert_eq!(app.active_operation(), Some(Operation::Remux));
    assert!(app.batch_setup.is_none());
    fs::remove_dir_all(first_dir).unwrap();
    fs::remove_dir_all(second_dir).unwrap();
}

#[test]
fn inspection_append_and_atomic_enqueue_preserve_item_identity() {
    let (first_dir, first) = temp_file("inspection-first");
    let (failed_dir, failed) = temp_file("inspection-failed");
    let (last_dir, last) = temp_file("inspection-append");
    let mut app = app();
    app.enter_workspace(Operation::Remux);
    let (wake_tx, wake_rx) = mpsc::channel();
    let first_identity = SourceIdentity::read(&first).unwrap();
    let failed_path = failed.clone();
    let (permit_tx, permit_rx) = mpsc::channel();
    let permit_rx = std::sync::Mutex::new(permit_rx);
    assert!(
        app.start_batch_paths_with(vec![first.clone(), failed.clone()], |paths| {
            let wake = wake_tx.clone();
            BatchInspectionOwner::spawn_with(
                paths,
                move || {
                    let _ = wake.send(());
                },
                move |path| {
                    if path == failed_path {
                        return Err("invalid media fixture".to_owned());
                    }
                    permit_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(TIMEOUT)
                        .map_err(|error| error.to_string())?;
                    inspected(path)
                },
            )
        })
    );
    // Reordering the view's backing rows must not redirect a worker result or item action.
    app.batch_setup.as_mut().unwrap().items.swap(0, 1);
    wake_rx.recv_timeout(TIMEOUT).unwrap();
    app.poll_batch_inspection();
    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(
        app.batch_availability(),
        Some(BatchAvailability {
            can_configure: true,
            can_add_files: false,
            can_enqueue: false
        })
    );
    assert_eq!(batch.items[0].id, BatchItemId(1));
    assert!(matches!(batch.items[0].source, BatchSourceState::Failed));
    assert!(!batch.items[0].included);
    assert!(matches!(
        batch.items[1].source,
        BatchSourceState::Inspecting
    ));
    assert!(!app.enqueue_batch());
    assert_no_batch_execution(&app);
    permit_tx.send(()).unwrap();
    settle_inspections(&mut app, &wake_rx);
    assert!(matches!(&app.batch_setup.as_ref().unwrap().items[1].source,
        BatchSourceState::Ready { source_identity, media } if source_identity == &first_identity && media.path == first));
    app.select_batch_operation(Operation::Remux);
    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(0))));
    let output = first_dir.join("shared.mkv");
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_custom_output_path(output.clone());
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_repeated_sources());
    let retained = app.batch_setup.as_ref().unwrap().items[1].clone();
    let alias = first_dir.join(".").join(first.file_name().unwrap());
    assert!(
        app.append_batch_paths_with(vec![alias, last.clone(), last.clone()], |paths| {
            assert_eq!(
                paths,
                vec![
                    first_dir.join(".").join(first.file_name().unwrap()),
                    last.clone(),
                    last.clone()
                ]
            );
            let wake = wake_tx.clone();
            BatchInspectionOwner::spawn_with(
                paths,
                move || {
                    let _ = wake.send(());
                },
                inspected,
            )
        })
    );
    settle_inspections(&mut app, &wake_rx);
    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(batch.items.len(), 5);
    assert!(batch.has_repeated_sources());
    assert_eq!(batch.items[1], retained);
    assert_eq!(batch.items[2].id, BatchItemId(2));
    assert!(!app.batch_availability().unwrap().can_enqueue);
    assert_eq!(batch.items[4].readiness, BatchReadiness::NeedsAttention);
    assert!(!app.enqueue_batch());
    assert_no_batch_execution(&app);
    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(2))));
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_custom_output_path(output.clone());
    assert!(app.save_batch_edit());
    assert!(!app.batch_availability().unwrap().can_enqueue);
    assert_eq!(
        app.batch_setup.as_ref().unwrap().items[2].readiness,
        BatchReadiness::NeedsAttention
    );
    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(2))));
    let alias_output = first_dir.join("alias-output.mkv");
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_custom_output_path(alias_output.clone());
    assert!(app.save_batch_edit());
    app.toggle_batch_item(BatchItemId(4));
    assert!(app.batch_availability().unwrap().can_enqueue);
    app.toggle_batch_item(BatchItemId(4));
    assert!(!app.batch_availability().unwrap().can_enqueue);
    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(4))));
    app.batch_edit
        .as_mut()
        .unwrap()
        .remux
        .set_custom_output_path(last_dir.join("second-output.mkv"));
    assert!(app.save_batch_edit());
    assert!(app.batch_availability().unwrap().can_enqueue);
    assert!(app.enqueue_batch());
    assert!(app.batch_setup.is_none());
    assert!(!app.enqueue_batch());
    let jobs = app.queue.scheduler().jobs();
    assert_eq!(jobs.len(), 4);
    assert_eq!(
        jobs.iter().map(|job| job.id().get()).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(jobs[0].operation().input(), first);
    assert_eq!(jobs[0].operation().output(), output);
    assert_eq!(jobs[1].operation().output(), alias_output);
    assert_eq!(jobs[2].operation().input(), last);
    assert_eq!(jobs[3].operation().input(), last);
    assert_eq!(
        app.queue.scheduler().run_state(),
        crate::queue::QueueRunState::Stopped
    );
    app.return_from_queue();
    assert_eq!(app.active_operation(), Some(Operation::Remux));
    for directory in [first_dir, failed_dir, last_dir] {
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn append_worker_start_failure_preserves_rows_and_feedback_across_readiness_refresh() {
    let (first_dir, first) = temp_file("append-start-first");
    let (second_dir, second) = temp_file("append-start-second");
    let mut app = app();
    let (wake_tx, wake_rx) = mpsc::channel();
    assert!(
        app.start_batch_paths_with(vec![first.clone(), second.clone()], |paths| {
            BatchInspectionOwner::spawn_with(
                paths,
                move || {
                    let _ = wake_tx.send(());
                },
                inspected,
            )
        })
    );
    settle_inspections(&mut app, &wake_rx);
    app.toggle_batch_item(BatchItemId(0));
    let before = app.batch_setup.as_ref().unwrap().items.clone();
    assert!(
        !app.append_batch_paths_with(vec![first], |_| Err(std::io::Error::other(
            "fixture worker unavailable"
        )))
    );
    app.refresh_batch_admission();
    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(batch.items, before);
    assert!(batch.append_error.as_ref().is_some_and(|error| {
        error
            .diagnostic()
            .is_some_and(|diagnostic| diagnostic.contains("fixture worker unavailable"))
    }));
    assert!(app.batch_availability().unwrap().can_add_files);
    fs::remove_dir_all(first_dir).unwrap();
    fs::remove_dir_all(second_dir).unwrap();
}

#[test]
fn leaving_batch_retires_inspection_before_a_replacement_batch() {
    let (old_dir, old) = temp_file("retired");
    let (new_dir, new) = temp_file("replacement");
    let mut app = app();
    let (started_tx, started_rx) = mpsc::channel();
    let (permit_tx, permit_rx) = mpsc::channel();
    let permit_rx = std::sync::Mutex::new(permit_rx);
    let (finished_tx, finished_rx) = mpsc::channel();
    assert!(
        app.start_batch_paths_with(vec![old.clone(), old.clone()], |paths| {
            BatchInspectionOwner::spawn_with(
                paths,
                || {},
                move |path| {
                    started_tx.send(()).unwrap();
                    permit_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(TIMEOUT)
                        .map_err(|error| error.to_string())?;
                    let result = inspected(path);
                    let _ = finished_tx.send(());
                    result
                },
            )
        })
    );
    for _ in 0..2 {
        started_rx.recv_timeout(TIMEOUT).unwrap();
    }
    // A successful single-source replacement exits batch setup, not just its explicit Back action.
    app.enter_workspace(Operation::AudioMix);
    assert!(!app.batch_inspecting());
    assert!(app.batch_setup.is_none());
    let (wake_tx, wake_rx) = mpsc::channel();
    assert!(
        app.start_batch_paths_with(vec![new.clone(), new.clone()], |paths| {
            BatchInspectionOwner::spawn_with(
                paths,
                move || {
                    let _ = wake_tx.send(());
                },
                inspected,
            )
        })
    );
    for _ in 0..2 {
        permit_tx.send(()).unwrap();
    }
    for _ in 0..2 {
        finished_rx.recv_timeout(TIMEOUT).unwrap();
    }
    settle_inspections(&mut app, &wake_rx);
    assert!(app.batch_setup.as_ref().unwrap().items.iter().all(|item| {
        matches!(&item.source, BatchSourceState::Ready { media, .. } if media.path == new)
    }));
    assert!(app.finish_batch_setup());
    assert_eq!(app.active_operation(), Some(Operation::AudioMix));
    fs::remove_dir_all(old_dir).unwrap();
    fs::remove_dir_all(new_dir).unwrap();
}

#[test]
fn stale_batch_admission_marks_only_the_originating_item_and_retains_other_requests() {
    let (first_dir, first_path) = temp_file("admission-first");
    let (second_dir, second_path) = temp_file("admission-second");
    let mut app = app();
    let items = [
        (&first_path, BatchItemId(7)),
        (&second_path, BatchItemId(12)),
    ]
    .into_iter()
    .map(|(path, id)| BatchItem {
        id,
        path: path.clone(),
        included: true,
        source: ready_batch_source(media(path)),
        operation: None,
        readiness: BatchReadiness::Inspecting,
        reason: None,
        overridden: false,
    })
    .collect();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::Remux,
        defaults: Some(BatchDefaults::Remux {
            container: MediaContainer::Matroska,
        }),
        items,
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    refresh_batch_items(app.batch_setup.as_mut().unwrap(), None);
    let first = app.batch_setup.as_ref().unwrap().items[0].clone();
    assert_eq!(first.readiness, BatchReadiness::Ready);
    fs::write(&second_path, b"changed source after inspection").unwrap();
    assert!(!app.enqueue_batch());
    assert_no_batch_execution(&app);
    assert_eq!(app.navigation(), NavigationState::BatchSetup);
    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(batch.items[0], first);
    assert_eq!(batch.items[1].id, BatchItemId(12));
    assert_eq!(batch.items[1].readiness, BatchReadiness::NeedsAttention);
    assert!(
        batch.items[1]
            .reason
            .as_deref()
            .unwrap()
            .contains("source changed")
    );
    app.toggle_batch_item(BatchItemId(12));
    assert!(app.enqueue_batch());
    let jobs = app.queue.scheduler().jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id().get(), 1);
    assert_eq!(jobs[0].operation(), first.operation.as_ref().unwrap());
    fs::remove_dir_all(first_dir).unwrap();
    fs::remove_dir_all(second_dir).unwrap();
}

#[test]
fn enqueue_block_reason_covers_empty_checking_failed_incompatible_and_unconfigured_items() {
    let (directory, path) = temp_file("enqueue-block-reason");
    let source_media = media(&path);
    let source = ready_batch_source(source_media.clone());
    let operation = OperationEditorState::new(0, None, source_media, Operation::Remux)
        .validated_request(None)
        .unwrap();
    let ready_item = BatchItem {
        id: BatchItemId(0),
        path: path.clone(),
        included: true,
        source: source.clone(),
        operation: Some(operation),
        readiness: BatchReadiness::Ready,
        reason: None,
        overridden: false,
    };
    let batch_with = |items| BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::Remux,
        defaults: None,
        items,
        error: None,
        append_error: None,
    };

    assert_eq!(
        batch_with(Vec::new()).enqueue_block_reason(),
        Some("Include at least one file to add jobs to the queue.")
    );

    let mut checking = ready_item.clone();
    checking.source = BatchSourceState::Inspecting;
    checking.operation = None;
    checking.readiness = BatchReadiness::Inspecting;
    assert_eq!(
        batch_with(vec![checking]).enqueue_block_reason(),
        Some("Wait for included files to finish checking.")
    );

    let mut failed = ready_item.clone();
    failed.source = BatchSourceState::Failed;
    failed.operation = None;
    failed.readiness = BatchReadiness::Incompatible;
    assert_eq!(
        batch_with(vec![failed]).enqueue_block_reason(),
        Some("Skip files that could not be opened, or add a readable source.")
    );

    let mut needs_attention = ready_item.clone();
    needs_attention.readiness = BatchReadiness::NeedsAttention;
    assert_eq!(
        batch_with(vec![needs_attention]).enqueue_block_reason(),
        Some("Resolve included files that need attention, or skip them.")
    );

    let mut incompatible = ready_item.clone();
    incompatible.readiness = BatchReadiness::Incompatible;
    assert_eq!(
        batch_with(vec![incompatible]).enqueue_block_reason(),
        Some("Skip incompatible files or choose a compatible operation.")
    );

    let mut unconfigured = ready_item.clone();
    unconfigured.operation = None;
    assert_eq!(
        batch_with(vec![unconfigured]).enqueue_block_reason(),
        Some("Configure valid settings for every included file.")
    );

    assert_eq!(batch_with(vec![ready_item]).enqueue_block_reason(), None);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn batch_submission_maps_failures_after_excluded_rows_and_preserves_queue_origin() {
    let (excluded_directory, excluded_path) = temp_file("submit-excluded");
    let (valid_directory, valid_path) = temp_file("submit-valid");
    let (stale_directory, stale_path) = temp_file("submit-stale");
    let excluded_media = media(&excluded_path);
    let valid_media = media(&valid_path);
    let stale_media = media(&stale_path);
    let make_item = |id, path: PathBuf, media: MediaFile, included, output: PathBuf| {
        let identity = SourceIdentity::read(&path).unwrap();
        let mut editor = OperationEditorState::new(0, None, media.clone(), Operation::Remux);
        editor.remux.set_custom_output_path(output);
        let operation = editor.validated_request(None).unwrap();
        BatchItem {
            id: BatchItemId(id),
            path,
            included,
            source: BatchSourceState::Ready {
                source_identity: identity,
                media,
            },
            operation: Some(operation),
            readiness: BatchReadiness::Ready,
            reason: None,
            overridden: false,
        }
    };
    let mut app = app();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::Queue {
            origin: crate::app::ShellOrigin::SourceWorkspace {
                active_operation: Operation::AudioMix,
            },
        },
        operation: Operation::Remux,
        defaults: None,
        items: vec![
            make_item(
                7,
                excluded_path,
                excluded_media,
                false,
                excluded_directory.join("excluded.mkv"),
            ),
            make_item(
                12,
                valid_path.clone(),
                valid_media,
                true,
                valid_directory.join("valid-output.mkv"),
            ),
            make_item(
                15,
                stale_path.clone(),
                stale_media,
                true,
                stale_directory.join("stale-output.mkv"),
            ),
        ],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();

    fs::write(&stale_path, b"changed after inspection").unwrap();
    assert!(!app.submit_batch(true, || panic!("failed admission must not start the queue")));
    assert_no_batch_execution(&app);
    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(batch.items[0].id, BatchItemId(7));
    assert!(!batch.items[0].included);
    assert_eq!(batch.items[1].readiness, BatchReadiness::Ready);
    assert_eq!(batch.items[2].id, BatchItemId(15));
    assert_eq!(batch.items[2].readiness, BatchReadiness::NeedsAttention);
    assert!(
        batch.items[2]
            .reason
            .as_deref()
            .unwrap()
            .contains("source changed")
    );
    assert!(
        batch
            .error
            .as_deref()
            .unwrap()
            .starts_with("Batch was not queued:")
    );

    app.toggle_batch_item(BatchItemId(15));
    assert!(app.batch_availability().unwrap().can_enqueue);
    assert!(app.submit_batch(false, || panic!("append-only submission must not start")));
    assert_eq!(
        app.navigation(),
        NavigationState::Queue {
            origin: crate::app::ShellOrigin::SourceWorkspace {
                active_operation: Operation::AudioMix,
            },
        }
    );
    assert!(app.batch_setup.is_none());
    let jobs = app.queue.scheduler().jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id().get(), 1);
    assert_eq!(jobs[0].operation().input(), valid_path);
    assert_eq!(
        jobs[0].operation().output(),
        valid_directory.join("valid-output.mkv")
    );
    assert_eq!(
        app.queue.scheduler().run_state(),
        crate::queue::QueueRunState::Stopped
    );

    for directory in [excluded_directory, valid_directory, stale_directory] {
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn batch_readiness_recovers_after_pending_destination_is_removed_in_queue() {
    let (directory, path) = temp_file("reservation-release");
    let source = media(&path);
    let mut app = app();
    let identity = SourceIdentity::read(&path).unwrap();
    let editor = OperationEditorState::new(0, None, source.clone(), Operation::Remux);
    let request = editor.validated_request(None).unwrap();
    let pending = app
        .queue
        .enqueue(&identity, &source, request.clone())
        .unwrap();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::Remux,
        defaults: batch_defaults_from_editor(&editor),
        items: vec![BatchItem {
            id: BatchItemId(6),
            path: path.clone(),
            included: true,
            source: ready_batch_source(source),
            operation: Some(request.clone()),
            readiness: BatchReadiness::Ready,
            reason: None,
            overridden: false,
        }],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    assert!(!app.batch_availability().unwrap().can_enqueue);
    assert!(
        app.batch_setup.as_ref().unwrap().items[0]
            .reason
            .as_ref()
            .unwrap()
            .contains("reserved")
    );
    assert!(app.enter_queue());
    assert!(matches!(
        app.queue_action(crate::app::QueueAction::Remove(pending), Default::default),
        crate::app::queue::QueueEffect::Handled(true)
    ));
    app.return_from_queue();
    assert!(app.batch_availability().unwrap().can_enqueue);
    assert!(app.batch_setup.as_ref().unwrap().items[0].reason.is_none());
    assert!(app.enqueue_batch());
    assert_eq!(app.queue.scheduler().jobs()[0].id().get(), 2);
    assert_eq!(app.queue.scheduler().jobs()[0].operation(), &request);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn shared_defaults_can_be_configured_before_inspection_and_cancel_preserves_batch() {
    let mut app = app();
    let (_dir, path) = temp_file("pending-defaults");
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::FrameCapture,
        defaults: None,
        items: vec![BatchItem {
            id: BatchItemId(0),
            path: path.clone(),
            included: true,
            source: BatchSourceState::Inspecting,
            operation: None,
            readiness: BatchReadiness::Inspecting,
            reason: None,
            overridden: false,
        }],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    let original = app.batch_setup.clone();
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.shared_defaults_editor().unwrap().session_id;
    assert!(app.frame_context().is_none());
    assert!(
        app.shared_defaults_editor()
            .unwrap()
            .frame_capture
            .source_identity
            .is_none()
    );
    let edit = app.shared_defaults_editor_mut(session).unwrap();
    edit.frame_capture
        .selection
        .set_timestamp_text(&edit.media, "-00:00:01.000".into());
    assert!(!app.save_batch_edit());
    assert_eq!(app.batch_setup, original);
    assert!(app.finish_batch_edit());
    assert_eq!(app.batch_setup, original);
    assert!(app.shared_defaults_editor_mut(session).is_none());

    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let next = app.shared_defaults_editor().unwrap().session_id;
    assert_ne!(next, session);
    assert!(app.frame_draft_mut(session).is_none());
    let edit = app.shared_defaults_editor_mut(next).unwrap();
    edit.frame_capture
        .selection
        .set_timestamp_text(&edit.media, "00:00:02.000".into());
    app.frame_draft_mut(next)
        .unwrap()
        .set_format(FrameCaptureFormat::Jpeg);
    assert!(app.save_batch_edit());
    let batch = app.batch_setup.as_mut().unwrap();
    assert_eq!(batch.items[0].readiness, BatchReadiness::Inspecting);
    batch.items[0].source = ready_batch_source(media(&path));
    refresh_batch_items(batch, None);
    assert!(
        matches!(batch.items[0].operation.as_ref(), Some(QueuedOperation::FrameCapture(request)) if request.position.display_timestamp() == FrameTimestamp::from_milliseconds(2000) && request.format == FrameCaptureFormat::Jpeg)
    );
    assert_no_batch_execution(&app);
    fs::remove_dir_all(_dir).unwrap();
}

#[test]
fn shared_upscale_defaults_use_explicit_bounds_and_revalidate_each_source() {
    use crate::upscale::model::{CpuQuality, EncoderQuality, VideoEncoderSelection};
    let (first_dir, first_path) = temp_file("shared-upscale-large");
    let (second_dir, second_path) = temp_file("shared-upscale-small");
    let mut large = media(&first_path);
    large.video_streams[0].width = Some(3840);
    large.video_streams[0].height = Some(2160);
    let small = media(&second_path);
    let mut app = app();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::VideoUpscale,
        defaults: None,
        items: [large, small]
            .into_iter()
            .enumerate()
            .map(|(index, media)| BatchItem {
                id: BatchItemId(index),
                path: media.path.clone(),
                included: true,
                source: ready_batch_source(media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            })
            .collect(),
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.upscale_context().unwrap().0;
    assert!(app.select_upscale_target(
        session,
        UpscaleTarget::Custom {
            max_width: 0,
            max_height: 0
        }
    ));
    assert!(app.set_upscale_boundary(session, 2559, 1440));
    assert!(!app.save_batch_edit());
    assert!(app.set_upscale_boundary(session, 2560, 1440));
    assert!(app.select_upscale_codec(session, VideoCodec::H265));
    assert!(app.select_upscale_encoder(session, VideoEncoderSelection::Cpu));
    let quality = CpuQuality::new(23).unwrap();
    assert!(app.set_upscale_quality(session, VideoCodec::H265, EncoderQuality::Cpu(quality)));
    assert!(app.save_batch_edit());
    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(batch.items[0].readiness, BatchReadiness::NeedsAttention);
    assert!(
        batch.items[0]
            .reason
            .as_deref()
            .unwrap()
            .contains("not larger")
    );
    assert!(
        matches!(batch.items[1].operation.as_ref(), Some(QueuedOperation::Upscale(request)) if request.target == UpscaleTarget::Custom {max_width: 2560, max_height: 1440} && request.codec == VideoCodec::H265 && request.encoder_settings.cpu_quality(VideoCodec::H265) == quality)
    );
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.upscale_context().unwrap().0;
    assert!(app.select_upscale_encoder(session, VideoEncoderSelection::NvidiaNvenc));
    assert!(app.save_batch_edit());
    let batch = app.batch_setup.as_ref().unwrap();
    assert_eq!(batch.items[1].readiness, BatchReadiness::NeedsAttention);
    assert!(batch.items[1].reason.as_deref().unwrap().contains("NVENC"));
    assert_no_batch_execution(&app);
    fs::remove_dir_all(first_dir).unwrap();
    fs::remove_dir_all(second_dir).unwrap();
}

#[test]
fn shared_audio_and_container_changes_route_to_the_batch_only() {
    use crate::{
        app::audio_mix::MixerAction,
        audio_mix::model::{LoudnessNormalization, LoudnessTargets, OutputContainer, TrackGain},
    };
    let (dir, path) = temp_file("shared-audio");
    let source = media(&path);
    let mut app = app();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::AudioMix,
        defaults: None,
        items: vec![BatchItem {
            id: BatchItemId(0),
            path: path.clone(),
            included: true,
            source: ready_batch_source(source),
            operation: None,
            readiness: BatchReadiness::Inspecting,
            reason: None,
            overridden: false,
        }],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.audio_mix_context().unwrap().0;
    let targets = LoudnessTargets::from_tenths(-180, -20, 100);
    assert!(app.edit_audio_mix(session, MixerAction::Container(OutputContainer::Mkv)));
    assert!(app.edit_audio_mix(session, MixerAction::Normalize(true)));
    assert!(app.edit_audio_mix(session, MixerAction::Targets(targets)));
    assert!(app.save_batch_edit());
    let batch = app.batch_setup.as_ref().unwrap();
    let Some(QueuedOperation::AudioMix(request)) = batch.items[0].operation.as_ref() else {
        panic!("expected mix request: {:?}", batch.items[0].reason);
    };
    assert_eq!(request.container, OutputContainer::Mkv);
    assert_eq!(
        request.normalization,
        LoudnessNormalization::Enabled(targets)
    );
    assert_eq!(request.selected_tracks[0].stream_index, 2);
    assert_eq!(request.selected_tracks[0].gain, TrackGain::ZERO);
    assert!(app.audio_mix_draft_mut(session).is_none());
    app.select_batch_operation(Operation::Remux);
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.remux_context().unwrap().0;
    app.remux_draft_mut(session)
        .unwrap()
        .set_container(MediaContainer::Matroska);
    assert!(app.save_batch_edit());
    assert!(
        matches!(app.batch_setup.as_ref().unwrap().items[0].operation.as_ref(), Some(QueuedOperation::Remux(request)) if request.container == MediaContainer::Matroska)
    );
    app.select_batch_operation(Operation::AudioExtract);
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.audio_extract_context().unwrap().0;
    app.audio_extract_draft_mut(session)
        .unwrap()
        .1
        .set_format(AudioExtractFormat::Flac);
    assert!(app.save_batch_edit());
    assert!(
        matches!(app.batch_setup.as_ref().unwrap().items[0].operation.as_ref(), Some(QueuedOperation::AudioExtract(request)) if request.format == AudioExtractFormat::Flac && request.audio_stream_index == 2)
    );
    assert_no_batch_execution(&app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_item_editors_route_to_the_selected_source_and_preserve_other_rows() {
    use crate::{
        app::audio_mix::MixerAction, audio_mix::model::TrackGain,
        upscale::model::VideoEncoderSelection,
    };
    let (first_dir, first_path) = temp_file("native-item-editor-first");
    let (second_dir, second_path) = temp_file("native-item-editor-second");
    let first = media(&first_path);
    let mut second = parse_ffprobe_json(
        &second_path,
        include_bytes!("../../../tests/fixtures/ffprobe/multiple_audio.json"),
    )
    .unwrap();
    second.video_streams[0].width = Some(1920);
    second.video_streams[0].height = Some(1080);
    let mut app = app();
    app.batch_setup = Some(BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::FrameCapture,
        defaults: None,
        items: [(BatchItemId(4), first), (BatchItemId(17), second)]
            .into_iter()
            .map(|(id, media)| BatchItem {
                id,
                path: media.path.clone(),
                included: true,
                source: ready_batch_source(media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            })
            .collect(),
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    for operation in [
        Operation::AudioMix,
        Operation::AudioExtract,
        Operation::Remux,
        Operation::VideoUpscale,
        Operation::FrameCapture,
    ] {
        app.select_batch_operation(operation);
        let before = app.batch_setup.as_ref().unwrap().items[0].clone();
        let id = BatchItemId(17);
        assert!(app.begin_batch_edit(BatchEditTarget::Item(id)));
        let edit = app.active_batch_editor().unwrap();
        let session = edit.session_id;
        assert_eq!(edit.media.path, second_path);
        assert!(app.shared_defaults_editor().is_none());
        match operation {
            Operation::AudioMix => {
                let gain = TrackGain::from_tenths_db(-60);
                assert!(app.edit_audio_mix(session, MixerAction::Toggle(1)));
                assert!(app.edit_audio_mix(session, MixerAction::Gain(3, gain)));
                assert!(app.audio_mix_validation().unwrap().is_ok());
            }
            Operation::AudioExtract => {
                assert_eq!(
                    app.audio_extract_context()
                        .unwrap()
                        .2
                        .selected_stream_index(),
                    None
                );
                assert!(!app.save_batch_edit());
                assert!(
                    app.batch_setup.as_ref().unwrap().items[1]
                        .operation
                        .is_none()
                );
                let (media, draft) = app.audio_extract_draft_mut(session).unwrap();
                assert!(draft.select_stream(media, 7));
                draft.set_format(AudioExtractFormat::Flac);
            }
            Operation::Remux => {
                assert_eq!(app.remux_context().unwrap().1.path, second_path);
                let draft = app.remux_draft_mut(session).unwrap();
                draft.set_container(MediaContainer::Matroska);
                draft.set_custom_output_path(second_dir.join("custom.mkv"));
            }
            Operation::VideoUpscale => {
                assert!(app.select_upscale_target(
                    session,
                    UpscaleTarget::Custom {
                        max_width: 0,
                        max_height: 0
                    }
                ));
                assert!(app.set_upscale_boundary(session, 2560, 1440));
                assert!(app.select_upscale_encoder(session, VideoEncoderSelection::Cpu));
            }
            Operation::FrameCapture => {
                assert_eq!(app.frame_context().unwrap().0.path, second_path);
                assert!(app.resume_frame_position(Instant::now()).is_some());
                app.edit_frame_position(
                    session,
                    None,
                    Some(1000),
                    super::super::frame_capture::PositionSettle::Immediate,
                    Instant::now(),
                );
                assert!(!app.frame_copy_allowed(session));
            }
        }
        assert!(app.save_batch_edit(), "save failed for {operation:?}");
        let batch = app.batch_setup.as_ref().unwrap();
        assert_eq!(batch.items[0], before);
        assert!(batch.items[1].overridden);
        assert_eq!(batch.items[1].readiness, BatchReadiness::Ready);
        let saved = batch.items[1].operation.as_ref().unwrap();
        assert_eq!(Operation::from(saved), operation);
        match saved {
            QueuedOperation::AudioMix(request) => {
                assert!(
                    !request
                        .selected_tracks
                        .iter()
                        .any(|track| track.stream_index == 1)
                );
                assert!(
                    request
                        .selected_tracks
                        .iter()
                        .any(|track| track.stream_index == 3
                            && track.gain == TrackGain::from_tenths_db(-60))
                );
            }
            QueuedOperation::AudioExtract(request) => {
                assert_eq!(request.audio_stream_index, 7);
                assert_eq!(request.format, AudioExtractFormat::Flac);
            }
            QueuedOperation::Remux(request) => {
                assert_eq!(request.output, second_dir.join("custom.mkv"))
            }
            QueuedOperation::Upscale(request) => assert_eq!(
                request.target,
                UpscaleTarget::Custom {
                    max_width: 2560,
                    max_height: 1440
                }
            ),
            QueuedOperation::FrameCapture(request) => {
                assert_eq!(request.position.display_timestamp().milliseconds(), 1000)
            }
        }
        assert!(app.active_batch_editor().is_none());
        assert!(app.frame_context().is_none());
        assert!(app.batch_editor_mut(session).is_none());
        assert!(app.begin_batch_edit(BatchEditTarget::Item(id)));
        assert_ne!(app.active_batch_editor().unwrap().session_id, session);
        assert!(app.batch_editor_mut(session).is_none());
        assert!(app.can_reset_batch_override());
        assert!(app.reset_batch_override());
        let batch = app.batch_setup.as_ref().unwrap();
        assert_eq!(batch.items[0], before);
        assert!(!batch.items[1].overridden);
        if operation == Operation::AudioExtract {
            assert_eq!(batch.items[1].readiness, BatchReadiness::NeedsAttention);
            assert!(batch.items[1].operation.is_none());
        }
    }
    assert_no_batch_execution(&app);
    fs::remove_dir_all(first_dir).unwrap();
    fs::remove_dir_all(second_dir).unwrap();
}

#[test]
fn batch_start_now_admits_then_starts_and_never_restarts_existing_waiting_jobs() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing-ffmpeg");
    let mut app = app();
    app.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
        &missing, &missing,
    )));
    let item = |id: usize| {
        let path = directory.path().join(format!("source-{id}.mkv"));
        fs::write(&path, b"media fixture").unwrap();
        let source = media(&path);
        let editor = OperationEditorState::new(0, None, source.clone(), Operation::Remux);
        BatchItem {
            id: BatchItemId(id),
            path,
            included: true,
            source: ready_batch_source(source),
            operation: Some(editor.validated_request(None).unwrap()),
            readiness: BatchReadiness::Ready,
            reason: None,
            overridden: false,
        }
    };
    let setup = |item| BatchSetupState {
        seed: Default::default(),
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::Remux,
        defaults: None,
        items: vec![item],
        error: None,
        append_error: None,
    };
    app.batch_setup = Some(setup(item(0)));
    app.show_batch_setup();
    assert!(app.process_now_allowed());
    assert!(app.submit_batch(true, Default::default));
    assert!(app.batch_setup.is_none());
    // A deliberately absent executable makes launch fail synchronously, proving
    // that Start was dispatched without invoking any real media process.
    assert!(matches!(
        app.queue.scheduler().jobs()[0].state(),
        crate::queue::QueueJobState::Failed(_)
    ));
    assert_eq!(app.queue.scheduler().pending_count(), 0);

    app.batch_setup = Some(setup(item(1)));
    app.show_batch_setup();
    assert!(app.submit_batch(false, || panic!("append-only submission must not start")));
    app.batch_setup = Some(setup(item(2)));
    app.show_batch_setup();
    assert!(!app.process_now_allowed());
    assert!(!app.submit_batch(true, || panic!("stale start action must not start")));
    assert!(app.batch_setup.is_some());
    assert_eq!(app.queue.scheduler().pending_count(), 1);
    assert!(app.submit_batch(false, || panic!("append must preserve stopped state")));
    assert_eq!(app.queue.scheduler().pending_count(), 2);
    assert_eq!(
        app.queue.scheduler().run_state(),
        crate::queue::QueueRunState::Stopped
    );
}

#[test]
fn batch_audio_mix_uses_seed_snapshot_and_noop_shared_save_is_not_custom() {
    use crate::audio_mix::model::{
        LoudnessNormalization, LoudnessTargets, OutputContainer, TrackGain, TrackPolicy,
    };
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.mkv");
    let second = directory.path().join("second.mkv");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let mut app = app();
    let seed = AudioMixDefaults {
        track_policy: TrackPolicy::First,
        gain: TrackGain::from_tenths_db(-35),
        normalization_enabled: true,
        targets: LoudnessTargets::from_tenths(-205, -12, 75),
        container: OutputContainer::Mkv,
    };
    app.settings.operations.audio_mix = seed;
    let (wake_tx, wake_rx) = mpsc::channel();
    let first_path = first.clone();
    assert!(app.start_batch_paths_with(vec![first, second], |paths| {
        BatchInspectionOwner::spawn_with(
            paths,
            move || {
                let _ = wake_tx.send(());
            },
            move |path| {
                let mut result = inspected(path)?;
                if path != first_path {
                    result.media = parse_ffprobe_json(
                        path,
                        include_bytes!("../../../tests/fixtures/ffprobe/multiple_audio.json"),
                    )
                    .map_err(|error| error.to_string())?;
                }
                Ok(result)
            },
        )
    }));
    assert!(app.enter_settings());
    app.settings.operations = Default::default();
    app.return_from_settings();
    // Open before settlement as well: the shared editor must use the captured seed.
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert!(app.save_batch_edit());
    settle_inspections(&mut app, &wake_rx);
    let batch = app.batch_setup.as_ref().unwrap();
    assert!(!batch.has_custom_settings());
    for (item, stream) in batch.items.iter().zip([2, 1]) {
        let Some(QueuedOperation::AudioMix(request)) = item.operation.as_ref() else {
            panic!("expected valid mix: {:?}", item.reason)
        };
        assert_eq!(request.selected_tracks.len(), 1);
        assert_eq!(request.selected_tracks[0].stream_index, stream);
        assert_eq!(request.selected_tracks[0].gain, seed.gain);
        assert_eq!(
            request.normalization,
            LoudnessNormalization::Enabled(seed.targets)
        );
        assert_eq!(request.container, seed.container);
    }
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.shared_defaults_editor().unwrap().session_id;
    app.shared_defaults_editor_mut(session).unwrap().mix_gain = TrackGain::ZERO;
    assert!(app.save_batch_edit());
    assert!(app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.shared_defaults_editor().unwrap().session_id;
    app.shared_defaults_editor_mut(session).unwrap().mix_gain = seed.gain;
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    let requests: Vec<_> = app
        .batch_setup
        .as_ref()
        .unwrap()
        .items
        .iter()
        .map(|item| item.operation.clone().unwrap())
        .collect();
    assert!(app.enqueue_batch());
    app.settings.operations.audio_mix = AudioMixDefaults::default();
    for (job, request) in app.queue.scheduler().jobs().iter().zip(requests) {
        assert_eq!(job.operation(), &request);
    }
}

#[test]
fn upscale_batch_defaults_use_original_snapshot_and_preserve_admitted_requests() {
    use crate::{
        settings::DefaultOperation,
        upscale::model::{CpuQuality, VideoEncoderSelection},
    };
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.mkv");
    let second = directory.path().join("second.mkv");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let mut app = app();
    app.settings.interface.default_operation = DefaultOperation::VideoUpscale;
    let mut seed = app.settings.operations.upscale;
    seed.target = UpscaleTarget::Custom {
        max_width: 3000,
        max_height: 2000,
    };
    seed.codec = VideoCodec::H265;
    seed.encoder_settings
        .set_selection(VideoEncoderSelection::Cpu);
    seed.encoder_settings
        .set_cpu_quality(VideoCodec::H265, CpuQuality::new(25).unwrap());
    app.settings.operations.upscale = seed;
    let (wake_tx, wake_rx) = mpsc::channel();
    assert!(app.start_batch_paths_with(vec![first, second], |paths| {
        BatchInspectionOwner::spawn_with(
            paths,
            move || {
                let _ = wake_tx.send(());
            },
            inspected,
        )
    }));
    assert!(app.enter_settings());
    app.settings.operations = Default::default();
    app.return_from_settings();
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert_eq!(
        app.shared_defaults_editor().unwrap().upscale.target(),
        seed.target
    );
    assert!(app.save_batch_edit());
    settle_inspections(&mut app, &wake_rx);
    let batch = app.batch_setup.as_ref().unwrap();
    assert!(!batch.has_custom_settings());
    let requests: Vec<_> = batch
        .items
        .iter()
        .map(|item| {
            let Some(QueuedOperation::Upscale(request)) = item.operation.as_ref() else {
                panic!("expected valid upscale: {:?}", item.reason)
            };
            assert_eq!(request.target, seed.target);
            assert_eq!(request.codec, seed.codec);
            assert_eq!(request.encoder_settings, seed.encoder_settings);
            QueuedOperation::Upscale(request.clone())
        })
        .collect();
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.enqueue_batch());
    app.settings.operations.upscale.target = UpscaleTarget::Uhd8k;
    for (job, request) in app.queue.scheduler().jobs().iter().zip(requests) {
        assert_eq!(job.operation(), &request);
    }
}

#[test]
fn remux_and_extract_batch_seed_validate_and_preserve_requests() {
    use crate::media::model::MediaStream;
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.mkv");
    let second = directory.path().join("second.mkv");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let first_media = media(&first);
    let mut second_media = parse_ffprobe_json(
        &second,
        include_bytes!("../../../tests/fixtures/ffprobe/multiple_audio.json"),
    )
    .unwrap();
    second_media.streams.push(MediaStream {
        stream_index: 12,
        kind: StreamKind::Subtitle,
        codec: Some("subrip".into()),
    });
    let mut app = app();
    let mut seed = app.settings.operations;
    seed.remux.container = MediaContainer::Mp4;
    seed.audio_extract.format = AudioExtractFormat::Flac;
    seed.audio_extract.batch_track_policy = BatchTrackPolicy::First;
    app.batch_setup = Some(BatchSetupState {
        seed,
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::Remux,
        defaults: None,
        items: [first_media, second_media]
            .into_iter()
            .enumerate()
            .map(|(index, media)| BatchItem {
                id: BatchItemId(index),
                path: media.path.clone(),
                included: true,
                source: ready_batch_source(media),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            })
            .collect(),
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    refresh_batch_items(app.batch_setup.as_mut().unwrap(), None);
    let batch = app.batch_setup.as_ref().unwrap();
    assert!(
        matches!(&batch.items[0].operation, Some(QueuedOperation::Remux(request)) if request.container == MediaContainer::Mp4)
    );
    assert_eq!(batch.items[1].readiness, BatchReadiness::NeedsAttention);
    assert!(
        batch.items[1]
            .reason
            .as_deref()
            .unwrap()
            .contains("stream 12")
    );
    assert!(!batch.has_custom_settings());
    app.settings.operations = Default::default();
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    app.select_batch_operation(Operation::AudioExtract);
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert_eq!(
        app.shared_defaults_editor()
            .unwrap()
            .extract_batch_track_policy,
        BatchTrackPolicy::First
    );
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    let requests: Vec<_> = app
        .batch_setup
        .as_ref()
        .unwrap()
        .items
        .iter()
        .zip([2, 1])
        .map(|(item, index)| {
            let Some(QueuedOperation::AudioExtract(request)) = &item.operation else {
                panic!("expected extraction: {:?}", item.reason)
            };
            assert_eq!(request.audio_stream_index, index);
            assert_eq!(request.format, AudioExtractFormat::Flac);
            QueuedOperation::AudioExtract(request.clone())
        })
        .collect();
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.shared_defaults_editor().unwrap().session_id;
    app.shared_defaults_editor_mut(session)
        .unwrap()
        .extract_batch_track_policy = BatchTrackPolicy::ReviewMultiple;
    assert!(app.save_batch_edit());
    assert_eq!(
        app.batch_setup.as_ref().unwrap().items[1].readiness,
        BatchReadiness::NeedsAttention
    );
    assert!(app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    let session = app.shared_defaults_editor().unwrap().session_id;
    app.shared_defaults_editor_mut(session)
        .unwrap()
        .extract_batch_track_policy = BatchTrackPolicy::First;
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.enqueue_batch());
    app.settings.operations.audio_extract.format = AudioExtractFormat::Aac;
    for (job, request) in app.queue.scheduler().jobs().iter().zip(requests) {
        assert_eq!(job.operation(), &request);
    }
}

#[test]
fn frame_capture_batch_uses_snapshot_for_format_and_navigation() {
    use crate::frame_capture::frame_index::FrameStep;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("recording.mkv");
    fs::write(&path, b"media").unwrap();
    let mut app = app();
    let mut seed = app.settings.operations;
    seed.frame_capture.format = FrameCaptureFormat::Jpeg;
    seed.frame_capture.step = FrameStep::custom(37).unwrap();
    app.batch_setup = Some(BatchSetupState {
        seed,
        output_seed: None,
        origin: BatchOrigin::NoSource,
        operation: Operation::FrameCapture,
        defaults: None,
        items: vec![BatchItem {
            id: BatchItemId(0),
            path: path.clone(),
            included: true,
            source: ready_batch_source(media(&path)),
            operation: None,
            readiness: BatchReadiness::Inspecting,
            reason: None,
            overridden: false,
        }],
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    // Preferences may change while the batch is retained; its seed is authoritative.
    app.settings.operations = Default::default();
    refresh_batch_items(app.batch_setup.as_mut().unwrap(), None);
    let batch = app.batch_setup.as_ref().unwrap();
    assert!(!batch.has_custom_settings());
    let request = batch.items[0].operation.clone().expect("ready capture");
    let QueuedOperation::FrameCapture(capture) = &request else {
        panic!("expected capture")
    };
    assert_eq!(capture.format, FrameCaptureFormat::Jpeg);
    assert_eq!(capture.output.extension().unwrap(), "jpg");
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert_eq!(
        app.shared_defaults_editor().unwrap().frame_capture.format(),
        FrameCaptureFormat::Jpeg
    );
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(0))));
    assert_eq!(
        app.active_batch_editor().unwrap().frame_capture.step(),
        seed.frame_capture.step
    );
    // Navigation step alone is not a request override.
    app.batch_edit
        .as_mut()
        .unwrap()
        .frame_capture
        .set_step(FrameStep::Two);
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.enqueue_batch());
    assert_eq!(app.queue.scheduler().jobs()[0].operation(), &request);
}

#[test]
fn batch_output_snapshot_survives_reset_shared_edit_and_admission() {
    let root = tempfile::tempdir().unwrap();
    let output = root.path().join("exports");
    fs::create_dir(&output).unwrap();
    let paths = [root.path().join("a.mkv"), root.path().join("b.mkv")];
    for path in &paths {
        fs::write(path, b"media").unwrap();
    }
    let mut app = app();
    assert!(app.settings.choose_output_directory(output.clone()));
    app.batch_setup = Some(BatchSetupState {
        seed: app.settings.operations,
        output_seed: app.settings.output_seed(),
        origin: BatchOrigin::NoSource,
        operation: Operation::Remux,
        defaults: None,
        items: paths
            .iter()
            .enumerate()
            .map(|(index, path)| BatchItem {
                id: BatchItemId(index),
                path: path.clone(),
                included: true,
                source: ready_batch_source(media(path)),
                operation: None,
                readiness: BatchReadiness::Inspecting,
                reason: None,
                overridden: false,
            })
            .collect(),
        error: None,
        append_error: None,
    });
    app.show_batch_setup();
    app.settings.reset_operation_defaults();
    refresh_batch_items(app.batch_setup.as_mut().unwrap(), None);
    let batch = app.batch_setup.as_ref().unwrap();
    assert!(
        batch.items.iter().all(
            |item| item.operation.as_ref().unwrap().output().parent() == Some(output.as_path())
        )
    );
    assert!(!batch.has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Defaults));
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    assert!(app.begin_batch_edit(BatchEditTarget::Item(BatchItemId(0))));
    assert_eq!(
        app.active_batch_editor().unwrap().remux.output_directory(),
        output
    );
    assert!(app.save_batch_edit());
    assert!(!app.batch_setup.as_ref().unwrap().has_custom_settings());
    let requests = app
        .batch_setup
        .as_ref()
        .unwrap()
        .items
        .iter()
        .map(|item| item.operation.clone().unwrap())
        .collect::<Vec<_>>();
    assert!(app.enqueue_batch());
    assert!(
        app.settings
            .choose_output_directory(root.path().to_path_buf())
    );
    for (job, request) in app.queue.scheduler().jobs().iter().zip(requests) {
        assert_eq!(job.operation(), &request);
    }
}

fn insert_queue_draft(
    app: &mut Application,
    directory: &Path,
    name: &str,
    operation: Operation,
    mut media: MediaFile,
) -> crate::app::queue::entries::QueueEntryId {
    let path = directory.join(format!("{name}.mkv"));
    fs::write(&path, b"queue bulk source").unwrap();
    media.path = path;
    let identity = SourceIdentity::read(&media.path).unwrap();
    let editor = OperationEditorState::new(
        app.source.allocate_session_id(),
        Some(identity.clone()),
        media,
        operation,
    );
    app.queue.entries.insert_ready(identity, editor).unwrap()
}

#[test]
fn queue_bulk_groups_only_multiple_compatible_editable_entries() {
    use crate::app::ShellOrigin;

    let (directory, _) = temp_file("queue-bulk-groups");
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "audio-first",
        Operation::AudioExtract,
        crate::audio_extract::draft::tests::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "audio-second",
        Operation::AudioExtract,
        crate::audio_extract::draft::tests::media(),
    );
    for id in [first, second] {
        let editor = app.queue.entry_editor_mut(id).unwrap();
        editor.audio_extract.clear_stream_selection(&editor.media);
    }
    let incompatible = insert_queue_draft(
        &mut app,
        &directory,
        "video-only",
        Operation::AudioExtract,
        crate::remux::draft::tests::media(),
    );
    let single = insert_queue_draft(
        &mut app,
        &directory,
        "single-remux",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    app.show_queue(ShellOrigin::NoSource);

    assert_eq!(
        app.queue.bulk_edit_groups(),
        [crate::app::queue::BulkEditGroup {
            operation: Operation::AudioExtract,
            count: 2,
            overridden: 0,
        }]
    );
    let rows = app
        .queue
        .pending_entry_rows(app.discovery.upscale_capabilities());
    for id in [first, second] {
        assert!(
            rows.iter()
                .find(|row| row.id == id)
                .is_some_and(|row| row.status.starts_with("Not ready"))
        );
    }
    assert!(rows.iter().any(|row| row.id == incompatible));
    assert!(rows.iter().any(|row| row.id == single));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_bulk_edit_preserves_per_file_overrides_and_excludes_later_imports() {
    use crate::{app::ShellOrigin, audio_mix::model::OutputContainer};

    let (directory, _) = temp_file("queue-bulk-preserve");
    let exports = directory.join("exports");
    fs::create_dir(&exports).unwrap();
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::AudioMix,
        crate::audio_mix::draft::tests::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::AudioMix,
        crate::audio_mix::draft::tests::media(),
    );
    let customized = insert_queue_draft(
        &mut app,
        &directory,
        "customized",
        Operation::AudioMix,
        crate::audio_mix::draft::tests::media(),
    );
    for id in [first, second] {
        app.queue
            .entry_editor_mut(id)
            .unwrap()
            .audio_mix
            .seed_output_directory(&exports);
    }
    app.source_entry = Some(customized);
    app.show_workspace(Operation::AudioMix);
    let custom_output = {
        let editor = app.source_workspace_editor_mut().unwrap();
        editor
            .audio_mix
            .set_custom_output_path(exports.join("custom mix.mkv"));
        editor.audio_mix.output_path()
    };
    app.source_entry = None;
    app.show_queue(ShellOrigin::NoSource);

    assert!(app.begin_queue_bulk_edit(Operation::AudioMix));
    let summary = app.queue_bulk_edit_summary().unwrap();
    assert_eq!(summary.total, 3);
    assert_eq!(summary.overridden, 1);
    let later = insert_queue_draft(
        &mut app,
        &directory,
        "later",
        Operation::AudioMix,
        crate::audio_mix::draft::tests::media(),
    );
    let session = app.shared_defaults_editor().unwrap().session_id;
    let shared = app.batch_editor_mut(session).unwrap();
    shared.mix_track_policy = crate::audio_mix::model::TrackPolicy::First;
    shared
        .audio_mix
        .set_container(&shared.media, OutputContainer::Mkv);

    assert!(app.save_batch_edit());
    for id in [first, second] {
        let editor = app.queue.entry_editor(id).unwrap();
        assert_eq!(editor.audio_mix.container(), OutputContainer::Mkv);
        assert_eq!(
            editor.mix_track_policy,
            crate::audio_mix::model::TrackPolicy::First
        );
        assert_eq!(editor.audio_mix.output_directory(), exports);
        assert!(
            !app.queue
                .entries
                .is_overridden(id, Operation::AudioMix)
                .unwrap()
        );
    }
    let customized_editor = app.queue.entry_editor(customized).unwrap();
    assert_eq!(customized_editor.audio_mix.output_path(), custom_output);
    assert!(
        app.queue
            .entries
            .is_overridden(customized, Operation::AudioMix)
            .unwrap()
    );
    assert_eq!(
        app.queue.entry_editor(later).unwrap().audio_mix.container(),
        app.settings.operations.audio_mix.container
    );
    assert_eq!(
        app.navigation(),
        NavigationState::Queue {
            origin: ShellOrigin::NoSource
        }
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_bulk_override_replacement_requires_confirmation_and_clears_only_that_operation() {
    use crate::{app::ShellOrigin, audio_mix::model::OutputContainer};

    let (directory, _) = temp_file("queue-bulk-replace");
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::AudioMix,
        crate::audio_mix::draft::tests::media(),
    );
    let customized = insert_queue_draft(
        &mut app,
        &directory,
        "customized",
        Operation::AudioMix,
        crate::audio_mix::draft::tests::media(),
    );
    app.source_entry = Some(customized);
    app.show_workspace(Operation::AudioMix);
    app.source_workspace_editor_mut()
        .unwrap()
        .audio_mix
        .set_output_filename_stem(std::ffi::OsString::from("customized name"));
    app.source_entry = None;
    app.show_queue(ShellOrigin::NoSource);

    assert!(app.begin_queue_bulk_edit(Operation::AudioMix));
    assert!(app.set_queue_bulk_replace_overrides(true));
    let session = app.shared_defaults_editor().unwrap().session_id;
    let shared = app.batch_editor_mut(session).unwrap();
    shared
        .audio_mix
        .set_container(&shared.media, OutputContainer::Mkv);

    assert!(!app.save_batch_edit());
    assert_eq!(
        app.queue.entry_editor(first).unwrap().audio_mix.container(),
        app.settings.operations.audio_mix.container
    );
    assert!(app.queue_bulk_edit_requires_confirmation());
    assert!(app.confirm_queue_bulk_override_replacement());
    assert!(app.save_batch_edit());
    assert_eq!(
        app.queue
            .entry_editor(customized)
            .unwrap()
            .audio_mix
            .container(),
        OutputContainer::Mkv
    );
    assert!(
        !app.queue
            .entries
            .is_overridden(customized, Operation::AudioMix)
            .unwrap()
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_bulk_cancel_requires_discard_and_leaves_drafts_unmodified() {
    use crate::app::ShellOrigin;

    let (directory, _) = temp_file("queue-bulk-cancel");
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    app.show_queue(ShellOrigin::NoSource);
    let original = app.queue.entry_editor(first).unwrap().remux.container();

    assert!(app.begin_queue_bulk_edit(Operation::Remux));
    let session = app.shared_defaults_editor().unwrap().session_id;
    app.batch_editor_mut(session)
        .unwrap()
        .remux
        .set_container(MediaContainer::Mp4);
    assert!(!app.finish_batch_edit());
    assert!(app.queue_bulk_edit_dirty());
    assert_eq!(app.navigation(), NavigationState::BatchEdit);
    assert!(app.discard_queue_bulk_edit());
    assert_eq!(
        app.navigation(),
        NavigationState::Queue {
            origin: ShellOrigin::NoSource
        }
    );
    assert_eq!(
        app.queue.entry_editor(first).unwrap().remux.container(),
        original
    );
    assert_eq!(
        app.queue.entry_editor(second).unwrap().remux.container(),
        original
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_bulk_apply_validates_the_whole_snapshot_before_mutating_any_entry() {
    use crate::app::ShellOrigin;

    let (directory, _) = temp_file("queue-bulk-atomic");
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    app.show_queue(ShellOrigin::NoSource);
    let original = app.queue.entry_editor(first).unwrap().remux.container();
    assert!(app.begin_queue_bulk_edit(Operation::Remux));
    let session = app.shared_defaults_editor().unwrap().session_id;
    app.batch_editor_mut(session)
        .unwrap()
        .remux
        .set_container(MediaContainer::Mp4);
    assert!(app.queue.entries.remove_pending(second));

    assert!(!app.save_batch_edit());
    assert_eq!(
        app.queue.entry_editor(first).unwrap().remux.container(),
        original
    );
    let error = app.active_batch_editor().unwrap().error.as_ref();
    assert!(
        error.is_some(),
        "bulk apply should explain its stale target"
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_bulk_edit_withdraws_waiting_jobs_as_one_captured_set() {
    use crate::app::ShellOrigin;

    let (directory, _) = temp_file("queue-bulk-admitted");
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    let admitted = app
        .queue
        .admit_pending(app.discovery.upscale_capabilities())
        .unwrap();
    assert_eq!(admitted.len(), 2);
    app.show_queue(ShellOrigin::NoSource);
    assert_eq!(app.queue.bulk_edit_groups()[0].count, 2);

    assert!(app.begin_queue_bulk_edit(Operation::Remux));
    assert!(app.queue.scheduler().jobs().is_empty());
    assert!(app.queue.entry_editor(first).is_some());
    assert!(app.queue.entry_editor(second).is_some());
    assert_eq!(app.queue.pending_entry_count(), 2);
    let summary = app.queue_bulk_edit_summary().unwrap();
    assert_eq!(summary.total, 2);
    assert_eq!(summary.withdrawn, 2);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_bulk_per_file_overrides_are_scoped_to_the_active_operation() {
    use crate::app::ShellOrigin;

    let (directory, _) = temp_file("queue-bulk-operation-overrides");
    let mut media = crate::audio_mix::draft::tests::media();
    media.streams = crate::remux::draft::tests::media().streams;
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::Remux,
        media.clone(),
    );
    let second = insert_queue_draft(&mut app, &directory, "second", Operation::Remux, media);
    app.queue.entry_editor_mut(first).unwrap().active_operation = Operation::AudioMix;
    app.source_entry = Some(first);
    app.show_workspace(Operation::AudioMix);
    app.source_workspace_editor_mut()
        .unwrap()
        .audio_mix
        .set_output_filename_stem(std::ffi::OsString::from("custom audio mix"));
    app.source_entry = None;
    app.show_queue(ShellOrigin::NoSource);
    app.queue.entry_editor_mut(first).unwrap().active_operation = Operation::Remux;
    assert!(app.queue.entry_editor(second).is_some());

    assert_eq!(
        app.queue.bulk_edit_groups(),
        [crate::app::queue::BulkEditGroup {
            operation: Operation::Remux,
            count: 2,
            overridden: 0,
        }]
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_bulk_reverting_shared_settings_does_not_require_discard_confirmation() {
    use crate::app::ShellOrigin;

    let (directory, _) = temp_file("queue-bulk-revert");
    let mut app = app();
    insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::Remux,
        crate::remux::draft::tests::media(),
    );
    app.show_queue(ShellOrigin::NoSource);
    let original = app.settings.operations.remux.container;
    assert!(app.begin_queue_bulk_edit(Operation::Remux));
    let session = app.shared_defaults_editor().unwrap().session_id;
    let shared = app.batch_editor_mut(session).unwrap();
    shared.remux.set_container(MediaContainer::Mp4);
    shared.remux.set_container(original);

    assert!(!app.queue_bulk_edit_dirty());
    assert!(app.finish_batch_edit());
    assert_eq!(
        app.navigation(),
        NavigationState::Queue {
            origin: ShellOrigin::NoSource
        }
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn queue_duplicate_copies_only_the_source_entry_operation_overrides() {
    let (directory, _) = temp_file("queue-bulk-duplicate-overrides");
    let mut app = app();
    let original = insert_queue_draft(
        &mut app,
        &directory,
        "original",
        Operation::AudioMix,
        crate::audio_mix::draft::tests::media(),
    );
    app.source_entry = Some(original);
    app.show_workspace(Operation::AudioMix);
    app.source_workspace_editor_mut()
        .unwrap()
        .audio_mix
        .set_output_filename_stem(std::ffi::OsString::from("custom mix"));

    let duplicate = app
        .queue
        .duplicate_waiting(
            crate::app::queue::WaitingTarget::Pending(original),
            app.source.allocate_session_id(),
        )
        .unwrap();
    assert!(
        app.queue
            .entries
            .is_overridden(duplicate, Operation::AudioMix)
            .unwrap()
    );
    assert!(
        !app.queue
            .entries
            .is_overridden(duplicate, Operation::Remux)
            .unwrap()
    );
    fs::remove_dir_all(directory).unwrap();
}

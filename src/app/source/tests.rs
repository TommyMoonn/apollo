use super::*;
use crate::media::{error::MediaErrorKind, probe::parse_ffprobe_json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(10);
static NEXT_DIRECTORY: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        loop {
            let directory = std::env::temp_dir().join(format!(
                "apollo-source-{}-{}",
                std::process::id(),
                NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&directory) {
                Ok(()) => return Self(directory),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create source fixture: {error}"),
            }
        }
    }
    fn file(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, b"fixture media").unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn media(path: &Path) -> MediaFile {
    parse_ffprobe_json(
        path,
        include_bytes!("../../../tests/fixtures/ffprobe/complete_inventory.json"),
    )
    .unwrap()
}
fn request(owner: &mut SourceSession, path: &Path) -> MediaIntakeRequest {
    match owner.begin_load(path, Default::default(), None) {
        Some(MediaLoadStart::Probe(request)) => request,
        other => panic!("expected new inspection, got {other:?}"),
    }
}
fn accept(owner: &mut SourceSession, path: &Path) {
    let pending = request(owner, path);
    assert_eq!(
        owner.complete_probe(pending, Ok(media(path))),
        SourceSettlement::Published
    );
}

#[test]
fn inspection_completion_notifies_owner_without_polling() {
    let fixture = Fixture::new();
    let path = fixture.file("video.mkv");
    let mut app = crate::app::Application::default();
    let pending = request(&mut app.source, &path);
    let (sender, receiver) = mpsc::sync_channel(1);
    let inspected = media(&path);
    app.source.start_inspection_with(
        pending,
        move || {
            let _ = sender.send(());
        },
        move || Ok(inspected),
    );
    receiver.recv_timeout(TIMEOUT).unwrap();
    assert!(app.poll_background(|| panic!("source inspection must not launch queue work")));
    assert_eq!(
        app.active_operation(),
        Some(crate::app::Operation::AudioMix)
    );
    assert_eq!(app.source.current().unwrap().path, path);
    assert!(!app.source.is_inspecting());
    assert!(!app.poll_background(|| panic!("idle queue must not launch")));
}

#[test]
fn inspection_worker_panic_notifies_owner_and_preserves_accepted_source() {
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut owner = SourceSession::default();
    accept(&mut owner, &first);
    let accepted_id = owner.session_id();
    let pending = request(&mut owner, &second);
    let (sender, receiver) = mpsc::sync_channel(1);
    owner.start_inspection_with(
        pending,
        move || {
            let _ = sender.send(());
        },
        || panic!("simulated inspection worker failure"),
    );
    receiver.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(owner.poll(), SourceSettlement::Failed);
    assert_eq!(
        owner.error().map(MediaError::kind),
        Some(MediaErrorKind::ProbeFailure)
    );
    assert_eq!(owner.current().unwrap().path, first);
    assert_eq!(owner.session_id(), accepted_id);
    assert!(!owner.is_inspecting());
    accept(&mut owner, &second);
    assert_ne!(owner.session_id(), accepted_id);
    assert!(owner.error().is_none());
}

#[test]
fn stale_completion_cannot_replace_newer_request_or_restored_source() {
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut owner = SourceSession::default();
    let old = request(&mut owner, &first);
    let newer = request(&mut owner, &second);
    assert_eq!(
        owner.complete_probe(old.clone(), Ok(media(&first))),
        SourceSettlement::Unchanged
    );
    assert!(owner.current().is_none());
    assert_eq!(
        owner.complete_probe(newer, Ok(media(&second))),
        SourceSettlement::Published
    );
    let previous_id = owner.session_id();
    let stale = request(&mut owner, &first);
    owner.restore(SourceIdentity::read(&second).unwrap(), media(&second));
    assert_ne!(owner.session_id(), previous_id);
    let restored_id = owner.session_id();
    let latest = request(&mut owner, &first);
    for retired in [old, stale] {
        assert_eq!(
            owner.complete_probe(retired, Ok(media(&first))),
            SourceSettlement::Unchanged
        );
        assert_eq!(owner.current().unwrap().path, second);
        assert_eq!(owner.session_id(), restored_id);
    }
    assert_eq!(
        owner.complete_probe(latest, Ok(media(&first))),
        SourceSettlement::Published
    );
    assert_eq!(owner.current().unwrap().path, first);
}

#[test]
fn close_retires_pending_worker_and_cannot_recreate_source() {
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut owner = SourceSession::default();
    accept(&mut owner, &first);
    let old_id = owner.session_id();
    let pending = request(&mut owner, &second);
    let (sender, receiver) = mpsc::sync_channel(1);
    owner.attach_inspection(pending.clone(), receiver);
    owner.close();
    assert!(!owner.is_inspecting());
    assert!(owner.current().is_none());
    assert!(owner.session_id().is_none());
    assert!(sender.send(Ok(media(&second))).is_err());
    assert_eq!(
        owner.complete_probe(pending, Ok(media(&second))),
        SourceSettlement::Unchanged
    );
    assert_eq!(owner.poll(), SourceSettlement::Unchanged);
    accept(&mut owner, &second);
    assert_ne!(owner.session_id(), old_id);
}

#[test]
fn unchanged_source_reuses_session_and_changed_source_requires_new_inspection() {
    let fixture = Fixture::new();
    let path = fixture.file("video.mkv");
    let mut owner = SourceSession::default();
    accept(&mut owner, &path);
    let original = owner.session_id();
    assert_eq!(
        owner.begin_load(&path, Default::default(), None),
        Some(MediaLoadStart::Reused)
    );
    assert_eq!(owner.session_id(), original);
    fs::write(&path, b"different length").unwrap();
    let pending = request(&mut owner, &path);
    assert_eq!(owner.session_id(), original);
    assert_eq!(
        owner.complete_probe(pending, Ok(media(&path))),
        SourceSettlement::Published
    );
    assert_ne!(owner.session_id(), original);
}

fn ready_application(fixture: &Fixture) -> crate::app::Application {
    use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
    crate::app::Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            fixture.0.join("absent-ffmpeg.exe"),
            fixture.0.join("absent-ffprobe.exe"),
        ))),
        ..Default::default()
    }
}

#[test]
fn external_paths_share_transactional_source_admission_and_preserve_queued_jobs() {
    use crate::{
        app::{NavigationState, Operation, dialogs::InputDialogOrigin},
        queue::QueuedOperation,
        remux::draft::RemuxDraft,
    };
    let fixture = Fixture::new();
    let original = fixture.file("first.mkv");
    let next = fixture.file("next.mkv");
    let mut app = ready_application(&fixture);
    let inspected = parse_ffprobe_json(
        &original,
        include_bytes!("../../../tests/fixtures/ffprobe/one_audio.json"),
    )
    .unwrap();
    app.source
        .restore(SourceIdentity::read(&original).unwrap(), inspected);
    app.enter_workspace(Operation::Remux);
    let (identity, source) = app.source.current_with_identity().unwrap();
    let job = app
        .queue
        .enqueue(
            identity,
            source,
            QueuedOperation::Remux(RemuxDraft::new(source).request(source)),
        )
        .unwrap();
    let origin = InputDialogOrigin::capture(&app);
    let id = app.source.session_id();
    app.accept_source_paths(origin, vec![original.clone()], || {
        panic!("unchanged source must not probe")
    });
    assert_eq!(app.source.session_id(), id);
    assert_eq!(
        app.settings.source_directory().as_deref(),
        Some(fixture.0.as_path())
    );
    app.accept_source_paths(origin, vec![fixture.0.clone()], || {
        panic!("directory must not probe")
    });
    assert_eq!(
        app.source.error().unwrap().kind(),
        MediaErrorKind::SourceUnavailable
    );
    assert_eq!(app.source.current().unwrap().path, original);
    let (sender, receiver) = mpsc::channel();
    app.accept_source_paths(origin, vec![next.clone()], move || {
        let _ = sender.send(());
    });
    assert!(app.source.is_inspecting());
    assert_eq!(app.source.current().unwrap().path, original);
    assert!(!app.can_accept_source_paths());
    receiver.recv_timeout(TIMEOUT).unwrap();
    assert!(app.poll_background(|| panic!("intake must not launch queue work")));
    assert_eq!(
        app.source.error().unwrap().kind(),
        MediaErrorKind::FfprobeUnavailable
    );
    assert_eq!(app.source.session_id(), id);
    assert_eq!(
        app.navigation(),
        NavigationState::SourceWorkspace {
            active_operation: Operation::Remux
        }
    );
    app.close_source();
    app.accept_source_paths(origin, vec![next], || {
        panic!("stale context must not probe")
    });
    assert_eq!(app.navigation(), NavigationState::NoSource);
    assert!(app.source.current().is_none());
    assert!(!app.source.is_inspecting());
    assert_eq!(app.queue.scheduler().jobs()[0].id(), job);
    assert_eq!(app.queue.scheduler().pending_count(), 1);
}

#[test]
fn multiple_external_paths_open_queue_in_order_and_restore_previous_source_on_back() {
    use crate::app::{NavigationState, Operation, ShellOrigin, dialogs::InputDialogOrigin};
    let fixture = Fixture::new();
    let original = fixture.file("accepted.mkv");
    let paths = vec![fixture.file("first.mkv"), fixture.file("second.mp4")];
    let mut app = ready_application(&fixture);
    accept(&mut app.source, &original);
    app.enter_workspace(Operation::AudioExtract);
    let id = app.source.session_id();
    app.accept_source_paths(InputDialogOrigin::capture(&app), paths.clone(), || {});
    let origin = ShellOrigin::SourceWorkspace {
        active_operation: Operation::AudioExtract,
    };
    assert_eq!(app.navigation(), NavigationState::Queue { origin });
    assert_eq!(app.queue.pending_entry_count(), 2);
    assert_eq!(
        app.queue
            .pending_entry_rows(None)
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        vec!["first.mkv", "second.mp4"]
    );
    // Queue imports can continue while their independent inspections are pending.
    assert!(app.can_accept_source_paths());
    app.return_from_queue();
    assert_eq!(app.active_operation(), Some(Operation::AudioExtract));
    assert_eq!(app.source.current().unwrap().path, original);
    assert_eq!(app.source.session_id(), id);
    assert_eq!(app.queue.pending_entry_count(), 2);
    assert!(app.batch_setup.is_none());
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn queue_intake_remains_available_while_source_inspection_is_pending() {
    use crate::app::{Operation, dialogs::InputDialogOrigin};
    let fixture = Fixture::new();
    let source_path = fixture.file("source.mkv");
    let queued_path = fixture.file("queued.mkv");
    let mut app = ready_application(&fixture);
    let pending = request(&mut app.source, &source_path);
    let (_sender, receiver) = mpsc::channel();
    app.source.attach_inspection(pending, receiver);
    app.enter_workspace(Operation::AudioExtract);

    assert!(app.source.is_inspecting());
    assert!(!app.can_accept_source_paths());
    assert!(app.enter_queue());
    assert!(app.can_accept_source_paths());

    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![queued_path], || {});
    assert_eq!(app.queue.pending_entry_count(), 1);
    assert!(app.source.is_inspecting());
}

#[test]
fn queue_picker_origin_survives_source_inspection_settlement() {
    use crate::app::{NavigationState, Operation, ShellOrigin, dialogs::InputDialogOrigin};
    let fixture = Fixture::new();
    let source_path = fixture.file("source.mkv");
    let queued_path = fixture.file("queued.mkv");
    let mut app = ready_application(&fixture);
    let pending = request(&mut app.source, &source_path);
    let (sender, receiver) = mpsc::channel();
    app.source.attach_inspection(pending, receiver);
    app.enter_workspace(Operation::AudioExtract);
    assert!(app.enter_queue());
    let origin = InputDialogOrigin::capture(&app);

    sender.send(Ok(media(&source_path))).unwrap();
    assert!(app.poll_background(|| panic!("source inspection must not launch queue work")));
    assert_eq!(
        app.navigation(),
        NavigationState::Queue {
            origin: ShellOrigin::SourceWorkspace {
                active_operation: Operation::AudioExtract,
            },
        }
    );
    assert!(origin.is_current(&app));

    app.accept_source_paths(origin, vec![queued_path], || {});
    assert_eq!(app.queue.pending_entry_count(), 1);
}

#[test]
fn empty_or_invalid_external_selection_does_not_start_inspection() {
    use crate::app::dialogs::InputDialogOrigin;
    let fixture = Fixture::new();
    let missing = fixture.0.join("missing.mkv");
    let mut app = ready_application(&fixture);
    let origin = InputDialogOrigin::capture(&app);
    let no_probe = || panic!("invalid input must not start a worker");
    app.accept_source_paths(origin, vec![], no_probe);
    assert!(app.source.error().is_none());
    assert!(app.settings.source_directory().is_none());
    app.accept_source_paths(origin, vec![missing], no_probe);
    assert_eq!(
        app.source.error().unwrap().kind(),
        MediaErrorKind::SourceUnavailable
    );
    assert!(app.source.current().is_none());
    assert!(!app.source.is_inspecting());
    let path = fixture.file("valid.mkv");
    let mut unavailable = crate::app::Application::default();
    assert!(!unavailable.can_accept_source_paths());
    unavailable.accept_source_paths(
        InputDialogOrigin::capture(&unavailable),
        vec![path],
        no_probe,
    );
    assert!(unavailable.settings.source_directory().is_none());
    assert!(!unavailable.source.is_inspecting());
}

#[test]
fn new_source_uses_default_or_last_used_operation_without_replacing_retained_selection() {
    use crate::{app::Operation, settings::DefaultOperation};
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut app = ready_application(&fixture);
    app.settings.interface.default_operation = DefaultOperation::FrameCapture;
    accept(&mut app.source, &first);
    app.source_published();
    assert_eq!(app.active_operation(), Some(Operation::FrameCapture));
    assert!(app.select_operation(Operation::Remux));
    assert_eq!(app.settings.last_operation(), Operation::Remux);
    app.settings.interface.default_operation = DefaultOperation::AudioExtract;
    accept(&mut app.source, &second);
    app.source_published();
    assert_eq!(app.active_operation(), Some(Operation::Remux));
    app.close_source();
    app.settings.interface.default_operation = DefaultOperation::LastUsed;
    accept(&mut app.source, &first);
    app.source_published();
    assert_eq!(app.active_operation(), Some(Operation::Remux));
}

#[test]
fn source_completion_updates_the_return_origin_without_leaving_temporary_routes() {
    use crate::app::{NavigationState, Operation, SettingsOrigin, ShellOrigin};
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    for (queue, settings) in [(false, true), (true, false), (true, true)] {
        for replacement in [false, true] {
            let mut app = ready_application(&fixture);
            app.settings.interface.default_operation =
                crate::settings::DefaultOperation::AudioExtract;
            let expected = if replacement {
                accept(&mut app.source, &first);
                app.enter_workspace(Operation::Remux);
                Operation::Remux
            } else {
                Operation::AudioExtract
            };
            let pending = request(&mut app.source, &second);
            let (sender, receiver) = mpsc::channel();
            app.source.attach_inspection(pending, receiver);
            if queue {
                assert!(app.enter_queue());
            }
            if settings {
                assert!(app.enter_settings());
            }
            sender.send(Ok(media(&second))).unwrap();
            assert!(app.poll_background(|| panic!("navigation must not launch jobs")));
            let origin = ShellOrigin::SourceWorkspace {
                active_operation: expected,
            };
            assert_eq!(
                app.navigation(),
                if settings {
                    NavigationState::Settings {
                        origin: if queue {
                            SettingsOrigin::Queue(origin)
                        } else {
                            SettingsOrigin::Shell(origin)
                        },
                    }
                } else {
                    NavigationState::Queue { origin }
                }
            );
            if settings {
                app.return_from_settings();
            }
            if queue {
                assert_eq!(app.queue_origin(), Some(origin));
                app.return_from_queue();
            }
            assert_eq!(app.active_operation(), Some(expected));
            assert_eq!(app.source.current().unwrap().path, second);
            let id = app.source.session_id();
            for operation in Operation::ALL {
                app.select_operation(operation);
                assert_eq!(app.active_operation(), Some(operation));
                assert_eq!(app.source.session_id(), id);
                assert_eq!(app.source.current().unwrap().path, second);
            }
        }
    }
}

#[test]
fn queue_add_files_reusing_source_keeps_queue_and_original_operation() {
    use crate::app::{
        NavigationState, Operation, QueueAction, ShellOrigin, dialogs::InputDialogOrigin,
        queue::QueueEffect,
    };
    let fixture = Fixture::new();
    let source = fixture.file("retained.mkv");
    let mut app = ready_application(&fixture);
    accept(&mut app.source, &source);
    app.enter_workspace(Operation::Remux);
    let session = app.source.session_id();
    assert!(app.enter_queue());
    assert!(app.can_accept_source_paths());
    assert!(matches!(
        app.queue_action(QueueAction::AddFiles, || panic!(
            "Add files must not launch queue work"
        )),
        QueueEffect::AddFiles
    ));
    let origin = InputDialogOrigin::capture(&app);
    app.accept_source_paths(origin, vec![source.clone()], || {
        panic!("unchanged source must not probe")
    });
    assert_eq!(
        app.navigation(),
        NavigationState::Queue {
            origin: ShellOrigin::SourceWorkspace {
                active_operation: Operation::Remux
            }
        }
    );
    assert_eq!(app.source.session_id(), session);
    assert!(!app.source.is_inspecting());
    app.return_from_queue();
    assert_eq!(app.active_operation(), Some(Operation::Remux));
    assert_eq!(app.source.current().unwrap().path, source);
}

#[test]
fn new_source_seeds_defaults_without_rewriting_retained_drafts_or_queued_requests() {
    use crate::{
        app::{Operation, queue::QueueSubmission},
        audio_mix::model::{OutputContainer, TrackGain, TrackPolicy},
        queue::QueuedOperation,
    };
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut app = ready_application(&fixture);
    app.settings.operations.audio_mix.track_policy = TrackPolicy::First;
    app.settings.operations.audio_mix.gain = TrackGain::from_tenths_db(-35);
    app.settings.operations.audio_mix.container = OutputContainer::Mkv;
    let seed = app.settings.operations;
    let Some(MediaLoadStart::Probe(pending)) = app.source.begin_load(&first, seed, None) else {
        panic!("expected new source")
    };
    app.settings.operations = Default::default();
    let probed = |path: &Path| {
        parse_ffprobe_json(
            path,
            include_bytes!("../../../tests/fixtures/ffprobe/multiple_audio.json"),
        )
        .unwrap()
    };
    assert_eq!(
        app.source.complete_probe(pending, Ok(probed(&first))),
        SourceSettlement::Published
    );
    app.source_published();
    let session = app.source.session_id().unwrap();
    let original = app
        .source
        .audio_mix
        .as_ref()
        .unwrap()
        .request(app.source.current().unwrap());
    assert_eq!(original.selected_tracks.len(), 1);
    assert_eq!(original.selected_tracks[0].gain, seed.audio_mix.gain);
    assert_eq!(original.container, OutputContainer::Mkv);
    assert!(app.submit_operation(
        Operation::AudioMix,
        session,
        QueueSubmission::AddToQueue,
        || panic!("stopped queue must not launch")
    ));
    assert_eq!(
        app.source
            .begin_load(&first, app.settings.operations, app.settings.output_seed()),
        Some(MediaLoadStart::Reused)
    );
    assert_eq!(
        app.source
            .audio_mix
            .as_ref()
            .unwrap()
            .request(app.source.current().unwrap()),
        original
    );
    let Some(MediaLoadStart::Probe(pending)) =
        app.source
            .begin_load(&second, app.settings.operations, app.settings.output_seed())
    else {
        panic!("expected replacement source")
    };
    assert_eq!(
        app.source.complete_probe(pending, Ok(probed(&second))),
        SourceSettlement::Published
    );
    let draft = app.source.audio_mix.as_ref().unwrap();
    assert_eq!(draft.selected_count(), 3);
    assert_eq!(draft.container(), OutputContainer::Mp4);
    assert_eq!(
        app.queue.scheduler().jobs()[0].operation(),
        &QueuedOperation::AudioMix(original)
    );
}

#[test]
fn upscale_source_snapshots_preferences_and_reuses_existing_draft() {
    use crate::upscale::model::{CpuQuality, UpscaleTarget, VideoCodec, VideoEncoderSelection};
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut app = ready_application(&fixture);
    let mut seed = app.settings.operations;
    seed.upscale.target = UpscaleTarget::Uhd8k;
    seed.upscale.codec = VideoCodec::H265;
    seed.upscale
        .encoder_settings
        .set_selection(VideoEncoderSelection::Cpu);
    seed.upscale
        .encoder_settings
        .set_cpu_quality(VideoCodec::H265, CpuQuality::new(25).unwrap());
    let Some(MediaLoadStart::Probe(pending)) = app.source.begin_load(&first, seed, None) else {
        panic!("expected new source")
    };
    assert_eq!(
        app.source.complete_probe(pending, Ok(media(&first))),
        SourceSettlement::Published
    );
    let draft = app.source.upscale.as_ref().unwrap().clone();
    assert_eq!(draft.target(), seed.upscale.target);
    assert_eq!(draft.codec(), seed.upscale.codec);
    assert_eq!(*draft.encoder_settings(), seed.upscale.encoder_settings);
    assert_eq!(
        app.source.begin_load(&first, Default::default(), None),
        Some(MediaLoadStart::Reused)
    );
    assert_eq!(app.source.upscale.as_ref(), Some(&draft));
    let Some(MediaLoadStart::Probe(pending)) =
        app.source.begin_load(&second, Default::default(), None)
    else {
        panic!("expected new source")
    };
    assert_eq!(
        app.source.complete_probe(pending, Ok(media(&second))),
        SourceSettlement::Published
    );
    assert_eq!(
        app.source.upscale.as_ref().unwrap().target(),
        UpscaleTarget::Uhd4k
    );
}

#[test]
fn remux_and_extract_seed_new_sources_without_reseeding_retained_drafts() {
    use crate::{audio_extract::model::AudioExtractFormat, media::container::MediaContainer};
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut owner = SourceSession::default();
    let mut seed = crate::settings::operations::OperationDefaults::default();
    seed.remux.container = MediaContainer::Mp4;
    seed.audio_extract.format = AudioExtractFormat::Flac;
    let Some(MediaLoadStart::Probe(pending)) = owner.begin_load(&first, seed, None) else {
        panic!("expected new source")
    };
    let first_media = parse_ffprobe_json(
        &first,
        include_bytes!("../../../tests/fixtures/ffprobe/multiple_audio.json"),
    )
    .unwrap();
    assert_eq!(
        owner.complete_probe(pending, Ok(first_media)),
        SourceSettlement::Published
    );
    let remux = owner.remux.as_ref().unwrap().clone();
    let extract = owner.audio_extract.as_ref().unwrap().clone();
    assert_eq!(remux.container(), MediaContainer::Mp4);
    assert_eq!(remux.output_path().extension().unwrap(), "mp4");
    assert_eq!(extract.format(), AudioExtractFormat::Flac);
    assert_eq!(extract.selected_stream_index(), Some(1));
    assert_eq!(extract.output_path().extension().unwrap(), "flac");
    assert_eq!(
        owner.begin_load(&first, Default::default(), None),
        Some(MediaLoadStart::Reused)
    );
    assert_eq!(owner.remux.as_ref(), Some(&remux));
    assert_eq!(owner.audio_extract.as_ref(), Some(&extract));
    let Some(MediaLoadStart::Probe(pending)) = owner.begin_load(&second, Default::default(), None)
    else {
        panic!("expected replacement")
    };
    let second_media = parse_ffprobe_json(
        &second,
        include_bytes!("../../../tests/fixtures/ffprobe/one_audio.json"),
    )
    .unwrap();
    assert_eq!(
        owner.complete_probe(pending, Ok(second_media)),
        SourceSettlement::Published
    );
    assert_eq!(
        owner.remux.as_ref().unwrap().container(),
        MediaContainer::Matroska
    );
    assert_eq!(
        owner.audio_extract.as_ref().unwrap().format(),
        AudioExtractFormat::Original
    );
    assert_eq!(
        owner
            .audio_extract
            .as_ref()
            .unwrap()
            .selected_stream_index(),
        Some(2)
    );
}

#[test]
fn frame_capture_defaults_seed_new_sources_but_not_retained_drafts() {
    use crate::frame_capture::{
        frame_index::FrameStep,
        model::{FrameCaptureFormat, FrameTimestamp},
    };
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut owner = SourceSession::default();
    let mut seed = crate::settings::operations::OperationDefaults::default();
    seed.frame_capture.format = FrameCaptureFormat::Jpeg;
    seed.frame_capture.step = FrameStep::Five;
    let Some(MediaLoadStart::Probe(pending)) = owner.begin_load(&first, seed, None) else {
        panic!("expected new source")
    };
    assert_eq!(
        owner.complete_probe(pending, Ok(media(&first))),
        SourceSettlement::Published
    );
    let draft = &owner.frame_capture.as_ref().unwrap().selection;
    assert_eq!(draft.format(), FrameCaptureFormat::Jpeg);
    assert_eq!(draft.step(), FrameStep::Five);
    assert_eq!(draft.output_path().extension().unwrap(), "jpg");
    assert_eq!(
        draft.displayed_position().display_timestamp(),
        FrameTimestamp::ZERO
    );
    owner
        .frame_capture
        .as_mut()
        .unwrap()
        .selection
        .set_step(FrameStep::Two);
    let retained = owner.frame_capture.as_ref().unwrap().selection.clone();
    assert_eq!(
        owner.begin_load(&first, Default::default(), None),
        Some(MediaLoadStart::Reused)
    );
    assert_eq!(owner.frame_capture.as_ref().unwrap().selection, retained);
    accept(&mut owner, &second);
    let draft = &owner.frame_capture.as_ref().unwrap().selection;
    assert_eq!(draft.format(), FrameCaptureFormat::Png);
    assert_eq!(draft.step(), FrameStep::One);
}

#[test]
fn output_defaults_seed_all_drafts_without_customizing_names_or_reseeding_retained_work() {
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let output = fixture.0.join("exports");
    fs::create_dir(&output).unwrap();
    let mut app = crate::app::Application::default();
    assert!(app.settings.choose_output_directory(output.clone()));
    let Some(MediaLoadStart::Probe(pending)) =
        app.source
            .begin_load(&first, app.settings.operations, app.settings.output_seed())
    else {
        panic!("expected probe");
    };
    app.settings.reset_operation_defaults();
    assert_eq!(
        app.source.complete_probe(pending, Ok(media(&first))),
        SourceSettlement::Published
    );
    let owner = &mut app.source;
    let paths = [
        owner.audio_mix.as_ref().unwrap().output_path(),
        owner.upscale.as_ref().unwrap().output_path(),
        owner.remux.as_ref().unwrap().output_path(),
        owner.audio_extract.as_ref().unwrap().output_path(),
        owner.frame_capture.as_ref().unwrap().output_path(),
    ];
    assert!(
        paths
            .iter()
            .all(|path| path.parent() == Some(output.as_path()))
    );
    assert!(!owner.upscale.as_ref().unwrap().output_is_customized());
    assert!(!owner.frame_capture.as_ref().unwrap().output_is_customized());
    assert_eq!(
        owner.begin_load(&first, Default::default(), None),
        Some(MediaLoadStart::Reused)
    );
    assert_eq!(owner.remux.as_ref().unwrap().output_directory(), output);
    accept(owner, &second);
    assert_eq!(owner.remux.as_ref().unwrap().output_directory(), fixture.0);
}

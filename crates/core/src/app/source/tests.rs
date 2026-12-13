use super::*;
use ::media::media::{intake::SourceIdentity, probe::parse_ffprobe_json, tools::MediaTools};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use std::{io, path::Path};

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
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap()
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
fn unready_queue_entry_never_falls_back_to_a_retained_source_editor() {
    use crate::app::{Operation, queue::entries::EntrySeed};

    let fixture = Fixture::new();
    let retained_path = fixture.file("retained.mkv");
    let pending_path = fixture.file("pending.mkv");
    let mut app = ready_application(&fixture);
    app.open_test_source(
        SourceIdentity::read(&retained_path).unwrap(),
        media(&retained_path),
        Operation::AudioMix,
    );
    let entry = app
        .queue
        .entries
        .import(
            pending_path,
            EntrySeed {
                session_id: app.session_ids.allocate(),
                operation: Operation::AudioMix,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    app.source_entry = Some(entry);
    let session = app.source_workspace_session_id().unwrap();

    for operation in Operation::ALL {
        app.show_workspace(operation);
        assert!(app.source_workspace_media().is_none());
        let contexts = [
            app.audio_mix_context()
                .map(|(id, media, _)| (id, media.is_none())),
            app.audio_extract_context()
                .map(|(id, media, _)| (id, media.is_none())),
            app.remux_context()
                .map(|(id, media, _)| (id, media.is_none())),
            app.upscale_context()
                .map(|(id, media, _)| (id, media.is_none())),
        ];
        assert_eq!(
            contexts.into_iter().flatten().collect::<Vec<_>>(),
            if operation == Operation::FrameCapture {
                vec![]
            } else {
                vec![(session, true)]
            }
        );
        assert!(app.frame_context().is_none());
    }

    assert!(
        app.queue
            .entries
            .settle(entry, Err("inspection failed".to_owned()))
    );
    for operation in Operation::ALL {
        app.show_workspace(operation);
        assert!(app.source_workspace_media().is_none());
        let contexts = [
            app.audio_mix_context()
                .map(|(id, media, _)| (id, media.is_none())),
            app.audio_extract_context()
                .map(|(id, media, _)| (id, media.is_none())),
            app.remux_context()
                .map(|(id, media, _)| (id, media.is_none())),
            app.upscale_context()
                .map(|(id, media, _)| (id, media.is_none())),
        ];
        assert_eq!(
            contexts.into_iter().flatten().collect::<Vec<_>>(),
            if operation == Operation::FrameCapture {
                vec![]
            } else {
                vec![(session, true)]
            }
        );
        assert!(app.frame_context().is_none());
    }
}

#[test]
fn source_workspace_operation_uses_the_pending_queue_entry_seed() {
    use crate::app::{Application, Operation, queue::entries::EntrySeed};

    let fixture = Fixture::new();
    let current_path = fixture.file("current.mkv");
    let mut app = Application::default();
    let session_id = app.session_ids.allocate();
    let current = app
        .queue
        .entries
        .import(
            current_path,
            EntrySeed {
                session_id,
                operation: Operation::FrameCapture,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    app.source_entry = Some(current);
    app.show_workspace(Operation::FrameCapture);

    assert!(app.source_workspace_editor().is_none());
    assert_eq!(app.source_workspace_operation(), Operation::FrameCapture);
}

#[test]
fn replacement_opens_immediately_and_preserves_original_draft_across_overlays() {
    use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
    use crate::app::{NavigationState, Operation, ShellOrigin, dialogs::InputDialogOrigin};
    use ::media::media::batch::BatchInspectedMedia;

    let fixture = Fixture::new();
    let original = fixture.file("original.mkv");
    let replacement = fixture.file("replacement.mkv");
    let mut app = ready_application(&fixture);
    let original_id = app.open_test_source(
        SourceIdentity::read(&original).unwrap(),
        media(&original),
        Operation::Remux,
    );
    app.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Discovering);
    app.accept_source_paths(
        InputDialogOrigin::capture(&app),
        vec![replacement.clone()],
        || {},
    );
    let entry = app.source_workspace_entry_id().unwrap();
    let session = app.source_workspace_session_id().unwrap();
    assert_ne!(entry, original_id);
    assert_eq!(app.source_workspace_path(), Some(replacement.as_path()));
    assert!(app.source_workspace_is_inspecting());
    assert!(app.source_workspace_media().is_none());
    assert_eq!(app.active_operation(), Some(Operation::Remux));

    assert!(app.enter_settings());
    assert!(app.queue.entries.settle(
        entry,
        Ok(BatchInspectedMedia {
            source_identity: SourceIdentity::read(&replacement).unwrap(),
            media: media(&replacement),
        })
    ));
    assert!(matches!(app.navigation(), NavigationState::Settings { .. }));
    app.return_from_settings();
    assert_eq!(app.source_workspace_session_id(), Some(session));
    assert_eq!(app.source_workspace_media().unwrap().path, replacement);
    assert_eq!(
        app.queue.entry_editor(original_id).unwrap().media.path,
        original
    );

    assert!(app.enter_queue());
    assert_eq!(
        app.navigation(),
        NavigationState::Queue {
            origin: ShellOrigin::SourceWorkspace {
                active_operation: Operation::Remux
            },
        }
    );
    app.return_from_queue();
    assert_eq!(app.source_workspace_entry_id(), Some(entry));
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn alias_merge_retains_existing_session_and_updates_temporary_route() {
    use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
    use crate::app::{
        NavigationState, Operation, SettingsOrigin, ShellOrigin, dialogs::InputDialogOrigin,
    };
    let fixture = Fixture::new();
    let original = fixture.file("original.mkv");
    let alias = fixture.0.join(".").join("original.mkv");
    let mut app = ready_application(&fixture);
    let original_id = app.open_test_source(
        SourceIdentity::read(&original).unwrap(),
        media(&original),
        Operation::AudioExtract,
    );
    let original_session = app.source_workspace_session_id().unwrap();
    let output = fixture.0.join("custom.mka");
    app.queue
        .entry_editor_mut(original_id)
        .unwrap()
        .audio_extract
        .set_custom_output_path(output.clone());

    app.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Discovering);
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![alias.clone()], || {});
    let provisional = app.source_workspace_entry_id().unwrap();
    assert_ne!(provisional, original_id);
    assert!(app.enter_settings());
    assert!(app.queue.entries.merge_inspection(
        provisional,
        original_id.get(),
        &SourceIdentity::read(&alias).unwrap(),
        None,
    ));
    assert!(app.reconcile_source_merges());
    assert_eq!(
        app.navigation(),
        NavigationState::Settings {
            origin: SettingsOrigin::Shell(ShellOrigin::SourceWorkspace {
                active_operation: Operation::AudioExtract
            }),
        }
    );
    app.return_from_settings();
    assert_eq!(app.source_workspace_entry_id(), Some(original_id));
    assert_eq!(app.source_workspace_session_id(), Some(original_session));
    assert_eq!(
        app.queue
            .entry_editor(original_id)
            .unwrap()
            .audio_extract
            .output_path(),
        output
    );
    assert_eq!(app.queue.pending_entry_count(), 1);
}

#[test]
fn multiple_external_paths_open_queue_in_order_and_restore_previous_source_on_back() {
    use crate::app::{NavigationState, Operation, ShellOrigin, dialogs::InputDialogOrigin};
    let fixture = Fixture::new();
    let original = fixture.file("accepted.mkv");
    let paths = vec![fixture.file("first.mkv"), fixture.file("second.mp4")];
    let mut app = ready_application(&fixture);
    let original_id = app.open_test_source(
        SourceIdentity::read(&original).unwrap(),
        media(&original),
        Operation::AudioExtract,
    );
    let id = app
        .source_workspace_editor()
        .map(|editor| editor.session_id);
    app.accept_source_paths(InputDialogOrigin::capture(&app), paths.clone(), || {});
    let origin = ShellOrigin::SourceWorkspace {
        active_operation: Operation::AudioExtract,
    };
    assert_eq!(app.navigation(), NavigationState::Queue { origin });
    assert_eq!(app.queue.pending_entry_count(), 3);
    assert_eq!(
        app.queue
            .pending_entry_rows(None)
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>(),
        vec!["accepted.mkv", "first.mkv", "second.mp4"]
    );
    // Queue imports can continue while their independent inspections are pending.
    assert!(app.can_accept_source_paths());
    app.return_from_queue();
    assert_eq!(app.active_operation(), Some(Operation::AudioExtract));
    assert_eq!(app.source_workspace_media().unwrap().path, original);
    assert_eq!(app.source_entry, Some(original_id));
    assert_eq!(
        app.source_workspace_editor()
            .map(|editor| editor.session_id),
        id
    );
    assert_eq!(app.queue.pending_entry_count(), 3);
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn missing_selection_is_acknowledged_before_inspection_and_can_retry_in_place() {
    use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
    use crate::app::{Operation, dialogs::InputDialogOrigin};
    let fixture = Fixture::new();
    let missing = fixture.0.join("missing.mkv");
    let mut app = ready_application(&fixture);
    app.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Discovering);
    let origin = InputDialogOrigin::capture(&app);
    let no_probe = || panic!("discovery has not provided tools");
    app.accept_source_paths(origin, vec![], no_probe);
    assert!(app.source_workspace_path().is_none());
    app.accept_source_paths(origin, vec![missing.clone()], no_probe);
    let id = app.source_workspace_entry_id().unwrap();
    let session = app.source_workspace_session_id().unwrap();
    assert_eq!(app.source_workspace_path(), Some(missing.as_path()));
    assert!(app.source_workspace_is_inspecting());
    assert!(app.source_workspace_media().is_none());
    assert_eq!(app.queue.pending_entry_count(), 1);
    if app.active_operation() != Some(Operation::AudioExtract) {
        assert!(app.select_operation(Operation::AudioExtract));
    }
    let draft = app.audio_extract_draft_mut(session).unwrap().1;
    draft.set_format(::media::audio_extract::model::AudioExtractFormat::Flac);
    draft.set_output_filename_stem("retry-name".into());

    assert!(
        app.queue
            .entries
            .settle(id, Err("The selected file no longer exists.".into()))
    );
    assert!(app.source_workspace_error().is_some());
    assert!(!app.source_workspace_is_inspecting());
    assert_eq!(
        app.audio_extract_context()
            .unwrap()
            .2
            .output_filename_stem(),
        "retry-name"
    );
    app.accept_source_paths(
        InputDialogOrigin::capture(&app),
        vec![missing.clone()],
        no_probe,
    );
    assert_eq!(app.source_workspace_entry_id(), Some(id));
    assert_eq!(app.source_workspace_session_id(), Some(session));
    assert_eq!(app.queue.pending_entry_count(), 1);
    assert!(app.source_workspace_is_inspecting());
    assert!(app.source_workspace_error().is_none());
    assert_eq!(
        app.audio_extract_context()
            .unwrap()
            .2
            .output_filename_stem(),
        "retry-name"
    );
    fs::write(&missing, b"recovered source").unwrap();
    assert!(app.queue.entries.settle(
        id,
        Ok(::media::media::batch::BatchInspectedMedia {
            source_identity: SourceIdentity::read(&missing).unwrap(),
            media: media(&missing),
        })
    ));
    let (_, metadata, draft) = app.audio_extract_context().unwrap();
    assert!(metadata.is_some());
    assert_eq!(
        draft.format(),
        ::media::audio_extract::model::AudioExtractFormat::Flac
    );
    assert_eq!(draft.output_filename_stem(), "retry-name");
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn provisional_operation_edits_survive_metadata_and_preserve_readiness() {
    use crate::app::{
        Operation,
        audio_mix::MixerAction,
        dialogs::{DialogOutcome, DialogTarget, FileDialogCompletion, InputDialogOrigin},
        queue::entries::EntrySeed,
    };
    use ::media::{
        audio_extract::model::AudioExtractFormat,
        audio_mix::model::{LoudnessTargets, OutputContainer},
        media::{batch::BatchInspectedMedia, container::MediaContainer},
        remux::validation::RemuxValidationError,
        upscale::model::{
            CpuQuality, EncoderQuality, UpscaleTarget, VideoCodec, VideoEncoderSelection,
        },
    };
    let fixture = Fixture::new();
    let source = fixture.file("source.mkv");
    let preferred = fixture.0.join("preferred");
    let custom = fixture.0.join("custom");
    fs::create_dir(&preferred).unwrap();
    fs::create_dir(&custom).unwrap();
    let mut app = ready_application(&fixture);
    let session = app.session_ids.allocate();
    let entry = app
        .queue
        .entries
        .import(
            source.clone(),
            EntrySeed {
                session_id: session,
                operation: Operation::AudioMix,
                defaults: app.settings.operations,
                output_directory: Some(preferred.clone()),
            },
        )
        .unwrap();
    app.source_entry = Some(entry);
    app.show_workspace(Operation::AudioMix);
    let targets = LoudnessTargets::from_tenths(-180, -15, 90);
    assert!(app.edit_audio_mix(session, MixerAction::Container(OutputContainer::Mkv)));
    assert!(app.edit_audio_mix(session, MixerAction::Normalize(true)));
    assert!(app.edit_audio_mix(session, MixerAction::Targets(targets)));
    assert!(!app.edit_audio_mix(session, MixerAction::Toggle(8)));
    let mix_output = custom.join("mixed.mkv");
    app.audio_mix_draft_mut(session)
        .unwrap()
        .1
        .set_custom_output_path(mix_output.clone());
    assert!(app.audio_mix_validation().is_none());
    assert!(app.select_operation(Operation::AudioExtract));
    let (_, draft) = app.audio_extract_draft_mut(session).unwrap();
    draft.set_format(AudioExtractFormat::Flac);
    draft.set_output_filename_stem("extracted".into());
    assert_eq!(draft.selected_stream_index(), None);
    let stale = InputDialogOrigin::capture(&app);
    assert!(app.select_operation(Operation::Remux));
    app.settle_native_dialog(
        stale,
        FileDialogCompletion {
            target: DialogTarget::AudioExtractOutput {
                session_id: session,
            },
            outcome: DialogOutcome::Selected(custom.join("stale.flac")),
        },
        || {},
    );
    let draft = app.remux_draft_mut(session).unwrap();
    draft.set_container(MediaContainer::Mp4);
    draft.set_output_filename_stem("remuxed".into());
    assert!(app.select_operation(Operation::VideoUpscale));
    assert!(app.select_upscale_target(session, UpscaleTarget::Uhd8k));
    assert!(app.select_upscale_codec(session, VideoCodec::H265));
    assert!(app.select_upscale_encoder(session, VideoEncoderSelection::Cpu));
    let quality = CpuQuality::new(22).unwrap();
    assert!(app.set_upscale_quality(session, VideoCodec::H265, EncoderQuality::Cpu(quality)));
    assert!(!app.set_upscale_quality(session, VideoCodec::H264, EncoderQuality::Cpu(quality)));
    assert!(!app.select_upscale_target(
        session,
        UpscaleTarget::Custom {
            max_width: 4000,
            max_height: 2000
        }
    ));
    let upscale_output = custom.join("upscaled.mp4");
    app.upscale_draft_mut(session)
        .unwrap()
        .1
        .set_custom_output_path(upscale_output.clone());
    assert!(app.select_operation(Operation::FrameCapture));
    assert!(app.frame_context().is_none());
    assert!(app.select_operation(Operation::AudioExtract));
    let origin = InputDialogOrigin::capture(&app);
    assert!(app.start_blocker().is_some());
    let row = &app.queue.pending_entry_rows(None)[0];
    assert!(row.editable && !row.duplicable);
    let inspected = media(&source);
    let first_audio = inspected.audio_streams.first().unwrap().stream_index;
    assert!(app.queue.entries.settle(
        entry,
        Ok(BatchInspectedMedia {
            source_identity: SourceIdentity::read(&source).unwrap(),
            media: inspected
        })
    ));
    assert_eq!(app.source_workspace_session_id(), Some(session));
    let (_, metadata, draft) = app.audio_extract_context().unwrap();
    assert!(metadata.is_some());
    assert_eq!(draft.format(), AudioExtractFormat::Flac);
    assert_eq!(draft.selected_stream_index(), Some(first_audio));
    assert_eq!(draft.output_path(), preferred.join("extracted.flac"));
    let extract_output = custom.join("picked.flac");
    app.settle_native_dialog(
        origin,
        FileDialogCompletion {
            target: DialogTarget::AudioExtractOutput {
                session_id: session,
            },
            outcome: DialogOutcome::Selected(extract_output.clone()),
        },
        || {},
    );
    assert_eq!(
        app.audio_extract_context().unwrap().2.output_path(),
        extract_output
    );
    assert!(app.select_operation(Operation::AudioMix));
    let (_, metadata, draft) = app.audio_mix_context().unwrap();
    assert!(metadata.is_some());
    assert_eq!(draft.container(), OutputContainer::Mkv);
    assert!(draft.normalization_enabled());
    assert_eq!(draft.normalization_targets(), targets);
    assert_eq!(draft.output_path(), mix_output);
    assert!(draft.selected_count() > 0);
    assert!(app.select_operation(Operation::Remux));
    let (_, metadata, draft) = app.remux_context().unwrap();
    assert_eq!(draft.container(), MediaContainer::Mp4);
    assert_eq!(draft.output_path(), preferred.join("remuxed.mp4"));
    assert!(matches!(
        draft.validation(metadata.unwrap()),
        Err(RemuxValidationError::IncompatibleStream { .. })
    ));
    assert!(app.start_blocker().is_some());
    assert!(app.select_operation(Operation::VideoUpscale));
    let (_, metadata, draft) = app.upscale_context().unwrap();
    assert_eq!(draft.target(), UpscaleTarget::Uhd8k);
    assert_eq!(draft.codec(), VideoCodec::H265);
    assert_eq!(draft.encoder_selection(), VideoEncoderSelection::Cpu);
    assert_eq!(draft.cpu_quality(VideoCodec::H265), quality);
    assert_eq!(draft.output_path(), upscale_output);
    assert!(draft.output_dimensions(metadata.unwrap()).is_some());
    assert!(app.queue.scheduler().jobs().is_empty());
}

#[test]
fn edited_provisional_alias_preserves_both_drafts() {
    use crate::app::{
        Operation,
        dialogs::InputDialogOrigin,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    let fixture = Fixture::new();
    let source = fixture.file("original.mkv");
    let alias = fixture.0.join(".").join("original.mkv");
    let mut app = ready_application(&fixture);
    let original = app.open_test_source(
        SourceIdentity::read(&source).unwrap(),
        media(&source),
        Operation::AudioExtract,
    );
    let original_session = app.source_workspace_session_id().unwrap();
    let original_output = fixture.0.join("original-edit.mka");
    app.audio_extract_draft_mut(original_session)
        .unwrap()
        .1
        .set_custom_output_path(original_output.clone());
    app.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Discovering);
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![alias.clone()], || {});
    let entry = app.source_workspace_entry_id().unwrap();
    let session = app.source_workspace_session_id().unwrap();
    assert_ne!(session, original_session);
    let alias_output = fixture.0.join("alias-edit.mka");
    app.audio_extract_draft_mut(session)
        .unwrap()
        .1
        .set_custom_output_path(alias_output.clone());
    assert!(app.queue.entries.merge_inspection(
        entry,
        original.get(),
        &SourceIdentity::read(&alias).unwrap(),
        None
    ));
    assert!(!app.reconcile_source_merges());
    assert_eq!(app.queue.pending_entry_count(), 2);
    assert_eq!(app.source_workspace_session_id(), Some(session));
    assert_eq!(
        app.audio_extract_context().unwrap().2.output_path(),
        alias_output
    );
    assert_eq!(
        app.queue
            .entry_editor(original)
            .unwrap()
            .audio_extract
            .output_path(),
        original_output
    );
}

#[test]
fn pending_source_switch_keeps_edits_and_rejects_previous_dialog() {
    use crate::app::{
        Operation,
        dialogs::{DialogOutcome, DialogTarget, FileDialogCompletion, InputDialogOrigin},
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    let fixture = Fixture::new();
    let first = fixture.file("first.mkv");
    let second = fixture.file("second.mkv");
    let mut app = ready_application(&fixture);
    app.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Discovering);
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![first.clone()], || {});
    if app.active_operation() != Some(Operation::AudioExtract) {
        assert!(app.select_operation(Operation::AudioExtract));
    }
    let first_id = app.source_workspace_entry_id().unwrap();
    let first_session = app.source_workspace_session_id().unwrap();
    app.audio_extract_draft_mut(first_session)
        .unwrap()
        .1
        .set_output_filename_stem("first-edit".into());
    let stale = InputDialogOrigin::capture(&app);
    app.accept_source_paths(
        InputDialogOrigin::capture(&app),
        vec![second.clone()],
        || {},
    );
    let second_id = app.source_workspace_entry_id().unwrap();
    let second_session = app.source_workspace_session_id().unwrap();
    assert_ne!(first_session, second_session);
    app.audio_extract_draft_mut(second_session)
        .unwrap()
        .1
        .set_output_filename_stem("second-edit".into());
    app.settle_native_dialog(
        stale,
        FileDialogCompletion {
            target: DialogTarget::AudioExtractOutput {
                session_id: first_session,
            },
            outcome: DialogOutcome::Selected(fixture.0.join("stale.mka")),
        },
        || {},
    );
    assert!(app.audio_extract_draft_mut(first_session).is_none());
    assert!(app.enter_queue());
    assert!(app.open_queue_entry(first_id));
    assert_eq!(
        app.audio_extract_context()
            .unwrap()
            .2
            .output_filename_stem(),
        "first-edit"
    );
    for (id, path) in [(second_id, second), (first_id, first)] {
        assert!(app.queue.entries.settle(
            id,
            Ok(::media::media::batch::BatchInspectedMedia {
                source_identity: SourceIdentity::read(&path).unwrap(),
                media: media(&path)
            })
        ));
    }
    assert_eq!(
        app.audio_extract_context()
            .unwrap()
            .2
            .output_filename_stem(),
        "first-edit"
    );
    app.close_source();
    assert!(app.open_queue_entry(second_id));
    assert_eq!(
        app.audio_extract_context()
            .unwrap()
            .2
            .output_filename_stem(),
        "second-edit"
    );
    assert!(app.queue.scheduler().jobs().is_empty());
}

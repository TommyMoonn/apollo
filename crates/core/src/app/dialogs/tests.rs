use super::*;
use ::media::media::{model::MediaFile, probe::parse_ffprobe_json};

fn media() -> MediaFile {
    parse_ffprobe_json(
        Path::new("media/recording.mkv"),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ffprobe/complete_inventory.json"
        )),
    )
    .unwrap()
}

fn assert_request(
    draft: OutputDraft<'_>,
    target: DialogTarget,
    format: OutputFormat,
    file_name: &str,
) {
    let FileDialogRequest::SaveOutput {
        target: actual,
        options,
    } = draft.request(7)
    else {
        panic!("expected save request");
    };
    assert_eq!(actual, target);
    assert_eq!(options.initial_directory, Some(PathBuf::from("media")));
    assert_eq!(options.file_name, file_name);
    assert_eq!(options.format, format);
}

#[test]
fn audio_mix_and_remux_save_requests_follow_container() {
    let media = media();
    let mut mix = AudioMixDraft::new(&media);
    let mix_target = DialogTarget::AudioMixOutput { session_id: 7 };
    assert_request(
        OutputDraft::AudioMix(&mix),
        mix_target,
        OutputFormat::Mp4,
        "recording-mixed.mp4",
    );
    mix.set_container(OutputContainer::Mkv);
    assert_request(
        OutputDraft::AudioMix(&mix),
        mix_target,
        OutputFormat::Mkv,
        "recording-mixed.mkv",
    );
    let mut remux = RemuxDraft::new(&media);
    let remux_target = DialogTarget::RemuxOutput { session_id: 7 };
    assert_request(
        OutputDraft::Remux(&remux),
        remux_target,
        OutputFormat::Mkv,
        "recording-remuxed.mkv",
    );
    remux.set_container(MediaContainer::Mp4);
    assert_request(
        OutputDraft::Remux(&remux),
        remux_target,
        OutputFormat::Mp4,
        "recording-remuxed.mp4",
    );
}

#[test]
fn extraction_and_capture_save_requests_follow_format() {
    let media = media();
    let mut audio = AudioExtractDraft::new(&media);
    for (format, filter, file) in [
        (
            AudioExtractFormat::Original,
            OutputFormat::Mka,
            "recording-audio.mka",
        ),
        (
            AudioExtractFormat::Aac,
            OutputFormat::M4a,
            "recording-audio.m4a",
        ),
        (
            AudioExtractFormat::Flac,
            OutputFormat::Flac,
            "recording-audio.flac",
        ),
    ] {
        audio.set_format(format);
        assert_request(
            OutputDraft::AudioExtract(&audio),
            DialogTarget::AudioExtractOutput { session_id: 7 },
            filter,
            file,
        );
    }
    let mut frame = FrameCaptureDraft::new(&media);
    for (format, filter, file) in [
        (
            FrameCaptureFormat::Png,
            OutputFormat::Png,
            "recording-frame-00-00-00-000.png",
        ),
        (
            FrameCaptureFormat::Jpeg,
            OutputFormat::Jpeg,
            "recording-frame-00-00-00-000.jpg",
        ),
    ] {
        frame.set_format(format);
        assert_request(
            OutputDraft::FrameCapture(&frame),
            DialogTarget::FrameCaptureOutput { session_id: 7 },
            filter,
            file,
        );
    }
}

#[test]
fn upscale_save_request_preserves_custom_directory_and_authoritative_extension() {
    let mut draft = UpscaleDraft::new(&media());
    draft.set_custom_output_path(PathBuf::from("chosen/output.mkv"));
    let FileDialogRequest::SaveOutput { target, options } = OutputDraft::Upscale(&draft).request(7)
    else {
        panic!("expected save request");
    };
    assert_eq!(target, DialogTarget::UpscaleOutput { session_id: 7 });
    assert_eq!(options.initial_directory, Some(PathBuf::from("chosen")));
    assert_eq!(options.file_name, "output.mp4");
    assert_eq!(options.format, OutputFormat::Mp4);
}

#[test]
fn native_input_results_preserve_the_accepted_source_and_directory_on_cancel_failure_or_stale() {
    use crate::app::{
        ShellOrigin,
        discovery::{MediaToolsDiscovery, MediaToolsState},
    };
    use ::media::media::{error::MediaErrorKind, intake::SourceIdentity, tools::MediaTools};
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source file.mkv");
    std::fs::write(&source, b"fixture").unwrap();
    let probe = root.path().join("ffprobe");
    std::fs::write(&probe, b"retained probe fixture; must not execute").unwrap();
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "missing-ffmpeg",
            &probe,
        ))),
        ..Application::default()
    };
    let mut retained = media();
    retained.path = source.clone();
    let entry = app.open_test_source(
        SourceIdentity::read(&source).unwrap(),
        retained,
        Operation::Remux,
    );
    app.queue
        .entries
        .record_probe_identity(entry, Some(SourceIdentity::read(&probe).unwrap()));
    let session = app
        .source_workspace_editor()
        .map(|editor| editor.session_id);
    let origin = InputDialogOrigin::capture(&app);
    let (wake, notified) = std::sync::mpsc::channel();
    let complete = |app: &mut Application, outcome| {
        let wake = wake.clone();
        app.settle_native_dialog(
            origin,
            FileDialogCompletion {
                target: DialogTarget::SourceInput,
                outcome,
            },
            move || {
                let _ = wake.send(());
            },
        )
    };
    complete(&mut app, DialogOutcome::Cancelled);
    assert_eq!(
        app.source_workspace_editor()
            .map(|editor| editor.session_id),
        session
    );
    assert!(app.settings.source_directory().is_none());
    complete(&mut app, DialogOutcome::Failed("picker error".into()));
    assert_eq!(
        app.source_error.as_ref().unwrap().kind(),
        MediaErrorKind::FilePickerUnavailable
    );
    assert_eq!(
        app.source_workspace_editor()
            .map(|editor| editor.session_id),
        session
    );
    assert!(app.settings.source_directory().is_none());
    // Re-selecting the unchanged source must reuse its inspection, rather than launching another probe.
    complete(&mut app, DialogOutcome::SelectedMany(vec![source.clone()]));
    while app.queue.is_inspecting() {
        notified
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        app.poll_background(Default::default);
    }
    assert_eq!(
        app.source_workspace_editor()
            .map(|editor| editor.session_id),
        session
    );
    assert_eq!(app.source_workspace_media().unwrap().path, source);
    assert!(!app.source_workspace_is_inspecting());
    assert!(app.source_error.as_ref().is_none());
    assert_eq!(
        app.settings.source_directory().as_deref(),
        Some(root.path())
    );
    app.show_queue(ShellOrigin::SourceWorkspace {
        active_operation: Operation::Remux,
    });
    app.return_from_queue();
    let replacement = root.path().join("other");
    std::fs::create_dir(&replacement).unwrap();
    let replacement = replacement.join("stale.mkv");
    complete(&mut app, DialogOutcome::SelectedMany(vec![replacement]));
    assert_eq!(
        app.source_workspace_editor()
            .map(|editor| editor.session_id),
        session
    );
    assert_eq!(
        app.settings.source_directory().as_deref(),
        Some(root.path())
    );
    assert!(app.source_error.as_ref().is_none());
}

#[test]
fn queue_workspace_picker_origin_tracks_the_selected_entry() {
    use crate::app::{ShellOrigin, queue::entries::EntrySeed};
    use ::media::media::{batch::BatchInspectedMedia, intake::SourceIdentity};

    let root = tempfile::tempdir().unwrap();
    let first_path = root.path().join("first.mkv");
    let second_path = root.path().join("second.mkv");
    for path in [&first_path, &second_path] {
        std::fs::write(path, b"fixture").unwrap();
    }
    let mut app = Application::default();
    assert!(app.enter_queue());

    let first_session = app.session_ids.allocate();
    let first = app
        .queue
        .entries
        .import(
            first_path.clone(),
            EntrySeed {
                session_id: first_session,
                operation: Operation::Remux,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    let mut first_media = media();
    first_media.path = first_path.clone();
    assert!(app.queue.entries.settle(
        first,
        Ok(BatchInspectedMedia {
            source_identity: SourceIdentity::read(&first_path).unwrap(),
            media: first_media,
        }),
    ));
    assert!(app.open_queue_entry(first));

    let origin = InputDialogOrigin::capture(&app);
    assert!(origin.is_current(&app));

    let second_session = app.session_ids.allocate();
    let second = app
        .queue
        .entries
        .import(
            second_path.clone(),
            EntrySeed {
                session_id: second_session,
                operation: Operation::Remux,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    let mut second_media = media();
    second_media.path = second_path.clone();
    assert!(app.queue.entries.settle(
        second,
        Ok(BatchInspectedMedia {
            source_identity: SourceIdentity::read(&second_path).unwrap(),
            media: second_media,
        }),
    ));
    app.source_entry = Some(second);
    assert_eq!(
        app.navigation(),
        crate::app::NavigationState::SourceWorkspace {
            active_operation: Operation::Remux,
        }
    );
    assert!(matches!(
        app.source_entry_return,
        Some(ShellOrigin::NoSource)
    ));
    assert!(!origin.is_current(&app));
}

#[test]
fn queue_origin_single_and_rapid_imports_append_without_leaving_queue() {
    use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
    use ::media::media::tools::MediaTools;

    let root = tempfile::tempdir().unwrap();
    let paths = vec![
        root.path().join("first.mkv"),
        root.path().join("second.mp4"),
    ];
    for path in &paths {
        std::fs::write(path, b"fixture").unwrap();
    }
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "missing-ffmpeg",
            "missing-ffprobe",
        ))),
        ..Application::default()
    };
    assert!(app.enter_queue());

    for path in &paths {
        let origin = InputDialogOrigin::capture(&app);
        app.settle_native_dialog(
            origin,
            FileDialogCompletion {
                target: DialogTarget::SourceInput,
                outcome: DialogOutcome::Selected(path.clone()),
            },
            || {},
        );
        assert!(matches!(
            app.navigation(),
            crate::app::NavigationState::Queue { .. }
        ));
    }

    assert_eq!(app.queue.pending_entry_count(), 2);
    assert_eq!(
        app.queue
            .pending_entry_rows(app.discovery.upscale_capabilities())
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>(),
        vec!["first.mkv", "second.mp4"]
    );
}

#[test]
fn external_drop_consumes_once_and_rejects_retired_or_blocked_contexts() {
    let mut app = Application::default();
    assert!(app.enter_queue());
    let mut drag = ExternalDrop::default();

    assert!(drag.observe(&app, true));
    assert!(drag.is_current(&app));
    assert!(!drag.observe(&app, true));
    assert!(drag.take(&app, true).is_some());
    assert!(drag.take(&app, true).is_none());
    assert!(!drag.is_current(&app));

    assert!(drag.observe(&app, true));
    drag.reset(); // Native exit; no drop can use the departed origin.
    assert!(drag.take(&app, true).is_none());
    assert!(drag.observe(&app, true));
    assert!(app.enter_settings());
    assert!(!drag.is_current(&app));
    assert!(drag.take(&app, true).is_none());

    assert!(drag.observe(&app, false));
    assert!(!drag.observe(&app, true));
    assert!(drag.take(&app, true).is_none());
    assert!(drag.observe(&app, true));
    drag.invalidate(); // Blocking modal or picker opened after drag entry.
    assert!(!drag.observe(&app, true));
    assert!(drag.take(&app, true).is_none());
    assert!(drag.observe(&app, true));
    assert!(drag.take(&app, false).is_none());
}

#[test]
fn native_multi_selection_routes_to_queue_and_preserves_order() {
    use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
    use ::media::media::tools::MediaTools;
    let root = tempfile::tempdir().unwrap();
    let paths = vec![
        root.path().join("nguồn một.mkv"),
        root.path().join("source two.mp4"),
    ];
    for path in &paths {
        std::fs::write(path, b"fixture").unwrap();
    }
    let mut app = Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "missing-ffmpeg",
            "missing-ffprobe",
        ))),
        ..Application::default()
    };
    let origin = InputDialogOrigin::capture(&app);
    app.settle_native_dialog(
        origin,
        FileDialogCompletion {
            target: DialogTarget::SourceInput,
            outcome: DialogOutcome::SelectedMany(paths.clone()),
        },
        || {},
    );
    assert_eq!(
        app.navigation(),
        crate::app::NavigationState::Queue {
            origin: crate::app::ShellOrigin::NoSource,
        }
    );
    assert_eq!(app.queue.pending_entry_count(), 2);
    assert_eq!(
        app.queue
            .pending_entry_rows(app.discovery.upscale_capabilities())
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>(),
        vec!["nguồn một.mkv", "source two.mp4"]
    );
    assert!(app.source_workspace_media().is_none());
    assert_eq!(
        app.settings.source_directory().as_deref(),
        Some(root.path())
    );
}

#[test]
fn native_output_completion_targets_the_original_editor_and_clears_picker_failure_on_success() {
    use ::media::media::intake::SourceIdentity;
    let root = tempfile::tempdir().unwrap();
    let mut app = Application::default();
    let path = root.path().join("source.mkv");
    std::fs::write(&path, b"fixture").unwrap();
    let mut source = media();
    source.path = path.clone();
    app.open_test_source(
        SourceIdentity::read(&path).unwrap(),
        source,
        Operation::Remux,
    );
    let before = app.remux_context().unwrap().2.output_path();
    let origin = InputDialogOrigin::capture(&app);
    let complete = |app: &mut Application, session_id, outcome| {
        app.settle_native_dialog(
            origin,
            FileDialogCompletion {
                target: DialogTarget::RemuxOutput { session_id },
                outcome,
            },
            || {},
        )
    };
    complete(&mut app, 1, DialogOutcome::Cancelled);
    assert_eq!(app.remux_context().unwrap().2.output_path(), before);
    complete(
        &mut app,
        1,
        DialogOutcome::Failed("save picker unavailable".into()),
    );
    assert!(app.operation_action_error.is_some());
    assert_eq!(app.remux_context().unwrap().2.output_path(), before);
    assert!(
        app.settings
            .output_directory(Path::new("missing"))
            .is_none()
    );
    let selected = root.path().join("sortie vidéo.mkv");
    complete(&mut app, 99, DialogOutcome::Selected(selected.clone()));
    assert_eq!(app.remux_context().unwrap().2.output_path(), before);
    assert!(
        app.settings
            .output_directory(Path::new("missing"))
            .is_none()
    );
    complete(&mut app, 1, DialogOutcome::Selected(selected.clone()));
    assert_eq!(app.remux_context().unwrap().2.output_path(), selected);
    assert!(app.operation_action_error.is_none());
    assert_eq!(
        app.settings
            .output_directory(Path::new("missing"))
            .as_deref(),
        Some(root.path())
    );
}

#[test]
fn theme_dialogs_do_not_use_media_directory_preferences() {
    let mut app = Application::default();
    let temp = tempfile::tempdir().unwrap();
    app.settings.remember_output(&temp.path().join("media.mp4"));
    let import = FileDialogRequest::OpenTheme;
    assert_eq!(import.target(), DialogTarget::ThemeImport);
    assert_eq!(app.prepare_file_dialog_request(import.clone()), import);
    let export = FileDialogRequest::SaveOutput {
        target: DialogTarget::ThemeExport,
        options: SaveDialogOptions {
            initial_directory: None,
            file_name: "theme.json".into(),
            format: OutputFormat::Json,
        },
    };
    assert_eq!(app.prepare_file_dialog_request(export.clone()), export);
    let before = app.settings.clone();
    let origin = InputDialogOrigin::capture(&app);
    app.settle_native_dialog(
        origin,
        FileDialogCompletion {
            target: DialogTarget::ThemeImport,
            outcome: DialogOutcome::Selected(temp.path().join("theme.json")),
        },
        || {},
    );
    assert_eq!(app.settings, before);
    assert!(app.source_workspace_media().is_none());
}

#[test]
fn output_folder_picker_and_save_dialog_keep_their_own_destinations() {
    let root = tempfile::tempdir().unwrap();
    let chosen = root.path().join("chosen");
    let history = root.path().join("history");
    std::fs::create_dir(&chosen).unwrap();
    std::fs::create_dir(&history).unwrap();
    let mut app = Application::default();
    app.settings.remember_output(&history.join("last.mkv"));
    let folder = FileDialogRequest::ChooseOutputFolder {
        initial_directory: Some(chosen.clone()),
    };
    assert_eq!(folder.target(), DialogTarget::OutputFolder);
    assert_eq!(app.prepare_file_dialog_request(folder.clone()), folder);
    let request = FileDialogRequest::SaveOutput {
        target: DialogTarget::RemuxOutput { session_id: 1 },
        options: SaveDialogOptions {
            initial_directory: Some(chosen.clone()),
            file_name: "clip.mkv".into(),
            format: OutputFormat::Mkv,
        },
    };
    assert_eq!(app.prepare_file_dialog_request(request.clone()), request);
    let before = app.settings.clone();
    let origin = InputDialogOrigin::capture(&app);
    app.settle_native_dialog(
        origin,
        FileDialogCompletion {
            target: DialogTarget::OutputFolder,
            outcome: DialogOutcome::Selected(chosen),
        },
        || {},
    );
    assert_eq!(app.settings, before);
    assert!(app.source_workspace_media().is_none());
}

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

    for operation in Operation::ALL {
        app.show_workspace(operation);
        assert!(app.source_workspace_media().is_none());
        assert!(app.audio_mix_context().is_none());
        assert!(app.audio_extract_context().is_none());
        assert!(app.remux_context().is_none());
        assert!(app.upscale_context().is_none());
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
        assert!(app.audio_mix_context().is_none());
        assert!(app.audio_extract_context().is_none());
        assert!(app.remux_context().is_none());
        assert!(app.upscale_context().is_none());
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
fn failed_queue_workspace_replacement_keeps_the_selected_entry_and_reports_failure() {
    use crate::app::{
        Operation, ShellOrigin, queue::entries::EntrySeed, source::PendingSourceEntry,
    };

    let fixture = Fixture::new();
    let original = fixture.file("original.mkv");
    let replacement = fixture.file("replacement.mkv");
    let mut app = ready_application(&fixture);
    let original_id = app
        .queue
        .entries
        .import(
            original.clone(),
            EntrySeed {
                session_id: app.session_ids.allocate(),
                operation: Operation::Remux,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    assert!(app.queue.entries.settle(
        original_id,
        Ok(::media::media::batch::BatchInspectedMedia {
            source_identity: SourceIdentity::read(&original).unwrap(),
            media: media(&original),
        }),
    ));
    let origin = ShellOrigin::NoSource;
    app.show_queue(origin);
    assert!(app.open_queue_entry(original_id));

    let replacement_id = app
        .queue
        .entries
        .import(
            replacement,
            EntrySeed {
                session_id: app.session_ids.allocate(),
                operation: Operation::Remux,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    app.pending_source_entry = Some(PendingSourceEntry {
        id: replacement_id,
        selected_entry: app.source_entry,
        return_to: app.source_entry_return,
    });

    assert!(
        app.queue
            .entries
            .settle(replacement_id, Err("ffprobe is unavailable".to_owned()),)
    );
    assert!(app.settle_pending_source_entry());
    assert_eq!(app.source_entry, Some(original_id));
    assert_eq!(app.source_workspace_media().unwrap().path, original);
    assert!(
        app.queue_action_error
            .as_deref()
            .is_some_and(|error| error.contains("ffprobe is unavailable"))
    );

    app.close_source();
    assert_eq!(
        app.navigation(),
        crate::app::NavigationState::Queue { origin }
    );
    assert!(app.queue.entries.contains(replacement_id));
}

#[test]
fn pending_replacement_survives_settings_and_queue_overlays() {
    use crate::app::{
        NavigationState, Operation, SettingsOrigin, ShellOrigin, queue::entries::EntrySeed,
        source::PendingSourceEntry,
    };
    use ::media::media::batch::BatchInspectedMedia;

    let fixture = Fixture::new();
    let original = fixture.file("original.mkv");
    let settings_replacement = fixture.file("settings-replacement.mkv");
    let queue_replacement = fixture.file("queue-replacement.mkv");
    let mut app = ready_application(&fixture);
    let original_id = app
        .queue
        .entries
        .import(
            original.clone(),
            EntrySeed {
                session_id: app.session_ids.allocate(),
                operation: Operation::Remux,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    assert!(app.queue.entries.settle(
        original_id,
        Ok(BatchInspectedMedia {
            source_identity: SourceIdentity::read(&original).unwrap(),
            media: media(&original),
        }),
    ));
    app.show_queue(ShellOrigin::NoSource);
    assert!(app.open_queue_entry(original_id));

    let settings_id = app
        .queue
        .entries
        .import(
            settings_replacement.clone(),
            EntrySeed {
                session_id: app.session_ids.allocate(),
                operation: Operation::Remux,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    app.pending_source_entry = Some(PendingSourceEntry {
        id: settings_id,
        selected_entry: app.source_entry,
        return_to: app.source_entry_return,
    });
    assert!(app.enter_settings());
    assert!(app.queue.entries.settle(
        settings_id,
        Ok(BatchInspectedMedia {
            source_identity: SourceIdentity::read(&settings_replacement).unwrap(),
            media: media(&settings_replacement),
        }),
    ));
    assert!(app.settle_pending_source_entry());
    assert!(matches!(
        app.navigation(),
        NavigationState::Settings {
            origin: SettingsOrigin::Shell(ShellOrigin::SourceWorkspace {
                active_operation: Operation::Remux
            })
        }
    ));
    app.return_from_settings();
    assert_eq!(app.source_entry, Some(settings_id));
    assert_eq!(
        app.source_workspace_media().unwrap().path,
        settings_replacement
    );

    let queue_id = app
        .queue
        .entries
        .import(
            queue_replacement.clone(),
            EntrySeed {
                session_id: app.session_ids.allocate(),
                operation: Operation::Remux,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    app.pending_source_entry = Some(PendingSourceEntry {
        id: queue_id,
        selected_entry: app.source_entry,
        return_to: app.source_entry_return,
    });
    assert!(app.enter_queue());
    assert!(app.queue.entries.settle(
        queue_id,
        Ok(BatchInspectedMedia {
            source_identity: SourceIdentity::read(&queue_replacement).unwrap(),
            media: media(&queue_replacement),
        }),
    ));
    assert!(app.settle_pending_source_entry());
    assert_eq!(
        app.navigation(),
        NavigationState::Queue {
            origin: ShellOrigin::SourceWorkspace {
                active_operation: Operation::Remux
            }
        }
    );
    app.return_from_queue();
    assert_eq!(app.source_entry, Some(queue_id));
    assert_eq!(
        app.source_workspace_media().unwrap().path,
        queue_replacement
    );
}

#[test]
fn source_workspace_switches_to_a_replacement_only_after_inspection_succeeds() {
    use crate::app::{Operation, queue::entries::EntrySeed, source::PendingSourceEntry};
    use ::media::media::batch::BatchInspectedMedia;
    let fixture = Fixture::new();
    let original = fixture.file("original.mkv");
    let replacement = fixture.file("replacement.mkv");
    let mut app = ready_application(&fixture);
    let original_id = app.open_test_source(
        SourceIdentity::read(&original).unwrap(),
        parse_ffprobe_json(
            &original,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/ffprobe/one_audio.json"
            )),
        )
        .unwrap(),
        Operation::Remux,
    );

    let entry = app
        .queue
        .entries
        .import(
            replacement.clone(),
            EntrySeed {
                session_id: app.session_ids.allocate(),
                operation: Operation::Remux,
                defaults: app.settings.operations,
                output_directory: app.settings.output_seed(),
            },
        )
        .unwrap();
    app.pending_source_entry = Some(PendingSourceEntry {
        id: entry,
        selected_entry: app.source_entry,
        return_to: app.source_entry_return,
    });
    assert_eq!(app.source_workspace_media().unwrap().path, original);

    assert!(app.queue.entries.settle(
        entry,
        Ok(BatchInspectedMedia {
            source_identity: SourceIdentity::read(&replacement).unwrap(),
            media: media(&replacement),
        }),
    ));
    assert!(app.settle_pending_source_entry());
    assert_eq!(app.source_entry, Some(entry));
    assert_eq!(app.source_workspace_media().unwrap().path, replacement);
    assert_eq!(
        app.queue.entry_editor(original_id).unwrap().media.path,
        original
    );
    assert_eq!(app.active_operation(), Some(Operation::Remux));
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
fn empty_or_invalid_external_selection_does_not_start_inspection() {
    use crate::app::dialogs::InputDialogOrigin;
    let fixture = Fixture::new();
    let missing = fixture.0.join("missing.mkv");
    let mut app = ready_application(&fixture);
    let origin = InputDialogOrigin::capture(&app);
    let no_probe = || panic!("invalid input must not start a worker");
    app.accept_source_paths(origin, vec![], no_probe);
    assert!(app.source_error.as_ref().is_none());
    assert!(app.settings.source_directory().is_none());
    app.accept_source_paths(origin, vec![missing], no_probe);
    assert!(app.source_error.as_ref().is_none());
    assert!(app.queue_action_error.is_some());
    assert!(app.source_workspace_media().is_none());
    assert!(!app.source_workspace_is_inspecting());
    assert_eq!(app.queue.pending_entry_count(), 0);
    let path = fixture.file("valid.mkv");
    let mut unavailable = crate::app::Application::default();
    assert!(!unavailable.can_accept_source_paths());
    unavailable.accept_source_paths(
        InputDialogOrigin::capture(&unavailable),
        vec![path],
        no_probe,
    );
    assert!(unavailable.settings.source_directory().is_none());
    assert!(!unavailable.source_workspace_is_inspecting());
}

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
        &SourceIdentity::read(&alias).unwrap()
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
    use crate::app::dialogs::InputDialogOrigin;
    use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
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

    assert!(
        app.queue
            .entries
            .settle(id, Err("The selected file no longer exists.".into()))
    );
    assert!(app.source_workspace_error().is_some());
    assert!(!app.source_workspace_is_inspecting());
    app.accept_source_paths(InputDialogOrigin::capture(&app), vec![missing], no_probe);
    assert_eq!(app.source_workspace_entry_id(), Some(id));
    assert_eq!(app.source_workspace_session_id(), Some(session));
    assert_eq!(app.queue.pending_entry_count(), 1);
    assert!(app.source_workspace_is_inspecting());
    assert!(app.source_workspace_error().is_none());
    assert!(app.queue.scheduler().jobs().is_empty());
}

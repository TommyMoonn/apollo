use super::*;
use crate::app::discovery::{MediaToolsDiscovery, MediaToolsState};
use ::media::media::intake::SourceIdentity;
use ::media::media::tools::MediaTools;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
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
fn app() -> Application {
    Application {
        discovery: MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "missing-ffmpeg",
            "missing-ffprobe",
        ))),
        ..Application::default()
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
        app.session_ids.allocate(),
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
        crate::test_fixtures::audio_extract::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "audio-second",
        Operation::AudioExtract,
        crate::test_fixtures::audio_extract::media(),
    );
    for id in [first, second] {
        let editor = app.queue.entry_editor_mut(id).unwrap();
        editor.audio_extract.set_output_filename_stem("".into());
    }
    let incompatible = insert_queue_draft(
        &mut app,
        &directory,
        "video-only",
        Operation::AudioExtract,
        crate::test_fixtures::remux::media(),
    );
    let single = insert_queue_draft(
        &mut app,
        &directory,
        "single-remux",
        Operation::Remux,
        crate::test_fixtures::remux::media(),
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
    use crate::app::ShellOrigin;
    use ::media::audio_mix::model::OutputContainer;

    let (directory, _) = temp_file("queue-bulk-preserve");
    let exports = directory.join("exports");
    fs::create_dir(&exports).unwrap();
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::AudioMix,
        crate::test_fixtures::audio_mix::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::AudioMix,
        crate::test_fixtures::audio_mix::media(),
    );
    let customized = insert_queue_draft(
        &mut app,
        &directory,
        "customized",
        Operation::AudioMix,
        crate::test_fixtures::audio_mix::media(),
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
        crate::test_fixtures::audio_mix::media(),
    );
    let session = app.shared_defaults_editor().unwrap().session_id;
    assert!(app.shared_defaults_editor_mut(session + 1).is_none());
    assert!(
        !app.set_shared_mix_track_policy(
            session + 1,
            ::media::audio_mix::model::TrackPolicy::First
        )
    );
    assert!(!app.set_shared_frame_timestamp(session, "0.5".into()));
    assert!(!app.queue_bulk_edit_dirty());
    assert!(
        app.set_shared_mix_track_policy(session, ::media::audio_mix::model::TrackPolicy::First)
    );
    let shared = app.shared_defaults_editor_mut(session).unwrap();
    shared
        .audio_mix
        .set_container(&shared.media, OutputContainer::Mkv);

    assert!(app.save_batch_edit());
    assert!(app.shared_defaults_editor_mut(session).is_none());
    for id in [first, second] {
        let editor = app.queue.entry_editor(id).unwrap();
        assert_eq!(editor.audio_mix.container(), OutputContainer::Mkv);
        assert_eq!(
            editor.mix_track_policy,
            ::media::audio_mix::model::TrackPolicy::First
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
    use crate::app::ShellOrigin;
    use ::media::audio_mix::model::OutputContainer;

    let (directory, _) = temp_file("queue-bulk-replace");
    let mut app = app();
    let first = insert_queue_draft(
        &mut app,
        &directory,
        "first",
        Operation::AudioMix,
        crate::test_fixtures::audio_mix::media(),
    );
    let customized = insert_queue_draft(
        &mut app,
        &directory,
        "customized",
        Operation::AudioMix,
        crate::test_fixtures::audio_mix::media(),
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
    let shared = app.shared_defaults_editor_mut(session).unwrap();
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
        crate::test_fixtures::remux::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::Remux,
        crate::test_fixtures::remux::media(),
    );
    app.show_queue(ShellOrigin::NoSource);
    let original = app.queue.entry_editor(first).unwrap().remux.container();

    assert!(app.begin_queue_bulk_edit(Operation::Remux));
    let session = app.shared_defaults_editor().unwrap().session_id;
    app.shared_defaults_editor_mut(session)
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
        crate::test_fixtures::remux::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::Remux,
        crate::test_fixtures::remux::media(),
    );
    app.show_queue(ShellOrigin::NoSource);
    let original = app.queue.entry_editor(first).unwrap().remux.container();
    assert!(app.begin_queue_bulk_edit(Operation::Remux));
    let session = app.shared_defaults_editor().unwrap().session_id;
    app.shared_defaults_editor_mut(session)
        .unwrap()
        .remux
        .set_container(MediaContainer::Mp4);
    assert!(app.queue.entries.remove_pending(second));

    assert!(!app.save_batch_edit());
    assert_eq!(
        app.queue.entry_editor(first).unwrap().remux.container(),
        original
    );
    let error = app.shared_defaults_editor().unwrap().error.as_ref();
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
        crate::test_fixtures::remux::media(),
    );
    let second = insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::Remux,
        crate::test_fixtures::remux::media(),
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
    let mut media = crate::test_fixtures::audio_mix::media();
    media.streams = crate::test_fixtures::remux::media().streams;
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
        crate::test_fixtures::remux::media(),
    );
    insert_queue_draft(
        &mut app,
        &directory,
        "second",
        Operation::Remux,
        crate::test_fixtures::remux::media(),
    );
    app.show_queue(ShellOrigin::NoSource);
    let original = app.settings.operations.remux.container;
    assert!(app.begin_queue_bulk_edit(Operation::Remux));
    let session = app.shared_defaults_editor().unwrap().session_id;
    let shared = app.shared_defaults_editor_mut(session).unwrap();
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
        crate::test_fixtures::audio_mix::media(),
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
            app.session_ids.allocate(),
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

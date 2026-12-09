use super::*;

#[test]
fn startup_view_opens_an_empty_queue_with_home_as_the_return_destination() {
    use crate::settings::{AppSettings, StartupView};
    let mut settings = AppSettings::default();
    assert_eq!(
        Application::with_settings(settings.clone()).navigation(),
        NavigationState::NoSource
    );
    settings.interface.startup_view = StartupView::Queue;
    let mut app = Application::with_settings(settings);
    assert_eq!(app.queue_origin(), Some(ShellOrigin::NoSource));
    assert!(app.source.current().is_none());
    assert!(app.queue.scheduler().jobs().is_empty());
    app.return_from_queue();
    assert_eq!(app.navigation(), NavigationState::NoSource);
}

#[test]
fn queue_round_trip_preserves_the_origin_including_reentry() {
    let mut app = Application::default();
    app.enter_queue();
    assert_eq!(app.queue_origin(), Some(ShellOrigin::NoSource));
    app.return_from_queue();
    assert_eq!(app.navigation(), NavigationState::NoSource);

    app.enter_workspace(Operation::Remux);
    app.enter_queue();
    app.enter_queue();
    let origin = ShellOrigin::SourceWorkspace {
        active_operation: Operation::Remux,
    };
    assert_eq!(app.queue_origin(), Some(origin));
    assert!(app.can_enter_queue_edit(QueueEditOrigin::Queue(origin)));
    assert!(!app.can_enter_queue_edit(QueueEditOrigin::Queue(ShellOrigin::NoSource)));
    assert!(!app.can_enter_queue_edit(QueueEditOrigin::SourceWorkspace));
    app.enter_queue_edit(QueueEditOrigin::Queue(origin));
    assert!(!app.enter_queue());
    assert_eq!(
        app.navigation(),
        NavigationState::QueueEdit {
            origin: QueueEditOrigin::Queue(origin)
        }
    );
    app.show_queue(origin);
    app.return_from_queue();
    assert_eq!(app.active_operation(), Some(Operation::Remux));
}

#[test]
fn batch_cancel_and_enqueue_use_the_captured_return_origin() {
    let mut app = Application::default();
    for (route, origin, queue_origin) in [
        (
            NavigationState::NoSource,
            BatchOrigin::NoSource,
            ShellOrigin::NoSource,
        ),
        (
            NavigationState::SourceWorkspace {
                active_operation: Operation::AudioExtract,
            },
            BatchOrigin::SourceWorkspace {
                active_operation: Operation::AudioExtract,
            },
            ShellOrigin::SourceWorkspace {
                active_operation: Operation::AudioExtract,
            },
        ),
    ] {
        match route {
            NavigationState::NoSource => app.show_no_source(),
            NavigationState::SourceWorkspace { active_operation } => {
                app.enter_workspace(active_operation)
            }
            _ => unreachable!("fixture contains only source and intake origins"),
        }
        assert_eq!(app.batch_origin(), Some(origin));
        app.show_batch_setup();
        app.show_batch_edit();
        assert_eq!(app.batch_origin(), None);
        app.return_from_batch(origin);
        assert_eq!(app.navigation(), route);

        app.show_batch_setup();
        app.complete_batch(origin);
        assert_eq!(app.queue_origin(), Some(queue_origin));
        let from_queue = BatchOrigin::Queue {
            origin: queue_origin,
        };
        assert_eq!(app.batch_origin(), Some(from_queue));
        app.show_batch_setup();
        app.return_from_batch(from_queue);
        assert_eq!(app.queue_origin(), Some(queue_origin));

        app.enter_queue_edit(QueueEditOrigin::Queue(queue_origin));
        assert_eq!(app.batch_origin(), Some(from_queue));
        app.show_batch_setup();
        app.complete_batch(from_queue);
        assert_eq!(app.queue_origin(), Some(queue_origin));
        app.return_from_queue();
        assert_eq!(app.navigation(), route);
    }
}

#[test]
fn source_queue_editor_does_not_admit_a_batch_or_queue_origin() {
    let mut app = Application::default();
    assert!(!app.can_enter_queue_edit(QueueEditOrigin::SourceWorkspace));
    app.enter_workspace(Operation::FrameCapture);
    assert!(app.can_enter_queue_edit(QueueEditOrigin::SourceWorkspace));
    assert!(!app.can_enter_queue_edit(QueueEditOrigin::Queue(ShellOrigin::NoSource)));
    app.enter_queue_edit(QueueEditOrigin::SourceWorkspace);
    assert_eq!(app.batch_origin(), None);
    assert_eq!(app.active_operation(), None);
    app.close_source();
    assert_eq!(app.navigation(), NavigationState::NoSource);
}

#[test]
fn settings_round_trip_preserves_origin_and_refuses_nested_routes() {
    let mut app = Application::default();
    for route in [
        NavigationState::NoSource,
        NavigationState::SourceWorkspace {
            active_operation: Operation::AudioExtract,
        },
        NavigationState::BatchSetup,
        NavigationState::Queue {
            origin: ShellOrigin::NoSource,
        },
        NavigationState::Queue {
            origin: ShellOrigin::SourceWorkspace {
                active_operation: Operation::Remux,
            },
        },
        NavigationState::Queue {
            origin: ShellOrigin::BatchSetup,
        },
    ] {
        app.set_navigation(route);
        assert!(app.enter_settings());
        let settings = app.navigation();
        assert!(!app.enter_settings());
        assert!(!app.enter_queue());
        assert_eq!(app.batch_origin(), None);
        assert_eq!(app.navigation(), settings);
        app.return_from_settings();
        assert_eq!(app.navigation(), route);
    }
    app.set_navigation(NavigationState::QueueEdit {
        origin: QueueEditOrigin::Queue(ShellOrigin::NoSource),
    });
    assert!(!app.enter_settings());
    app.set_navigation(NavigationState::BatchEdit);
    assert!(!app.enter_settings());
    app.begin_shutdown();
    assert!(!app.enter_settings());
    assert!(!app.enter_queue());
}

#[test]
fn pending_queue_entry_uses_the_source_workspace_and_preserves_its_drafts_and_return_origin() {
    use crate::{
        app::editor::OperationEditorState,
        media::{container::MediaContainer, intake::SourceIdentity},
    };
    use std::ffi::{OsStr, OsString};

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.mkv");
    std::fs::write(&source, b"source fixture").unwrap();
    let mut media = crate::remux::draft::tests::media();
    media.path = source.clone();
    let identity = SourceIdentity::read(&source).unwrap();
    let mut editor = OperationEditorState::new(1, Some(identity.clone()), media, Operation::Remux);
    editor.remux.set_container(MediaContainer::Mp4);
    editor
        .audio_mix
        .set_output_filename_stem(OsString::from("preserved mix"));

    let mut app = Application::default();
    let entry = app.queue.entries.insert_ready(identity, editor).unwrap();
    let origin = ShellOrigin::NoSource;
    app.show_queue(origin);
    assert!(app.open_queue_entry(entry));
    assert_eq!(
        app.navigation(),
        NavigationState::SourceWorkspace {
            active_operation: Operation::Remux
        }
    );
    assert!(app.select_operation(Operation::AudioMix));
    assert_eq!(app.source_workspace_operation(), Operation::AudioMix);

    let editor = app.queue.entry_editor(entry).unwrap();
    assert_eq!(editor.active_operation, Operation::AudioMix);
    assert_eq!(editor.remux.container(), MediaContainer::Mp4);
    assert_eq!(
        editor.audio_mix.output_filename_stem(),
        OsStr::new("preserved mix")
    );

    assert!(app.enter_settings());
    assert_eq!(app.source_entry, Some(entry));
    app.return_from_settings();
    assert_eq!(
        app.navigation(),
        NavigationState::SourceWorkspace {
            active_operation: Operation::AudioMix
        }
    );
    assert_eq!(
        app.queue
            .entry_editor(entry)
            .unwrap()
            .audio_mix
            .output_filename_stem(),
        OsStr::new("preserved mix")
    );

    app.close_source();
    assert_eq!(app.navigation(), NavigationState::Queue { origin });
    assert_eq!(app.queue.pending_entry_count(), 1);
    assert!(app.open_queue_entry(entry));
    assert_eq!(app.active_operation(), Some(Operation::AudioMix));
    assert_eq!(
        app.queue
            .entry_editor(entry)
            .unwrap()
            .audio_mix
            .output_filename_stem(),
        OsStr::new("preserved mix")
    );
}

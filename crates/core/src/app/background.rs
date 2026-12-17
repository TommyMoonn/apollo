//! Foreground settlement of renderer-independent workers. Workers publish before waking.
use super::Application;
use ::media::media::process::MediaProcessWake;

impl Application {
    /// Called by the foreground adapter after application mutations, not rendering.
    pub fn refresh_readiness(&mut self, wake: impl Fn() + Send + Sync + 'static) -> bool {
        !self.is_closing()
            && self
                .queue
                .entries
                .refresh_readiness(self.inspection_priority(), wake)
    }

    /// Current entry's settled filesystem failure, independent of group blockers.
    pub fn source_readiness_error(&self) -> Option<&str> {
        self.queue
            .entries
            .readiness_error(self.source_workspace_entry_id()?)
    }

    /// Called for a worker wake, never from rendering. The foreground adapter
    /// also drains frame work, which needs its current editor and native window.
    pub fn poll_background(&mut self, wake: impl FnMut() -> MediaProcessWake) -> bool {
        debug_assert!(!self.is_closing());
        let discovery_finished = self.discovery.poll();
        let queue_changed = self.poll_media_queue(wake);
        let selected = self.inspection_priority();
        let queue_inspection_changed = self.queue.poll_inspection(self.discovery.ready(), selected);
        let pending_source_changed = self.reconcile_source_merges();
        let readiness_changed = self.queue.entries.poll_readiness();
        discovery_finished
            || queue_changed
            || queue_inspection_changed
            || pending_source_changed
            || readiness_changed
    }
}

/// A level-triggered wake, not a result channel. Multiple notifications may share
/// one slot; every owner drains its own results on the foreground thread.
pub fn wake_channel() -> (async_channel::Sender<()>, async_channel::Receiver<()>) {
    async_channel::bounded(1)
}

pub fn notify(sender: &async_channel::Sender<()>) {
    // Full means a wake is already pending. Closed means the root was released.
    let _ = sender.try_send(());
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::media::media::tools::{MediaTools, MediaToolsError};
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn wake_is_bounded_and_safe_after_receiver_drop() {
        let (sender, receiver) = wake_channel();
        for _ in 0..100 {
            notify(&sender);
        }
        assert_eq!(receiver.len(), 1);
        assert_eq!(receiver.try_recv(), Ok(()));
        notify(&sender);
        assert_eq!(receiver.try_recv(), Ok(()));
        drop(receiver);
        notify(&sender);
        assert!(sender.is_closed());
    }

    #[test]
    fn discovery_retry_settles_capabilities_on_worker_wake() {
        let mut app = Application::default();
        let (sender, receiver) = wake_channel();
        let (notified, notification) = mpsc::channel();
        let start = |app: &mut Application, success: bool| {
            let sender = sender.clone();
            let notified = notified.clone();
            app.discovery.start_with(
                move || {
                    notify(&sender);
                    let _ = notified.send(());
                },
                move || {
                    if success {
                        Ok(MediaTools::new("ffmpeg", "ffprobe"))
                    } else {
                        Err(MediaToolsError::MissingFfprobe)
                    }
                },
                |_| Default::default(),
            )
        };
        let timeout = Duration::from_secs(10);
        assert!(start(&mut app, false));
        assert!(app.discovery.ready().is_none());
        notification.recv_timeout(timeout).unwrap();
        assert_eq!(receiver.try_recv(), Ok(()));
        assert!(app.poll_background(|| panic!("idle queue must not launch")));
        assert!(!app.discovery.is_pending());
        assert!(!app.poll_background(|| panic!("idle queue must not launch")));
        assert!(start(&mut app, true));
        assert!(app.discovery.ready().is_none());
        notification.recv_timeout(timeout).unwrap();
        assert_eq!(receiver.try_recv(), Ok(()));
        assert!(app.poll_background(|| panic!("idle queue must not launch")));
        assert!(app.discovery.ready().is_some());
        notification.recv_timeout(timeout).unwrap();
        assert_eq!(receiver.try_recv(), Ok(()));
        assert!(app.poll_background(|| panic!("idle queue must not launch")));
        assert!(!app.discovery.is_pending());
        assert!(!app.poll_background(|| panic!("idle queue must not launch")));
    }

    #[test]
    fn intake_waits_for_base_tools_and_survives_retry_without_starting_queue() {
        use crate::app::{dialogs::InputDialogOrigin, discovery::MediaToolsState};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.mkv");
        std::fs::write(&path, b"fixture").unwrap();
        let mut app = Application::default();
        let (wake, notified) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let timeout = Duration::from_secs(10);
        let notify = move || {
            let _ = wake.send(());
        };
        assert!(app.discovery.start_with(
            notify.clone(),
            move || {
                gate.recv_timeout(timeout).unwrap();
                Err(MediaToolsError::MissingFfprobe)
            },
            |_| unreachable!()
        ));
        assert!(app.can_accept_source_paths());
        let origin = InputDialogOrigin::capture(&app);
        app.accept_source_paths(origin, vec![path.clone()], notify.clone());
        assert_eq!(app.source_workspace_path(), Some(path.as_path()));
        assert!(app.source_workspace_is_inspecting());
        assert!(app.start_blocker().is_some());
        assert!(!app.poll_background(|| panic!("no processing before explicit Start")));
        assert!(matches!(
            notified.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        release.send(()).unwrap();
        notified.recv_timeout(timeout).unwrap();
        assert!(app.poll_background(|| panic!("no processing before explicit Start")));
        assert!(matches!(
            app.discovery.state(),
            MediaToolsState::Unavailable(_)
        ));
        assert!(app.source_workspace_is_inspecting());
        // A nonexistent executable produces an inspection error only after retry
        // publishes the base pair. No text executable is ever launched on Windows.
        let missing = dir.path().join("missing-ffprobe.exe");
        assert!(app.discovery.start_with(
            notify,
            move || { Ok(MediaTools::new("missing-ffmpeg", missing)) },
            |_| Default::default()
        ));
        while app.source_workspace_is_inspecting() || app.discovery.is_pending() {
            notified.recv_timeout(timeout).unwrap();
            app.poll_background(|| panic!("no processing before explicit Start"));
        }
        assert!(app.source_workspace_error().is_some());
        assert!(!app.queue().scheduler().is_started());
        assert_eq!(app.queue().scheduler().pending_count(), 0);
    }

    #[test]
    fn close_retires_held_intake_and_base_discovery() {
        use crate::app::dialogs::InputDialogOrigin;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.mkv");
        std::fs::write(&path, b"fixture").unwrap();
        let mut app = Application::default();
        let (wake, notified) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let timeout = Duration::from_secs(10);
        let notify = move || {
            let _ = wake.send(());
        };
        assert!(app.discovery.start_with(
            notify.clone(),
            move || {
                gate.recv_timeout(timeout).unwrap();
                Ok(MediaTools::new("missing-ffmpeg", "missing-ffprobe"))
            },
            |_| unreachable!()
        ));
        let origin = InputDialogOrigin::capture(&app);
        app.accept_source_paths(origin, vec![path], notify);
        assert!(app.has_unfinished_work());
        assert!(app.begin_shutdown());
        assert!(app.poll_shutdown(|| panic!("closing must not start processing")));
        release.send(()).unwrap();
        notified.recv_timeout(timeout).unwrap();
        assert!(app.poll_shutdown(|| panic!("retired discovery must not start processing")));
        assert!(app.discovery.ready().is_none());
        assert_eq!(app.unfinished_work_count(), 0);
    }

    #[test]
    fn intake_remains_available_after_missing_tools_and_waits_without_processing() {
        use crate::app::dialogs::{
            DialogOutcome, DialogTarget, FileDialogCompletion, InputDialogOrigin,
        };
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.mkv");
        let second = dir.path().join("second.mkv");
        std::fs::write(&first, b"fixture").unwrap();
        std::fs::write(&second, b"fixture").unwrap();
        let mut app = Application::default();
        let (wake, notified) = mpsc::channel();
        assert!(app.discovery.start_with(
            move || {
                let _ = wake.send(());
            },
            || Err(MediaToolsError::MissingBoth),
            |_| unreachable!()
        ));
        // A picker opened during discovery keeps its selection after the failure.
        let origin = InputDialogOrigin::capture(&app);
        notified.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(app.poll_background(|| panic!("no processing")));
        assert!(app.can_accept_source_paths());
        app.settle_native_dialog(
            origin,
            FileDialogCompletion {
                target: DialogTarget::SourceInput,
                outcome: DialogOutcome::SelectedMany(vec![first.clone()]),
            },
            || panic!("no inspection before tools"),
        );
        assert_eq!(app.source_workspace_path(), Some(first.as_path()));
        assert!(app.source_workspace_is_inspecting());
        // New intake after the failure creates another named waiting draft.
        assert!(app.enter_queue());
        app.accept_source_paths(InputDialogOrigin::capture(&app), vec![second], || {
            panic!("no inspection before tools")
        });
        let rows = app.queue.pending_entry_rows(None);
        assert_eq!(
            rows.iter()
                .map(|row| (row.name.as_str(), row.status.as_str()))
                .collect::<Vec<_>>(),
            [
                ("first.mkv", "Waiting for media tools"),
                ("second.mkv", "Waiting for media tools")
            ]
        );
        assert!(rows.iter().all(|row| row.editable && !row.retry_inspection));
        assert!(app.queue.scheduler().jobs().is_empty());
    }
}

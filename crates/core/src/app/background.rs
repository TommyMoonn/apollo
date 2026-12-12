//! Foreground settlement of renderer-independent workers. Workers publish before waking.
use super::Application;
use ::media::media::process::MediaProcessWake;

impl Application {
    /// Called by the foreground adapter after application mutations, not rendering.
    pub fn refresh_readiness(&mut self, wake: impl FnOnce() + Send + 'static) -> bool {
        !self.is_closing() && self.queue.entries.refresh_readiness(wake)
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
        let queue_inspection_changed = self.queue.poll_inspection();
        let pending_source_changed = self.settle_pending_source_entry();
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
        assert!(!app.discovery.is_pending());
        assert!(!app.poll_background(|| panic!("idle queue must not launch")));
        assert!(start(&mut app, true));
        assert!(app.discovery.ready().is_some());
        notification.recv_timeout(timeout).unwrap();
        assert_eq!(receiver.try_recv(), Ok(()));
        assert!(app.poll_background(|| panic!("idle queue must not launch")));
        assert!(app.discovery.ready().is_some());
        assert!(!app.discovery.is_pending());
        assert!(!app.poll_background(|| panic!("idle queue must not launch")));
    }
}

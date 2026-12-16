//! Keep validation owned through shutdown. Only the foreground can launch a file.
use crate::{platform::native::ValidatedOutput, queue::FinishedAction};
use app_core::{
    app::{
        Application, background,
        queue::{CheckedRetry, OutputAction, QueueEffect},
    },
    queue::JobId,
};
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
};

const OUTPUT_LIMIT: usize = 4;
type Key = (JobId, FinishedAction);

fn start<T: Send + 'static>(
    wake: &async_channel::Sender<()>,
    check: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<Receiver<io::Result<T>>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let wake = wake.clone();
    std::thread::Builder::new()
        .name("apollo-finished-check".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check))
                .unwrap_or_else(|_| {
                    Err(io::Error::other(
                        "Validation stopped unexpectedly. Try again.",
                    ))
                });
            let _ = sender.send(result);
            background::notify(&wake);
        })?;
    Ok(receiver)
}

fn poll<T>(receiver: &Receiver<io::Result<T>>) -> Option<io::Result<T>> {
    match receiver.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            Some(Err(io::Error::other("Validation stopped. Try again.")))
        }
    }
}

struct OutputRequest {
    key: Key,
    action: OutputAction,
    path: PathBuf,
    route: u64,
}

#[derive(Default)]
pub(super) struct FinishedWork {
    retry: Option<(JobId, Receiver<io::Result<CheckedRetry>>)>,
    outputs: VecDeque<OutputRequest>,
    // The front owns the receiver until settlement, even after invalidation.
    active: Option<Receiver<io::Result<ValidatedOutput>>>,
    pub(super) errors: HashMap<Key, String>,
}

impl FinishedWork {
    pub(super) fn active(&self) -> bool {
        self.retry.is_some() || self.active.is_some()
    }

    pub(super) fn checking(&self, key: Key, route: u64) -> bool {
        if key.1 == FinishedAction::Retry {
            return self.retry.as_ref().is_some_and(|(id, _)| *id == key.0);
        }
        self.outputs
            .iter()
            .any(|item| item.key == key && item.route == route)
    }

    pub(super) fn prune(&mut self, app: &Application) {
        self.errors.retain(|(id, _), _| {
            app.queue()
                .scheduler()
                .jobs()
                .iter()
                .any(|job| job.id() == *id)
        });
        self.retain_outputs(|item| app.published_output(item.key.0) == Some(&item.path));
    }

    fn retain_outputs(&mut self, current: impl Fn(&OutputRequest) -> bool) {
        let mut keep_active = self.active.is_some();
        self.outputs
            .retain(|item| std::mem::take(&mut keep_active) || current(item));
    }

    pub(super) fn request(
        &mut self,
        key: Key,
        effect: QueueEffect,
        app: &mut Application,
        wake: &async_channel::Sender<()>,
    ) {
        if self.checking(key, app.navigation_revision()) {
            return;
        }
        self.errors.remove(&key);
        let error = match effect {
            QueueEffect::CheckRetry(check) => {
                if self.retry.is_some() {
                    "Another retry is being checked. Try again when it finishes.".into()
                } else {
                    match start(wake, move || Ok(check.validate())) {
                        Ok(receiver) => {
                            self.retry = Some((key.0, receiver));
                            return;
                        }
                        Err(error) => {
                            format!("Retry validation could not start: {error}. Try again.")
                        }
                    }
                }
            }
            QueueEffect::Output(action, path) => {
                self.retain_outputs(|item| item.route == app.navigation_revision());
                if self.outputs.len() < OUTPUT_LIMIT {
                    self.outputs.push_back(OutputRequest {
                        key,
                        action,
                        path,
                        route: app.navigation_revision(),
                    });
                    self.start_next(wake);
                    return;
                }
                format!(
                    "Up to {OUTPUT_LIMIT} output actions can be pending. Try {} again when one finishes.",
                    key.1.label()
                )
            }
            _ => app.queue_action_error_mut().take().unwrap_or_else(|| {
                "This action is unavailable. Check the queue and try again.".into()
            }),
        };
        self.errors.insert(key, error);
    }

    fn start_next(&mut self, wake: &async_channel::Sender<()>) {
        while self.active.is_none()
            && let Some(item) = self.outputs.front()
        {
            let path = item.path.clone();
            match start(wake, move || ValidatedOutput::check(path)) {
                Ok(receiver) => self.active = Some(receiver),
                Err(error) => {
                    self.errors.insert(
                        item.key,
                        format!(
                            "{} validation could not start: {error}. Try again.",
                            item.key.1.label()
                        ),
                    );
                    self.outputs.pop_front();
                }
            }
        }
    }

    pub(super) fn settle(
        &mut self,
        app: &mut Application,
        wake: &async_channel::Sender<()>,
        launch: impl FnOnce(ValidatedOutput, OutputAction) -> io::Result<()>,
    ) -> bool {
        let mut changed = false;
        if let Some((id, receiver)) = &self.retry
            && let Some(result) = poll(receiver)
        {
            let id = *id;
            self.retry = None;
            changed = true;
            if !app.is_closing()
                && app
                    .queue()
                    .scheduler()
                    .jobs()
                    .iter()
                    .any(|job| job.id() == id)
                && let Err(error) = result
                    .map_err(|error| error.to_string())
                    .and_then(|checked| app.settle_retry(checked))
            {
                self.errors.insert((id, FinishedAction::Retry), error);
            }
        }
        self.settle_output(app, wake, |id| app.published_output(id), launch) || changed
    }

    fn settle_output<'a>(
        &mut self,
        app: &Application,
        wake: &async_channel::Sender<()>,
        published: impl Fn(JobId) -> Option<&'a std::path::Path>,
        launch: impl FnOnce(ValidatedOutput, OutputAction) -> io::Result<()>,
    ) -> bool {
        let current = |item: &OutputRequest| {
            !app.is_closing()
                && app.queue_origin().is_some()
                && app.navigation_revision() == item.route
                && published(item.key.0) == Some(item.path.as_path())
        };
        if let Some(receiver) = &self.active
            && let Some(result) = poll(receiver)
        {
            self.active = None;
            if let Some(item) = self.outputs.pop_front()
                && current(&item)
            {
                let result = result.and_then(|file| launch(file, item.action));
                if let Err(error) = result {
                    self.errors
                        .insert(item.key, item.action.failure(&item.path, error));
                }
            }
            self.retain_outputs(current);
            self.start_next(wake);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::tests::enqueue;
    use app_core::queue::MediaQueue;

    #[test]
    fn output_checks_coalesce_by_action_bound_the_fifo_and_continue_after_failure() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = MediaQueue::new();
        let a = enqueue(&mut queue, dir.path(), "a.mkv");
        let b = enqueue(&mut queue, dir.path(), "b.mkv");
        let c = enqueue(&mut queue, dir.path(), "c.mkv");
        let path = dir.path().join("published.mkv");
        let missing = dir.path().join("missing.mkv");
        std::fs::write(&path, b"published").unwrap();
        let mut app = Application::default();
        assert!(app.enter_queue());
        let (wake, ready) = background::wake_channel();
        let mut work = FinishedWork::default();
        let open = FinishedAction::Open;
        let reveal = FinishedAction::Reveal;
        for key in [
            (a, open),
            (b, reveal),
            (a, open),
            (b, open),
            (a, reveal),
            (c, open),
        ] {
            let action = if key.1 == open {
                OutputAction::Open
            } else {
                OutputAction::Reveal
            };
            let output = if key.0 == a { &missing } else { &path };
            work.request(
                key,
                QueueEffect::Output(action, output.clone()),
                &mut app,
                &wake,
            );
        }
        assert!(work.errors[&(c, open)].contains("Try"));
        for key in [(a, open), (b, reveal), (b, open), (a, reveal)] {
            assert!(work.checking(key, app.navigation_revision()));
        }
        let mut launched = Vec::new();
        while work.active() {
            ready.recv_blocking().unwrap();
            assert!(work.settle_output(
                &app,
                &wake,
                |id| Some(if id == a { &missing } else { &path }),
                |_, action| {
                    launched.push(action);
                    Ok(())
                }
            ));
        }
        assert_eq!(launched, [OutputAction::Reveal, OutputAction::Open]);
        assert!(work.errors[&(a, open)].contains("missing.mkv"));
        assert!(work.errors[&(a, reveal)].contains("missing.mkv"));
        assert!(!work.checking((a, open), app.navigation_revision()));
    }

    #[test]
    fn a_new_click_after_return_is_independent_of_the_retired_check() {
        let dir = tempfile::tempdir().unwrap();
        let id = enqueue(&mut MediaQueue::new(), dir.path(), "a.mkv");
        let path = dir.path().join("source.mkv");
        let key = (id, FinishedAction::Open);
        let mut app = Application::default();
        assert!(app.enter_queue());
        let (wake, ready) = background::wake_channel();
        let mut work = FinishedWork::default();
        let open = || QueueEffect::Output(OutputAction::Open, path.clone());
        work.request(key, open(), &mut app, &wake);
        ready.recv_blocking().unwrap();
        app.return_from_queue();
        assert!(app.enter_queue());
        assert!(!work.checking(key, app.navigation_revision()));
        work.request(key, open(), &mut app, &wake);
        assert!(work.settle_output(
            &app,
            &wake,
            |_| Some(&path),
            |_, _| panic!("retired launch")
        ));
        assert!(work.checking(key, app.navigation_revision()));
        ready.recv_blocking().unwrap();
        let mut launched = false;
        assert!(work.settle_output(
            &app,
            &wake,
            |_| Some(&path),
            |_, _| {
                launched = true;
                Ok(())
            }
        ));
        assert!(launched);
        assert!(!work.active());
    }

    #[test]
    fn stale_output_success_and_failure_cannot_launch_or_report_to_another_row() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = MediaQueue::new();
        let id = enqueue(&mut queue, dir.path(), "a.mkv");
        let path = dir.path().join("source.mkv");
        for change in ["removed", "replaced", "returned", "closing"] {
            for exists in [false, true] {
                let mut app = Application::default();
                assert!(app.enter_queue());
                let (wake, ready) = background::wake_channel();
                let mut work = FinishedWork::default();
                let target = if exists {
                    path.clone()
                } else {
                    dir.path().join("missing.mkv")
                };
                for (action, command) in [
                    (FinishedAction::Open, OutputAction::Open),
                    (FinishedAction::Reveal, OutputAction::Reveal),
                ] {
                    work.request(
                        (id, action),
                        QueueEffect::Output(command, target.clone()),
                        &mut app,
                        &wake,
                    );
                }
                ready.recv_blocking().unwrap();
                let published = match change {
                    "removed" => None,
                    "replaced" => Some(dir.path()),
                    "returned" => {
                        assert!(app.enter_settings());
                        app.return_from_settings();
                        Some(target.as_path())
                    }
                    "closing" => {
                        assert!(app.begin_shutdown());
                        Some(target.as_path())
                    }
                    _ => unreachable!(),
                };
                assert!(work.settle_output(
                    &app,
                    &wake,
                    |_| published,
                    |_, _| panic!("stale launch")
                ));
                assert!(!work.active());
                assert!(work.errors.is_empty());
            }
        }
    }
}

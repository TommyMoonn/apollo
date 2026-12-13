//! One preparation slot per active queue job. The scheduler retains ownership until
//! the worker has discarded staging or handed over the existing process lifecycle.
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

use ::media::media::{
    execution::{MediaExecution, MediaExecutionFailure, MediaExecutionStartError, ProcessControl},
    intake::SourceIdentity,
    process::{MediaProcessCommand, MediaProcessEvent, MediaProcessStartError, MediaProcessWake},
    tools::MediaTools,
};

use crate::queue::{QueueJobFailure, QueuedJob};

// The launch decision is linearized against cancellation without holding a lock over I/O.
const PREPARING: u8 = 0;
const LAUNCH_ACCEPTED: u8 = 1;
const CANCELLED: u8 = 2;

pub(super) struct Launched {
    pub execution: MediaExecution,
    #[cfg(test)]
    pub temporary: Option<std::path::PathBuf>,
}

pub(super) type Outcome = Result<Option<Launched>, QueueJobFailure>;

#[derive(Default)]
struct Completion {
    outcome: Option<Outcome>,
    retired: bool,
    claimed: bool,
}

#[derive(Default)]
struct Handoff {
    completion: Mutex<Completion>,
    changed: Condvar,
}

pub(super) struct Preparation {
    decision: Arc<AtomicU8>,
    handoff: Arc<Handoff>,
}

impl Preparation {
    pub(super) fn start(
        wake: MediaProcessWake,
        work: impl FnOnce(&AtomicU8, MediaProcessWake) -> Outcome + Send + 'static,
    ) -> std::io::Result<Self> {
        let decision = Arc::new(AtomicU8::new(PREPARING));
        let worker_decision = Arc::clone(&decision);
        let handoff = Arc::new(Handoff::default());
        let worker_handoff = Arc::clone(&handoff);
        let published = Arc::new(AtomicBool::new(false));
        let process_wake = MediaProcessWake::new({
            let published = Arc::clone(&published);
            let wake = wake.clone();
            move |event| {
                // Before the handoff is visible, the eventual handoff wake will
                // observe all retained process state, including a fast terminal child.
                if published.load(Ordering::Acquire) {
                    wake.notify(event);
                }
            }
        });
        std::thread::Builder::new()
            .name("apollo-prepare".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&worker_decision, process_wake)
                }))
                .unwrap_or(Err(QueueJobFailure::PreparationWorkerStopped));
                let launched = matches!(&result, Ok(Some(_)));
                {
                    let mut completion = worker_handoff.completion.lock().unwrap();
                    if completion.retired {
                        // Never drop a child or staging while holding the handoff lock.
                        drop(completion);
                        drop(result);
                        return;
                    }
                    completion.outcome = Some(result);
                }
                published.store(true, Ordering::Release);
                // A handoff is not a process terminal event. Keep the existing
                // progress generation alive until actual output settlement.
                wake.notify(if launched {
                    MediaProcessEvent::Started
                } else {
                    MediaProcessEvent::Terminal
                });
                // Keep ownership of an unclaimed result on the worker, even if the
                // scheduler is unexpectedly disposed after the completion wake.
                let mut completion = worker_handoff.completion.lock().unwrap();
                while !completion.retired && !completion.claimed {
                    completion = worker_handoff.changed.wait(completion).unwrap();
                }
                let retired = completion.outcome.take();
                drop(completion);
                drop(retired);
            })?;
        Ok(Self { decision, handoff })
    }

    pub(super) fn cancel(&self) {
        self.decision.store(CANCELLED, Ordering::Release);
    }

    pub(super) fn poll(&self) -> Option<Outcome> {
        let mut completion = self.handoff.completion.lock().unwrap();
        let result = completion.outcome.take()?;
        completion.claimed = true;
        self.handoff.changed.notify_one();
        Some(result)
    }

    #[cfg(test)]
    pub(super) fn ready(work: impl FnOnce(&AtomicU8) -> Outcome) -> Self {
        let decision = Arc::new(AtomicU8::new(PREPARING));
        let handoff = Arc::new(Handoff::default());
        handoff.completion.lock().unwrap().outcome = Some(work(&decision));
        Self { decision, handoff }
    }
}

impl Drop for Preparation {
    fn drop(&mut self) {
        self.cancel();
        self.handoff.completion.lock().unwrap().retired = true;
        self.handoff.changed.notify_one();
    }
}

pub(super) fn prepare_and_launch<P: ProcessControl + 'static>(
    job: &QueuedJob,
    tools: &MediaTools,
    decision: &AtomicU8,
    wake: MediaProcessWake,
    launcher: impl FnOnce(MediaProcessCommand, MediaProcessWake) -> Result<P, MediaProcessStartError>,
) -> Outcome {
    prepare_and_launch_with(job, tools, decision, wake, launcher, || {})
}

fn prepare_and_launch_with<P: ProcessControl + 'static>(
    job: &QueuedJob,
    tools: &MediaTools,
    decision: &AtomicU8,
    wake: MediaProcessWake,
    launcher: impl FnOnce(MediaProcessCommand, MediaProcessWake) -> Result<P, MediaProcessStartError>,
    prepared_hook: impl FnOnce(),
) -> Outcome {
    let cancelled = || decision.load(Ordering::Acquire) == CANCELLED;
    if cancelled() {
        return Ok(None);
    }
    let prepared = (|| {
        let current = SourceIdentity::read(job.operation().input())
            .map_err(QueueJobFailure::SourceUnavailable)?;
        if !job.source_identity().is_reliably_same(&current) {
            return Err(QueueJobFailure::SourceChanged);
        }
        if cancelled() {
            return Ok(None);
        }
        job.operation()
            .prepare(tools, job.media(), job.collision_policy())
            .map(Some)
            .map_err(QueueJobFailure::Preparation)
    })();
    let prepared = match prepared {
        Ok(Some(prepared)) => prepared,
        Ok(None) => return Ok(None),
        Err(_) if cancelled() => return Ok(None),
        Err(error) => return Err(error),
    };
    prepared_hook();
    if decision
        .compare_exchange(
            PREPARING,
            LAUNCH_ACCEPTED,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_err()
    {
        prepared.discard().map_err(|reason| {
            QueueJobFailure::Execution(MediaExecutionFailure::Output {
                reason,
                diagnostic: String::new(),
            })
        })?;
        return Ok(None);
    }
    let mut execution = MediaExecution::new();
    #[cfg(test)]
    let mut temporary = None;
    execution
        .start_prepared_with_launcher(prepared, wake, |command, process_wake| {
            #[cfg(test)]
            {
                temporary = command.arguments().last().map(std::path::PathBuf::from);
            }
            launcher(command, process_wake)
        })
        .map_err(|error| match error {
            MediaExecutionStartError::Process(error) => QueueJobFailure::ProcessStart(error),
            MediaExecutionStartError::Output(reason) => {
                QueueJobFailure::Execution(MediaExecutionFailure::Output {
                    reason,
                    diagnostic: String::new(),
                })
            }
            MediaExecutionStartError::AlreadyRunning => unreachable!("new execution"),
        })?;
    if cancelled() {
        execution.cancel();
    }
    Ok(Some(Launched {
        execution,
        #[cfg(test)]
        temporary,
    }))
}

#[cfg(test)]
mod tests {
    use super::super::{
        MediaQueue,
        test_support::{FakeProcessControl, TestDirectory, media, remux, tools},
    };
    use super::*;
    use crate::queue::{QueueJobState, QueueRunState};
    use ::media::media::process::MediaProcessState;
    use std::{fs, sync::mpsc, time::Duration};

    const TIMEOUT: Duration = Duration::from_secs(10);

    fn wake() -> (MediaProcessWake, mpsc::Receiver<()>) {
        let (sender, receiver) = mpsc::channel();
        (
            MediaProcessWake::new(move |_| {
                let _ = sender.send(());
            }),
            receiver,
        )
    }

    #[test]
    fn held_preparation_cancellation_discards_staging_before_advancing() {
        for stop in [false, true] {
            let directory = TestDirectory::new("held-preparation");
            let (identity, source) = media(&directory, "source.mkv");
            let existing = directory.path().join("existing.mkv");
            fs::write(&existing, b"existing").unwrap();
            let mut queue = MediaQueue::new();
            let first = queue
                .enqueue(&identity, &source, remux(&source, existing.clone()))
                .unwrap();
            let second = queue
                .enqueue(
                    &identity,
                    &source,
                    remux(&source, directory.path().join("second.mkv")),
                )
                .unwrap();
            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let mut hold = Some((held_tx, release_rx));
            let (wake, completed) = wake();
            let (launch_tx, launch_rx) = mpsc::channel();
            let mut prepare = |job: QueuedJob, tools: &MediaTools| {
                let hold = hold.take();
                let tools = tools.clone();
                let launched = launch_tx.clone();
                Preparation::start(wake.clone(), move |decision, process_wake| {
                    prepare_and_launch_with(
                        &job,
                        &tools,
                        decision,
                        process_wake,
                        |_, _| {
                            launched.send(job.id()).unwrap();
                            Ok(FakeProcessControl::running())
                        },
                        || {
                            if let Some((held, release)) = hold {
                                held.send(()).unwrap();
                                release.recv_timeout(TIMEOUT).unwrap();
                            }
                        },
                    )
                })
            };
            let tools = tools(&directory);
            assert!(queue.start_with_preparation(&tools, true, &mut prepare));
            held_rx.recv_timeout(TIMEOUT).unwrap();
            let staging: Vec<_> = fs::read_dir(directory.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.is_dir())
                .collect();
            assert_eq!(staging.len(), 1);
            assert_eq!(queue.active_job(), Some(first));
            assert_eq!(queue.jobs()[0].state(), &QueueJobState::Preparing);
            assert_eq!(queue.pending_count(), 2);
            assert!(!queue.start_with_preparation(&tools, true, &mut prepare));
            if stop {
                assert!(queue.stop_after_current());
            }
            assert!(queue.cancel_current());
            assert!(!queue.cancel_current());
            queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            assert_eq!(queue.active_job(), Some(first));
            assert!(queue.cancellation_pending());
            assert_eq!(queue.jobs()[1].state(), &QueueJobState::Waiting);
            assert!(staging[0].is_dir());
            assert!(launch_rx.try_recv().is_err());
            release_tx.send(()).unwrap();
            completed.recv_timeout(TIMEOUT).unwrap();
            // The worker publishes completion only after disposing its own staging.
            assert!(!staging[0].exists());
            queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            assert_eq!(queue.jobs()[0].state(), &QueueJobState::Cancelled);
            assert!(!queue.cancellation_pending());
            assert_eq!(fs::read(&existing).unwrap(), b"existing");
            assert_eq!(fs::read(&source.path).unwrap(), b"source");
            if stop {
                assert_eq!(queue.run_state(), QueueRunState::Stopped);
                assert_eq!(queue.jobs()[1].state(), &QueueJobState::Waiting);
                assert!(launch_rx.try_recv().is_err());
            } else {
                assert_eq!(queue.active_job(), Some(second));
                assert_eq!(launch_rx.recv_timeout(TIMEOUT).unwrap(), second);
                completed.recv_timeout(TIMEOUT).unwrap();
                queue.poll_with_preparation(Some(&tools), true, &mut prepare);
                assert!(queue.cancel_queue());
                queue.poll_with_preparation(Some(&tools), true, &mut prepare);
                completed.recv_timeout(TIMEOUT).unwrap();
                queue.poll_with_preparation(Some(&tools), true, &mut prepare);
                assert_eq!(queue.jobs()[1].state(), &QueueJobState::Cancelled);
            }
        }
    }

    #[test]
    fn stop_during_preparation_completes_current_without_starting_waiting_job() {
        let directory = TestDirectory::new("stop-preparation");
        let (identity, source) = media(&directory, "source.mkv");
        let output = directory.path().join("first.mkv");
        let mut queue = MediaQueue::new();
        let first = queue
            .enqueue(&identity, &source, remux(&source, output.clone()))
            .unwrap();
        queue
            .enqueue(
                &identity,
                &source,
                remux(&source, directory.path().join("second.mkv")),
            )
            .unwrap();
        let (held_tx, held_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let mut hold = Some((held_tx, release_rx));
        let (wake, completed) = wake();
        let process = FakeProcessControl::running();
        let mut prepare = |job: QueuedJob, tools: &MediaTools| {
            let (held, release) = hold.take().expect("only the current job may prepare");
            let tools = tools.clone();
            let process = process.clone();
            Preparation::start(wake.clone(), move |decision, process_wake| {
                prepare_and_launch_with(
                    &job,
                    &tools,
                    decision,
                    process_wake,
                    |command, _| {
                        fs::write(
                            std::path::PathBuf::from(command.arguments().last().unwrap()),
                            b"complete",
                        )
                        .unwrap();
                        Ok(process)
                    },
                    || {
                        held.send(()).unwrap();
                        release.recv_timeout(TIMEOUT).unwrap();
                    },
                )
            })
        };
        let tools = tools(&directory);
        assert!(queue.start_with_preparation(&tools, true, &mut prepare));
        held_rx.recv_timeout(TIMEOUT).unwrap();
        assert!(queue.stop_after_current());
        assert_eq!(queue.active_job(), Some(first));
        release_tx.send(()).unwrap();
        completed.recv_timeout(TIMEOUT).unwrap();
        queue.poll_with_preparation(Some(&tools), true, &mut prepare);
        assert!(matches!(
            queue.jobs()[0].state(),
            QueueJobState::Running { .. }
        ));
        process.set_state(MediaProcessState::Completed);
        queue.poll_with_preparation(Some(&tools), true, &mut prepare);
        assert!(queue.is_finalizing());
        completed.recv_timeout(TIMEOUT).unwrap();
        queue.poll_with_preparation(Some(&tools), true, &mut prepare);
        assert_eq!(
            queue.jobs()[0].state(),
            &QueueJobState::Completed {
                output: output.clone()
            }
        );
        assert_eq!(queue.jobs()[1].state(), &QueueJobState::Waiting);
        assert_eq!(queue.run_state(), QueueRunState::Stopped);
        assert_eq!(fs::read(output).unwrap(), b"complete");
    }

    // Hold the child/reader drain at the exact boundary before publication, without
    // filesystem timing assumptions or sleeping the queue owner.
    struct HeldDrain {
        process: FakeProcessControl,
        held: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    impl ProcessControl for HeldDrain {
        fn state(&self) -> MediaProcessState {
            self.process.state()
        }
        fn cancel(&self) -> bool {
            self.process.cancel()
        }
        fn diagnostic_stderr(&self) -> String {
            "child diagnostic".into()
        }
        fn take_progress(&self) -> Option<::media::media::progress::MediaProgress> {
            self.process.take_progress()
        }
        fn stop_and_wait(&mut self) {
            self.held.send(()).unwrap();
            self.release.recv_timeout(TIMEOUT).unwrap();
        }
    }

    #[test]
    fn held_finalization_preserves_reservations_and_obeys_advancement_and_shutdown() {
        use crate::app::Application;
        use ::media::media::{output::MediaOutputError, process::MediaProcessFailure};

        // Each case holds the same real settlement path and releases it explicitly.
        for case in [
            "advance",
            "stop",
            "close",
            "cancel",
            "child-failure",
            "cleanup-failure",
            "publish-failure",
        ] {
            let directory = TestDirectory::new(case);
            let (identity, source) = media(&directory, "source.mkv");
            let requested = directory.path().join("first.mkv");
            let selected = directory.path().join("first (1).mkv");
            fs::write(&requested, b"original").unwrap();
            let mut app = Application::default();
            let queue = app.queue.scheduler_mut();
            let first = queue
                .enqueue(&identity, &source, remux(&source, requested.clone()))
                .unwrap();
            let second = queue
                .enqueue(
                    &identity,
                    &source,
                    remux(&source, directory.path().join("second.mkv")),
                )
                .unwrap();
            let (held, entered) = mpsc::channel();
            let (release, resume) = mpsc::channel();
            let (sender, completed) = mpsc::channel();
            let wake = MediaProcessWake::new(move |event| {
                if event == MediaProcessEvent::Terminal {
                    let _ = sender.send(());
                }
            });
            let first_wake = app.queue.execution_wake_for_test(first, wake.clone());
            let queue = app.queue.scheduler_mut();
            let process = FakeProcessControl::running();
            let mut drain = Some(HeldDrain {
                process: process.clone(),
                held,
                release: resume,
            });
            let mut prepare = |job: QueuedJob, tools: &MediaTools| {
                assert_eq!(job.id(), first, "no next preparation before settlement");
                Ok(Preparation::ready(|decision| {
                    prepare_and_launch(&job, tools, decision, first_wake.clone(), |command, _| {
                        fs::write(
                            std::path::PathBuf::from(command.arguments().last().unwrap()),
                            b"finished",
                        )
                        .unwrap();
                        Ok(drain.take().unwrap())
                    })
                }))
            };
            let tools = tools(&directory);
            assert!(queue.start_with_preparation(&tools, true, &mut prepare));
            queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            let staged = queue.temporary_output_path().unwrap().to_path_buf();
            process.set_progress(10);
            if case == "cancel" {
                assert!(queue.cancel_current());
            } else if case == "child-failure" {
                process.set_state(MediaProcessState::Failed(MediaProcessFailure::Exit(Some(
                    7,
                ))));
            } else {
                process.set_state(MediaProcessState::Completed);
                // Cancellation loses once the process has claimed its terminal outcome.
                assert!(!queue.cancel_current());
            }
            queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            entered.recv_timeout(TIMEOUT).unwrap();
            assert_eq!(queue.active_job(), Some(first));
            assert_eq!(queue.pending_count(), 2);
            assert_eq!(
                queue.jobs()[0].state(),
                &QueueJobState::Finalizing {
                    output: selected.clone()
                }
            );
            assert_eq!(queue.active_progress().unwrap().fraction, Some(1.0));
            assert!(!queue.cancel_current());
            assert!(!queue.can_edit());
            assert!(!queue.start_with_preparation(&tools, true, &mut prepare));
            assert!(
                matches!(MediaQueue::validate_unreserved_destination(&selected, queue.pending_jobs()), Err(crate::queue::QueueEnqueueError::DestinationReserved(id)) if id == first)
            );
            assert!(staged.exists());
            assert!(!selected.exists());
            assert!(completed.try_recv().is_err());
            queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            assert!(queue.is_finalizing());
            assert_eq!(queue.jobs()[1].state(), &QueueJobState::Waiting);
            if case == "cleanup-failure" {
                fs::remove_file(&staged).unwrap();
                fs::create_dir(&staged).unwrap();
                fs::write(staged.join("unrelated"), b"keep").unwrap();
            } else if case == "publish-failure" {
                fs::remove_file(&staged).unwrap();
            } else if case != "cancel" && case != "child-failure" {
                // Another writer claims the selected numbered destination after preparation.
                fs::write(&selected, b"late collision").unwrap();
            }
            if case == "close" {
                assert!(app.begin_shutdown());
                assert!(!app.poll_shutdown(MediaProcessWake::default));
            } else if case != "advance" {
                assert!(queue.stop_after_current());
            }
            release.send(()).unwrap();
            completed.recv_timeout(TIMEOUT).unwrap();
            assert!(completed.try_recv().is_err());
            if case == "close" {
                assert!(app.poll_shutdown(MediaProcessWake::default));
            } else {
                let mut next = |job: QueuedJob, tools: &MediaTools| {
                    assert_eq!(case, "advance");
                    assert_eq!(job.id(), second);
                    Ok(Preparation::ready(|decision| {
                        prepare_and_launch(&job, tools, decision, wake.clone(), |_, _| {
                            Ok(FakeProcessControl::running())
                        })
                    }))
                };
                app.queue
                    .scheduler_mut()
                    .poll_with_preparation(Some(&tools), true, &mut next);
            }
            let queue = app.queue.scheduler_mut();
            let published = directory.path().join("first (2).mkv");
            match case {
                "cancel" => assert_eq!(queue.jobs()[0].state(), &QueueJobState::Cancelled),
                "child-failure" => assert!(
                    matches!(queue.jobs()[0].state(), QueueJobState::Failed(QueueJobFailure::Execution(MediaExecutionFailure::Process { reason: MediaProcessFailure::Exit(Some(7)), diagnostic })) if diagnostic == "child diagnostic")
                ),
                "cleanup-failure" => {
                    assert!(matches!(
                        queue.jobs()[0].state(),
                        QueueJobState::Failed(QueueJobFailure::Execution(
                            MediaExecutionFailure::Output {
                                reason: MediaOutputError::TemporaryOutputNotFile(_),
                                ..
                            }
                        ))
                    ));
                    assert_eq!(fs::read(staged.join("unrelated")).unwrap(), b"keep");
                }
                "publish-failure" => assert!(matches!(
                    queue.jobs()[0].state(),
                    QueueJobState::Failed(QueueJobFailure::Execution(
                        MediaExecutionFailure::Output {
                            reason: MediaOutputError::TemporaryOutputMissing(_),
                            ..
                        }
                    ))
                )),
                _ => {
                    assert_eq!(
                        queue.jobs()[0].state(),
                        &QueueJobState::Completed {
                            output: published.clone()
                        }
                    );
                    assert_eq!(fs::read(&published).unwrap(), b"finished");
                    assert_eq!(fs::read(&selected).unwrap(), b"late collision");
                }
            }
            assert_eq!(fs::read(&requested).unwrap(), b"original");
            if matches!(
                case,
                "cancel" | "child-failure" | "cleanup-failure" | "publish-failure"
            ) {
                assert!(!published.exists());
                assert!(!selected.exists());
            }
            if case != "cleanup-failure" {
                assert!(!staged.parent().unwrap().exists());
            }
            if case == "advance" {
                assert_eq!(queue.active_job(), Some(second));
                assert!(queue.active_progress().is_none());
                // Settle the next fixture before its temporary directory is removed.
                let mut no_more = |_: QueuedJob, _: &MediaTools| panic!("unexpected third job");
                queue.poll_with_preparation(Some(&tools), true, &mut no_more);
                assert!(queue.cancel_queue());
                queue.poll_with_preparation(Some(&tools), true, &mut no_more);
                completed.recv_timeout(TIMEOUT).unwrap();
                queue.poll_with_preparation(Some(&tools), true, &mut no_more);
            } else {
                assert_eq!(queue.active_job(), None);
                assert_eq!(
                    queue.jobs()[1].state(),
                    &if case == "close" {
                        QueueJobState::Cancelled
                    } else {
                        QueueJobState::Waiting
                    }
                );
            }
            assert_eq!(queue.run_state(), QueueRunState::Stopped);
        }
    }

    #[test]
    fn background_preparation_rechecks_source_and_destination_after_dispatch() {
        for change_source in [false, true] {
            let directory = TestDirectory::new("prepare-revalidation");
            let (identity, source) = media(&directory, "source.mkv");
            let parent = directory.path().join("output");
            fs::create_dir(&parent).unwrap();
            let mut queue = MediaQueue::new();
            queue
                .enqueue(&identity, &source, remux(&source, parent.join("first.mkv")))
                .unwrap();
            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let mut hold = Some((held_tx, release_rx));
            let (wake, completed) = wake();
            let mut prepare = |job: QueuedJob, tools: &MediaTools| {
                let (held, release) = hold.take().unwrap();
                let tools = tools.clone();
                Preparation::start(wake.clone(), move |decision, process_wake| {
                    held.send(()).unwrap();
                    release.recv_timeout(TIMEOUT).unwrap();
                    prepare_and_launch::<FakeProcessControl>(
                        &job,
                        &tools,
                        decision,
                        process_wake,
                        |_, _| panic!("rejected job must not launch"),
                    )
                })
            };
            let tools = tools(&directory);
            assert!(queue.start_with_preparation(&tools, true, &mut prepare));
            held_rx.recv_timeout(TIMEOUT).unwrap();
            if change_source {
                fs::write(&source.path, b"changed source bytes").unwrap();
            } else {
                fs::remove_dir(&parent).unwrap();
            }
            release_tx.send(()).unwrap();
            completed.recv_timeout(TIMEOUT).unwrap();
            queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            assert!(if change_source {
                matches!(
                    queue.jobs()[0].state(),
                    QueueJobState::Failed(QueueJobFailure::SourceChanged)
                )
            } else {
                matches!(
                    queue.jobs()[0].state(),
                    QueueJobState::Failed(QueueJobFailure::Preparation(_))
                )
            });
            assert_eq!(queue.run_state(), QueueRunState::Stopped);
            assert!(!parent.join("first.mkv").exists());
        }
    }

    #[test]
    fn preparation_handoff_preserves_early_and_late_terminal_wakes() {
        for early in [false, true] {
            let directory = TestDirectory::new("preparation-wake");
            let (identity, source) = media(&directory, "source.mkv");
            let output = directory.path().join("output.mkv");
            let mut queue = MediaQueue::new();
            queue
                .enqueue(&identity, &source, remux(&source, output.clone()))
                .unwrap();
            let (sender, notifications) = mpsc::channel();
            let mut owner = crate::progress_wake::MediaProgressWakeOwner::new(move || {
                let _ = sender.send(());
            });
            let (process_tx, process_rx) = mpsc::channel();
            let process = FakeProcessControl::running();
            let mut prepare = |job: QueuedJob, tools: &MediaTools| {
                let tools = tools.clone();
                let process = process.clone();
                let process_tx = process_tx.clone();
                Preparation::start(owner.begin(), move |decision, process_wake| {
                    prepare_and_launch(
                        &job,
                        &tools,
                        decision,
                        process_wake,
                        |command, process_wake| {
                            fs::write(
                                std::path::PathBuf::from(command.arguments().last().unwrap()),
                                b"complete",
                            )
                            .unwrap();
                            if early {
                                process.set_state(MediaProcessState::Completed);
                                process_wake.notify(MediaProcessEvent::Terminal);
                            }
                            process_tx.send(process_wake).unwrap();
                            Ok(process)
                        },
                    )
                })
            };
            let tools = tools(&directory);
            assert!(queue.start_with_preparation(&tools, true, &mut prepare));
            let process_wake = process_rx.recv_timeout(TIMEOUT).unwrap();
            notifications.recv_timeout(TIMEOUT).unwrap();
            queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            if !early {
                assert!(matches!(
                    queue.jobs()[0].state(),
                    QueueJobState::Running { .. }
                ));
                process.set_state(MediaProcessState::Completed);
                process_wake.notify(MediaProcessEvent::Terminal);
                notifications.recv_timeout(TIMEOUT).unwrap();
                queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            }
            assert!(queue.is_finalizing());
            notifications.recv_timeout(TIMEOUT).unwrap();
            queue.poll_with_preparation(Some(&tools), true, &mut prepare);
            assert_eq!(
                queue.jobs()[0].state(),
                &QueueJobState::Completed {
                    output: output.clone()
                }
            );
            assert_eq!(queue.run_state(), QueueRunState::Stopped);
            assert_eq!(fs::read(output).unwrap(), b"complete");
        }
    }
}

//! Renderer-independent application composition and workflow state.

#[cfg(any(windows, test))]
pub(crate) mod audio_extract;
#[cfg(any(windows, test))]
pub(crate) mod audio_mix;
#[cfg(any(windows, test))]
pub(crate) mod background;
pub(crate) mod batch;
pub use batch::{BatchAvailability, BatchItemId, BatchReadiness};
pub(crate) mod dialogs;
pub(crate) mod discovery;
pub(crate) mod editor;
pub(crate) mod queue;
#[cfg(any(windows, test))]
pub(crate) mod remux;
pub use queue::QueueAction;
pub(crate) mod frame_capture;
mod navigation;
pub(crate) mod source;
#[cfg(any(windows, test))]
pub(crate) mod upscale;
pub use navigation::{
    BatchOrigin, NavigationState, Operation, QueueEditOrigin, SettingsOrigin, ShellOrigin,
};

#[derive(Default)]
pub struct Application {
    navigation: NavigationState,
    shutdown: Option<Shutdown>,
    navigation_revision: u64,
    pub(crate) settings: crate::settings::AppSettings,
    pub(crate) discovery: discovery::MediaToolsDiscovery,
    pub(crate) source: source::SourceSession,
    pub(crate) source_entry: Option<queue::entries::QueueEntryId>,
    pub(crate) source_entry_return: Option<ShellOrigin>,
    pub(crate) source_entry_stack: Vec<source::SourceEntrySelection>,
    pub(crate) pending_source_entry: Option<source::PendingSourceEntry>,
    pub(crate) frame_work: frame_capture::FrameCaptureWork,
    pub(crate) queue: queue::QueueWorkflow,
    queue_edit: Option<queue::QueueEditState>,
    pub(crate) batch_setup: Option<batch::BatchSetupState>,
    pub(crate) batch_edit: Option<batch::BatchEditState>,
    batch_inspection: Option<batch::BatchInspectionSession>,
    pub(crate) queue_confirmation: Option<Operation>,
    pub(crate) queue_action_error: Option<String>,
    pub(crate) operation_action_error: Option<(Operation, crate::media::error::MediaError)>,
}

// Retain the active identity to report its actual terminal outcome, including a
// completion or failure that raced the cancellation request.
struct Shutdown {
    active_job: Option<crate::queue::JobId>,
}

impl Application {
    pub(crate) fn is_closing(&self) -> bool {
        self.shutdown.is_some()
    }

    pub(crate) fn begin_shutdown(&mut self) -> bool {
        if self.is_closing() {
            return false;
        }
        self.shutdown = Some(Shutdown {
            active_job: self.queue.scheduler().active_job(),
        });
        self.queue.cancel();
        self.frame_work.begin_shutdown();
        self.cancel_batch_inspection_for_shutdown();
        #[cfg(any(windows, test))]
        self.queue.cancel_inspection();
        true
    }

    pub(crate) fn poll_shutdown(
        &mut self,
        wake: impl FnMut() -> crate::media::process::MediaProcessWake,
    ) -> bool {
        debug_assert!(self.is_closing());
        self.poll_media_queue(wake);
        self.discovery.poll();
        self.source.poll();
        self.queue.poll_inspection();
        self.poll_batch_inspection_for_shutdown();
        let frame_settled = self.frame_work.poll_shutdown();
        !self.queue.scheduler().is_running()
            && frame_settled
            && !self.source.is_inspecting()
            && !self.batch_inspecting()
            && !self.queue_is_inspecting()
            && !self.discovery.is_pending()
    }

    fn queue_is_inspecting(&self) -> bool {
        #[cfg(any(windows, test))]
        {
            self.queue.is_inspecting()
        }
        #[cfg(not(any(windows, test)))]
        {
            false
        }
    }

    pub(crate) fn shutdown_failure(&self) -> Option<&crate::queue::QueueJobFailure> {
        let id = self.shutdown.as_ref()?.active_job?;
        self.queue.scheduler().jobs().iter().find_map(|job| {
            if job.id() == id
                && let crate::queue::QueueJobState::Failed(error) = job.state()
            {
                Some(error)
            } else {
                None
            }
        })
    }

    #[cfg(any(windows, test))]
    pub(crate) fn with_settings(settings: crate::settings::AppSettings) -> Self {
        let mut app = Self {
            settings,
            ..Self::default()
        };
        if app.settings.interface.startup_view == crate::settings::StartupView::Queue {
            app.enter_queue();
        }
        app
    }

    /// Count every unfinished scheduler job and every pre-admission queue entry once.
    /// `MediaQueue::pending_count` already includes both Waiting and Running jobs.
    #[cfg(any(windows, test))]
    pub(crate) fn unfinished_work_count(&self) -> usize {
        self.queue.scheduler().pending_count() + self.queue.pending_entry_count()
    }

    /// Preserve the existing single-file Process now action until U09.4 moves
    /// workspace submission to the unified Start command.
    #[cfg(any(windows, test))]
    pub(crate) fn source_entry_process_now_allowed(
        &self,
        id: queue::entries::QueueEntryId,
    ) -> bool {
        self.source_entry == Some(id)
            && matches!(self.navigation(), NavigationState::SourceWorkspace { .. })
            && self
                .queue
                .entries
                .pending_ids()
                .any(|pending| pending == id)
            && self.queue.scheduler().pending_count() == 0
            && self.queue.scheduler().can_edit()
            && self.queue.entry_is_editable(id)
            && self.queue_start_allowed()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn process_source_entry_now(
        &mut self,
        id: queue::entries::QueueEntryId,
        wake: impl FnMut() -> crate::media::process::MediaProcessWake,
    ) -> bool {
        if !self.source_entry_process_now_allowed(id) {
            return false;
        }
        let Some(tools) = self.discovery.ready().cloned() else {
            return false;
        };
        match self.queue.process_entry_now(
            id,
            self.discovery.upscale_capabilities(),
            &tools,
            self.discovery.settled_capabilities().is_some(),
            wake,
        ) {
            Ok(started) => {
                if !started {
                    self.queue_action_error = Some(
                        "The entry was admitted, but the queue could not start. Start it from Queue."
                            .to_owned(),
                    );
                }
                true
            }
            Err(error) => {
                self.queue_action_error = Some(error);
                false
            }
        }
    }

    pub(crate) fn queue_start_allowed(&self) -> bool {
        !self.is_closing() && !self.frame_work.copy_active() && self.discovery.ready().is_some()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn clipboard_start_allowed(&self) -> bool {
        !self.is_closing()
            && !self.frame_work.copy_active()
            && !self.queue.scheduler().is_started()
            && !self.queue.scheduler().is_running()
            && self.discovery.ready().is_some()
    }
}

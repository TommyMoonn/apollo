//! Renderer-independent application composition and workflow state.

mod audio_extract;
pub mod audio_mix;
pub mod background;
pub mod dialogs;
pub mod discovery;
mod editor;
pub use editor::OperationEditorState;
pub mod queue;
mod remux;
pub use queue::QueueAction;
pub mod frame_capture;
mod navigation;
pub(crate) mod source;
pub mod upscale;
pub use navigation::{NavigationState, Operation, SettingsOrigin, ShellOrigin};

#[derive(Default)]
pub struct Application {
    navigation: NavigationState,
    shutdown: Option<Shutdown>,
    navigation_revision: u64,
    pub(crate) settings: crate::settings::AppSettings,
    pub(crate) discovery: discovery::MediaToolsDiscovery,
    pub(crate) source_error: Option<::media::media::error::MediaError>,
    pub(crate) session_ids: source::SessionIds,
    pub(crate) source_entry: Option<queue::entries::QueueEntryId>,
    pub(crate) source_entry_return: Option<ShellOrigin>,
    pub(crate) source_entry_stack: Vec<source::SourceEntrySelection>,
    pub(crate) pending_source_entry: Option<source::PendingSourceEntry>,
    pub(crate) frame_work: frame_capture::FrameCaptureWork,
    pub(crate) queue: queue::QueueWorkflow,
    pub(crate) queue_action_error: Option<String>,
    pub(crate) operation_action_error: Option<(Operation, ::media::media::error::MediaError)>,
}

// Retain the active identity to report its actual terminal outcome, including a
// completion or failure that raced the cancellation request.
struct Shutdown {
    active_job: Option<crate::queue::JobId>,
}

impl Application {
    pub fn is_closing(&self) -> bool {
        self.shutdown.is_some()
    }

    pub fn begin_shutdown(&mut self) -> bool {
        if self.is_closing() {
            return false;
        }
        self.shutdown = Some(Shutdown {
            active_job: self.queue.scheduler().active_job(),
        });
        self.queue.cancel();
        self.pending_source_entry = None;
        self.frame_work.begin_shutdown();
        self.queue.cancel_inspection();
        self.discovery.begin_shutdown();
        true
    }

    pub fn poll_shutdown(
        &mut self,
        wake: impl FnMut() -> ::media::media::process::MediaProcessWake,
    ) -> bool {
        debug_assert!(self.is_closing());
        self.poll_media_queue(wake);
        self.discovery.poll();
        self.queue.poll_inspection(None, None);
        self.queue.entries.poll_readiness();
        let frame_settled = self.frame_work.poll_shutdown();
        !self.queue.scheduler().is_running()
            && frame_settled
            && !self.queue_is_inspecting()
            && !self.discovery.is_pending()
            && !self.queue.entries.readiness_active()
            && !self.admission_active()
    }

    fn queue_is_inspecting(&self) -> bool {
        self.queue.is_inspecting()
    }

    pub fn shutdown_failure(&self) -> Option<&crate::queue::QueueJobFailure> {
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

    pub fn with_settings(settings: crate::settings::AppSettings) -> Self {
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
    pub fn unfinished_work_count(&self) -> usize {
        self.queue.scheduler().pending_count() + self.queue.pending_entry_count()
    }

    pub fn has_unfinished_work(&self) -> bool {
        self.unfinished_work_count() > 0
    }

    #[cfg(test)]
    pub(crate) fn queue_start_allowed(&self) -> bool {
        !self.is_closing() && !self.frame_work.copy_active() && self.discovery.ready().is_some()
    }

    pub(crate) fn clipboard_start_allowed(&self) -> bool {
        !self.is_closing()
            && !self.frame_work.copy_active()
            && !self.queue.scheduler().is_started()
            && !self.queue.scheduler().is_running()
            && self.discovery.ready().is_some()
    }
}

impl Application {
    pub fn settings(&self) -> &crate::settings::AppSettings {
        &self.settings
    }
    pub fn settings_mut(&mut self) -> &mut crate::settings::AppSettings {
        &mut self.settings
    }
    pub fn discovery(&self) -> &discovery::MediaToolsDiscovery {
        &self.discovery
    }
    pub fn start_discovery(&mut self, wake: impl Fn() + Send + Sync + 'static) -> bool {
        !self.is_closing() && self.discovery.start(wake)
    }
    pub fn source_error(&self) -> Option<&::media::media::error::MediaError> {
        self.source_error.as_ref()
    }
    pub fn operation_action_error(
        &self,
    ) -> Option<&(Operation, ::media::media::error::MediaError)> {
        self.operation_action_error.as_ref()
    }
    pub fn queue_action_error(&self) -> Option<&String> {
        self.queue_action_error.as_ref()
    }
    pub fn queue_action_error_mut(&mut self) -> &mut Option<String> {
        &mut self.queue_action_error
    }
    pub fn playback_active(&self) -> bool {
        self.frame_work.playback_active()
    }
    pub fn copy_active(&self) -> bool {
        self.frame_work.copy_active()
    }
}

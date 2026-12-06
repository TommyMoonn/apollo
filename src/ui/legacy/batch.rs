//! Batch presentation and native effects.
#[cfg(test)]
use super::state::EditorPresentation;
use super::{ApolloApp, completion_wake};
#[cfg(test)]
use crate::app::batch::BatchEditTarget;
use std::path::PathBuf;

impl ApolloApp {
    pub(super) fn start_batch_paths(&mut self, paths: Vec<PathBuf>) -> bool {
        if paths.is_empty() || !self.file_intake_enabled() {
            return false;
        }
        if paths.len() == 1 {
            self.load_media_path(&paths[0]);
            return true;
        }
        let previous = self.core.navigation();
        if !self
            .core
            .start_batch_paths(paths, completion_wake(&self.egui_context))
        {
            return false;
        }
        self.batch_editor_presentation = None;
        self.suspend_frame_capture_support_from(previous);
        true
    }

    pub(super) fn append_batch_paths(&mut self, paths: Vec<PathBuf>) -> bool {
        self.core
            .append_batch_paths(paths, completion_wake(&self.egui_context))
    }

    #[cfg(test)]
    pub(super) fn begin_batch_edit(&mut self, target: BatchEditTarget) -> bool {
        if !self.core.begin_batch_edit(target) {
            return false;
        }
        self.batch_editor_presentation = self
            .core
            .batch_edit
            .as_ref()
            .map(|edit| EditorPresentation::new(&edit.media));
        self.schedule_active_frame_capture_support();
        true
    }

    #[cfg(test)]
    pub(super) fn finish_batch_edit(&mut self) -> bool {
        if !self.core.finish_batch_edit() {
            return false;
        }
        self.cancel_frame_capture_support();
        self.batch_editor_presentation = None;
        true
    }

    #[cfg(test)]
    pub(super) fn save_batch_edit(&mut self) -> bool {
        if !self.core.save_batch_edit() {
            return false;
        }
        self.cancel_frame_capture_support();
        self.batch_editor_presentation = None;
        true
    }

    #[cfg(test)]
    pub(super) fn finish_batch_setup(&mut self) -> bool {
        if !self.core.finish_batch_setup() {
            return false;
        }
        self.batch_editor_presentation = None;
        self.schedule_active_frame_capture_support();
        true
    }
}

//! Queue-backed source selection and replacement.
use ::media::media::model::MediaFile;
use std::path::Path;
#[derive(Clone, Copy)]
pub(crate) struct SourceEntrySelection {
    pub(crate) entry: Option<super::queue::entries::QueueEntryId>,
    pub(crate) fix_origin: Option<super::queue::FixOrigin>,
    pub(crate) return_to: Option<super::ShellOrigin>,
}

#[derive(Default)]
pub(crate) struct SessionIds(u64);
impl SessionIds {
    pub(crate) fn allocate(&mut self) -> u64 {
        self.0 = self
            .0
            .checked_add(1)
            .expect("Apollo session identifier space is exhausted");
        self.0
    }
}

impl super::Application {
    pub(super) fn select_source_entry(
        &mut self,
        next: Option<super::queue::entries::QueueEntryId>,
    ) {
        if self.source_entry != next {
            if let Some(editor) = self.source_workspace_editor_any_mut() {
                editor.frame_capture.preview.discard_history();
            }
            self.source_entry = next;
        }
    }

    #[cfg(test)]
    pub(crate) fn open_test_source(
        &mut self,
        identity: ::media::media::intake::SourceIdentity,
        media: MediaFile,
        operation: super::Operation,
    ) -> super::queue::entries::QueueEntryId {
        let mut editor = super::editor::OperationEditorState::seeded(
            self.session_ids.allocate(),
            Some(identity.clone()),
            media,
            operation,
            self.settings.operations,
        );
        if let Some(directory) = self.settings.output_seed() {
            editor.seed_output_directory(&directory);
        }
        let id = self.queue.entries.insert_ready(identity, editor).unwrap();
        self.select_source_entry(Some(id));
        self.show_workspace(operation);
        id
    }

    pub(crate) fn source_workspace_editor(&self) -> Option<&super::editor::OperationEditorState> {
        self.source_entry.and_then(|id| self.queue.entry_editor(id))
    }

    pub(crate) fn source_workspace_operation(&self) -> super::Operation {
        self.source_workspace_editor()
            .map(|editor| editor.active_operation)
            .or_else(|| {
                self.source_entry
                    .and_then(|id| self.queue.entries.operation(id))
            })
            .unwrap_or_else(|| self.settings.initial_operation())
    }

    #[cfg(test)]
    pub(crate) fn source_workspace_editor_mut(
        &mut self,
    ) -> Option<&mut super::editor::OperationEditorState> {
        let id = self.source_entry?;
        let editor = self.queue.entry_editor_mut(id)?;
        self.queue_action_error = None;
        Some(editor)
    }

    pub(crate) fn source_workspace_editor_any_mut(
        &mut self,
    ) -> Option<&mut super::editor::OperationEditorState> {
        self.source_entry
            .and_then(|id| self.queue.entry_editor_any_mut(id))
    }

    pub fn source_workspace_media(&self) -> Option<&MediaFile> {
        self.source_workspace_editor().map(|editor| &editor.media)
    }

    pub fn source_workspace_path(&self) -> Option<&Path> {
        self.source_entry.and_then(|id| self.queue.entry_path(id))
    }

    pub fn source_workspace_session_id(&self) -> Option<u64> {
        self.source_entry
            .and_then(|id| self.queue.entries.session_id(id))
    }

    pub fn source_workspace_is_inspecting(&self) -> bool {
        if !matches!(
            self.navigation(),
            super::NavigationState::SourceWorkspace { .. }
        ) {
            return false;
        }
        self.source_entry
            .is_some_and(|id| self.queue.entry_is_inspecting(id))
    }

    pub fn source_workspace_error(&self) -> Option<String> {
        self.source_entry
            .and_then(|id| self.queue.entry_error(id))
            .map(str::to_owned)
    }

    pub fn source_workspace_can_retry_inspection(&self) -> bool {
        self.source_entry
            .is_some_and(|id| self.can_retry_inspection(id))
    }

    #[cfg(test)]
    pub(crate) fn source_workspace_is_reinspecting(&self) -> bool {
        self.source_entry
            .is_some_and(|id| self.queue.entries.is_reinspecting(id))
    }

    pub fn source_workspace_can_select_operation(&self) -> bool {
        self.source_entry
            .is_some_and(|id| self.queue.entries.can_edit(id))
    }

    pub fn source_workspace_is_editable(&self) -> bool {
        self.source_entry
            .is_some_and(|id| self.queue.entries.can_edit(id))
    }

    pub fn source_workspace_entry_id(&self) -> Option<super::queue::entries::QueueEntryId> {
        self.source_entry
    }

    pub fn source_workspace_return_to(&self) -> Option<super::ShellOrigin> {
        self.source_entry_return
    }

    pub(crate) fn inspection_priority(&self) -> Option<super::queue::entries::QueueEntryId> {
        if matches!(
            self.navigation(),
            super::NavigationState::SourceWorkspace { .. }
        ) {
            self.source_entry
        } else {
            None
        }
    }

    /// A provisional alias may resolve to an existing draft. Redirect only
    /// references to the retired entry, retaining the existing editor and route.
    pub(crate) fn reconcile_source_merges(&mut self) -> bool {
        use super::{NavigationState, SettingsOrigin, ShellOrigin};
        let merges = self.queue.entries.take_merges();
        let mut changed = false;
        for (retired, retained) in merges {
            for selection in &mut self.source_entry_stack {
                if selection.entry == Some(retired) {
                    selection.entry = Some(retained);
                }
            }
            if self.source_entry != Some(retired) {
                continue;
            }
            self.select_source_entry(Some(retained));
            let Some(operation) = self.queue.entries.operation(retained) else {
                continue;
            };
            let origin = ShellOrigin::SourceWorkspace {
                active_operation: operation,
            };
            match self.navigation() {
                NavigationState::SourceWorkspace { .. } => self.show_workspace(operation),
                NavigationState::Queue {
                    origin: ShellOrigin::SourceWorkspace { .. },
                } => self.show_queue(origin),
                NavigationState::Settings {
                    origin: SettingsOrigin::Shell(ShellOrigin::SourceWorkspace { .. }),
                } => self.set_navigation(NavigationState::Settings {
                    origin: SettingsOrigin::Shell(origin),
                }),
                NavigationState::Settings {
                    origin: SettingsOrigin::Queue(ShellOrigin::SourceWorkspace { .. }),
                } => self.set_navigation(NavigationState::Settings {
                    origin: SettingsOrigin::Queue(origin),
                }),
                _ => {}
            }
            self.settings.remember_operation(operation);
            changed = true;
        }
        changed
    }

    /// One admission gate for native selection and external file drops.
    /// Missing media tools do not block intake: new entries wait, named, until
    /// discovery succeeds, and inspection then resumes without starting work.
    pub fn can_accept_source_paths(&self) -> bool {
        !self.is_closing()
            && matches!(
                self.navigation(),
                super::NavigationState::NoSource
                    | super::NavigationState::SourceWorkspace { .. }
                    | super::NavigationState::Queue { .. }
            )
            && !self.frame_work.copy_active()
    }

    pub(crate) fn accept_source_paths(
        &mut self,
        origin: super::dialogs::InputDialogOrigin,
        paths: Vec<std::path::PathBuf>,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) {
        if !origin.is_current(self)
            || !origin.source_intake_allowed
            || !self.can_accept_source_paths()
        {
            return;
        }
        self.queue_action_error = None;
        let Some(path) = paths.first().cloned() else {
            return;
        };
        let tools = self.discovery.ready().cloned();
        // Queue-origin intake never navigates away. Multi-file intake from any
        // shell is represented by the same queue entries and inspection owner.
        let queue_origin = self.queue_origin().or_else(|| match self.navigation() {
            super::NavigationState::SourceWorkspace { active_operation } => {
                Some(super::ShellOrigin::SourceWorkspace { active_operation })
            }
            super::NavigationState::NoSource => Some(super::ShellOrigin::NoSource),
            _ => None,
        });
        if self.queue_origin().is_some() || paths.len() > 1 {
            let origin = queue_origin.unwrap_or(super::ShellOrigin::NoSource);
            let session_ids = (0..paths.len())
                .map(|_| self.session_ids.allocate())
                .collect();
            let operation = self.settings.initial_operation();
            let result = self.queue.import_paths(
                paths,
                super::queue::QueueImportSeed {
                    session_ids,
                    operation,
                    defaults: self.settings.operations,
                    output_directory: self.settings.intake_output_seed(),
                },
                tools,
                wake,
            );
            if let Err(error) = result {
                self.queue_action_error = Some(error);
                return;
            }
            self.settings.remember_source(&path);
            self.settings.remember_operation(operation);
            self.source_error = None;
            self.show_queue(origin);
            self.queue.poll_inspection(self.discovery.ready(), None);
            self.reconcile_source_merges();
            return;
        }

        self.operation_action_error = None;
        let operation = self.source_workspace_operation();
        let ids = self.queue.import_paths(
            paths,
            super::queue::QueueImportSeed {
                session_ids: vec![self.session_ids.allocate()],
                operation,
                defaults: self.settings.operations,
                output_directory: self.settings.intake_output_seed(),
            },
            tools,
            wake,
        );
        let id = match ids {
            Ok(ids) => ids[0],
            Err(error) => {
                self.queue_action_error = Some(error);
                return;
            }
        };
        self.settings.remember_source(&path);
        self.source_error = None;
        let operation = self.queue.entries.operation(id).unwrap_or(operation);
        if self.source_entry != Some(id) {
            self.frame_work.cancel_playback();
            self.frame_work.cancel_copy();
            self.frame_work.cancel_preview();
            self.frame_work.cancel_index();
        }
        self.select_source_entry(Some(id));
        self.show_workspace(operation);
        self.settings.remember_operation(operation);
        let selected = self.inspection_priority();
        self.queue.poll_inspection(self.discovery.ready(), selected);
        self.reconcile_source_merges();
    }
}

#[cfg(test)]
mod tests;

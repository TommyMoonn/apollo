//! Queue-backed source selection and replacement.
use ::media::media::model::MediaFile;
use std::path::Path;
#[derive(Clone, Copy)]
pub(crate) struct SourceEntrySelection {
    pub(crate) entry: Option<super::queue::entries::QueueEntryId>,
    pub(crate) return_to: Option<super::ShellOrigin>,
}

#[allow(
    dead_code,
    reason = "Pending source replacement is consumed by the Windows GPUI workspace and exercised by shared tests."
)]
#[derive(Clone, Copy)]
pub(crate) struct PendingSourceEntry {
    pub(crate) id: super::queue::entries::QueueEntryId,
    pub(crate) selected_entry: Option<super::queue::entries::QueueEntryId>,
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
        self.source_entry = Some(id);
        self.pending_source_entry = None;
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
        self.source_workspace_editor()
            .map(|editor| editor.session_id)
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

    pub fn source_workspace_is_editable(&self) -> bool {
        self.source_entry
            .is_some_and(|id| self.queue.entry_is_editable(id))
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
            self.pending_source_entry
                .map(|pending| pending.id)
                .or(self.source_entry)
        } else {
            None
        }
    }

    pub(crate) fn settle_pending_source_entry(&mut self) -> bool {
        use super::{NavigationState, SettingsOrigin, ShellOrigin};

        #[derive(Clone, Copy)]
        enum ReturnRoute {
            Workspace(super::Operation),
            Queue(super::Operation),
            SettingsShell(super::Operation),
            SettingsQueue(super::Operation),
        }

        let Some(pending) = self.pending_source_entry else {
            return false;
        };
        if self.source_entry != pending.selected_entry {
            self.pending_source_entry = None;
            return true;
        }
        let route = match self.navigation() {
            NavigationState::SourceWorkspace { active_operation } => {
                Some(ReturnRoute::Workspace(active_operation))
            }
            NavigationState::Queue {
                origin: ShellOrigin::SourceWorkspace { active_operation },
            } => Some(ReturnRoute::Queue(active_operation)),
            NavigationState::Settings {
                origin: SettingsOrigin::Shell(ShellOrigin::SourceWorkspace { active_operation }),
            } => Some(ReturnRoute::SettingsShell(active_operation)),
            NavigationState::Settings {
                origin: SettingsOrigin::Queue(ShellOrigin::SourceWorkspace { active_operation }),
            } => Some(ReturnRoute::SettingsQueue(active_operation)),
            _ => None,
        };
        let Some(route) = route else {
            self.pending_source_entry = None;
            return true;
        };

        if self.queue.entry_editor(pending.id).is_some() {
            let operation = match route {
                ReturnRoute::Workspace(operation)
                | ReturnRoute::Queue(operation)
                | ReturnRoute::SettingsShell(operation)
                | ReturnRoute::SettingsQueue(operation) => operation,
            };
            self.frame_work.cancel_playback();
            self.frame_work.cancel_copy();
            self.frame_work.cancel_preview();
            self.frame_work.cancel_index();
            if let Some(editor) = self.queue.entry_editor_mut(pending.id) {
                editor.active_operation = operation;
            }
            self.source_entry = Some(pending.id);
            self.source_entry_return = pending.return_to;
            self.pending_source_entry = None;

            self.queue_action_error = None;
            self.operation_action_error = None;
            match route {
                ReturnRoute::Workspace(_) => self.show_workspace(operation),
                ReturnRoute::Queue(_) => self.show_queue(ShellOrigin::SourceWorkspace {
                    active_operation: operation,
                }),
                ReturnRoute::SettingsShell(_) => {
                    self.set_navigation(NavigationState::Settings {
                        origin: SettingsOrigin::Shell(ShellOrigin::SourceWorkspace {
                            active_operation: operation,
                        }),
                    });
                }
                ReturnRoute::SettingsQueue(_) => {
                    self.set_navigation(NavigationState::Settings {
                        origin: SettingsOrigin::Queue(ShellOrigin::SourceWorkspace {
                            active_operation: operation,
                        }),
                    });
                }
            }
            self.settings.remember_operation(operation);
            return true;
        }
        if !self.queue.entry_is_inspecting(pending.id) {
            if let Some(reason) = self.queue.entry_error(pending.id) {
                self.queue_action_error =
                    Some(format!("Could not inspect the replacement file: {reason}"));
            }
            self.pending_source_entry = None;
            return true;
        }
        false
    }

    /// One admission gate for native selection and external file drops.
    pub fn can_accept_source_paths(&self) -> bool {
        self.source_intake_route_allowed()
            && !matches!(
                self.discovery.state(),
                super::discovery::MediaToolsState::Unavailable(_)
            )
    }

    fn source_intake_route_allowed(&self) -> bool {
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
        // A picker opened during discovery can return after a missing-tool result.
        // Retain that selection for retry instead of silently discarding it.
        if !origin.is_current(self)
            || !origin.source_intake_allowed
            || !self.source_intake_route_allowed()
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
                    output_directory: self.settings.output_seed(),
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
            self.pending_source_entry = None;
            self.show_queue(origin);
            self.queue.poll_inspection(self.discovery.ready(), None);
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
                output_directory: self.settings.output_seed(),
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
        if let Some(editor) = self.queue.entry_editor(id) {
            let operation = editor.active_operation;
            self.source_entry = Some(id);
            self.pending_source_entry = None;

            self.operation_action_error = None;
            self.frame_work.cancel_playback();
            self.frame_work.cancel_copy();
            self.frame_work.cancel_preview();
            self.frame_work.cancel_index();
            self.show_workspace(operation);
            self.settings.remember_operation(operation);
        } else if matches!(
            self.navigation(),
            super::NavigationState::SourceWorkspace { .. }
        ) {
            self.pending_source_entry = Some(PendingSourceEntry {
                id,
                selected_entry: self.source_entry,
                return_to: self.source_entry_return,
            });
        } else {
            self.source_entry = Some(id);
            self.source_entry_return = None;
            self.pending_source_entry = None;
            self.show_workspace(operation);
        }
        let selected = self.inspection_priority();
        self.queue.poll_inspection(self.discovery.ready(), selected);
    }
}

#[cfg(test)]
mod tests;

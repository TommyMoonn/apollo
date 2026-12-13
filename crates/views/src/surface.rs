//! Visible shell identity, independent of the renderer and route return origins.
use app_core::app::{Application, NavigationState, Operation, discovery::MediaToolsState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LandingContent {
    ToolsUnavailable,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkspaceContent {
    Inspecting,
    Failed,
    Unavailable,
    ToolsUnavailable,
    Ready,
}

/// Only visible presentation changes trigger a new entrance. Return-origin
/// revisions and background progress do not change the visible page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SurfaceKey {
    Landing(LandingContent, bool),
    Operation(Operation, WorkspaceContent),
    Queue,
    Settings,
}

impl SurfaceKey {
    pub(super) fn current(core: &Application) -> Self {
        match core.navigation() {
            NavigationState::NoSource => Self::Landing(
                landing_content(core.discovery().state()),
                core.source_error().is_some(),
            ),
            NavigationState::SourceWorkspace { active_operation } => {
                let content = if active_operation != Operation::FrameCapture
                    && core.source_workspace_can_select_operation()
                {
                    WorkspaceContent::Ready
                } else if core.source_workspace_is_inspecting() {
                    WorkspaceContent::Inspecting
                } else if core.source_workspace_error().is_some() {
                    WorkspaceContent::Failed
                } else if core.source_workspace_media().is_none() {
                    WorkspaceContent::Unavailable
                } else if core.discovery().ready().is_none() {
                    WorkspaceContent::ToolsUnavailable
                } else {
                    WorkspaceContent::Ready
                };
                Self::Operation(active_operation, content)
            }
            NavigationState::Queue { .. } => Self::Queue,
            NavigationState::Settings { .. } => Self::Settings,
        }
    }
}

pub(super) fn landing_content(state: &MediaToolsState) -> LandingContent {
    match state {
        MediaToolsState::Unavailable(_) => LandingContent::ToolsUnavailable,
        MediaToolsState::Discovering | MediaToolsState::Ready(_) => LandingContent::Ready,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landing_initially_reports_unavailable_tools() {
        let core = Application::default();
        assert_eq!(
            landing_content(core.discovery().state()),
            LandingContent::ToolsUnavailable
        );
        assert_eq!(
            landing_content(&MediaToolsState::Discovering),
            LandingContent::Ready
        );
        assert_eq!(
            landing_content(&MediaToolsState::Ready(
                ::media::media::tools::MediaTools::new("ffmpeg", "ffprobe")
            )),
            LandingContent::Ready
        );
    }

    #[test]
    fn shell_round_trip_preserves_visible_identity() {
        let mut core = Application::default();
        let landing = SurfaceKey::current(&core);
        assert!(matches!(landing, SurfaceKey::Landing(..)));
        assert!(core.enter_settings());
        let home_settings_route = core.navigation();
        let home_settings_surface = SurfaceKey::current(&core);
        assert_eq!(home_settings_surface, SurfaceKey::Settings);
        core.return_from_settings();
        assert_eq!(SurfaceKey::current(&core), landing);
        assert!(core.enter_queue());
        assert_eq!(SurfaceKey::current(&core), SurfaceKey::Queue);
        assert!(core.enter_settings());
        assert_ne!(core.navigation(), home_settings_route);
        assert_eq!(SurfaceKey::current(&core), home_settings_surface);
        core.return_from_settings();
        assert_eq!(SurfaceKey::current(&core), SurfaceKey::Queue);
        core.return_from_queue();
        assert_eq!(SurfaceKey::current(&core), landing);
    }
}

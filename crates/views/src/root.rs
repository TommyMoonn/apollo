//! GPUI application root, feature composition and native window startup.

mod appearance;
#[path = "audio_extract/form.rs"]
mod audio_extract_form;
#[path = "audio_mix/form.rs"]
mod audio_mix_form;
#[path = "frame_capture/form.rs"]
mod frame_capture_form;
mod intake;
mod lifecycle;
mod navigation;
mod operation_defaults;
mod operation_form;
mod queue_view;
mod settings_view;
mod shortcut_editor;
mod theme_gallery;
#[path = "upscale/form.rs"]
mod upscale_form;

use crate::settings_file::SettingsFile;
use crate::surface::{LandingContent, SurfaceKey, landing_content};
use appearance::AppearanceState;
use audio_mix_form::MixerControls;
use frame_capture_form::FrameCapturePresentation;
use intake::IntakeState;
use lifecycle::{ExitState, ForegroundLifecycle};
use navigation::ShellState;
use operation_form::OperationPresentation;
use queue_view::{QueuePresentation, queue_progress_state};
use settings_view::SettingsPresentation;
use upscale_form::UpscalePresentation;

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{
    Bounds, Context, ExternalPaths, FocusHandle, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, prelude::*, px, rgba, size,
};

use crate::platform::native::{self, WindowOwner};
use app_core::app::{Application, NavigationState, Operation};
use app_core::settings::shortcuts::Command;
use app_core::settings::{self, AppSettings};

use super::{file_intake, shell, title_bar};
use ::ui::{
    components::{self, ActionState, Button, ConfirmationModal, ProgressState, Tone},
    design::themes::ResolvedThemes,
    design::{METRICS as M, Palette, TextRole, ui_px},
    motion::SmoothScroll,
};

struct ApolloRoot {
    core: Application,
    settings_ui: SettingsPresentation,
    appearance: AppearanceState,
    settings_file: SettingsFile,
    shell_state: ShellState,
    focus: FocusHandle,
    whole_page_scroll: Rc<Cell<bool>>,
    dialog_focus: FocusHandle,
    retry_focus: FocusHandle,
    inspection_retry_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    queue_ui: QueuePresentation,
    open_focus: FocusHandle,
    operation_ui: OperationPresentation,
    confirmation_modal: ConfirmationModal,
    page_scroll: SmoothScroll,
    mixer_controls: Option<MixerControls>,
    upscale_ui: UpscalePresentation,
    frame_ui: FrameCapturePresentation,
    intake: IntakeState,
    lifecycle: ForegroundLifecycle,
}

impl ApolloRoot {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings_file: SettingsFile,
        preferences: AppSettings,
        themes: ResolvedThemes,
    ) -> Self {
        let lifecycle = ForegroundLifecycle::new(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let appearance = AppearanceState::new(&preferences, themes, cx);
        let settings_ui =
            SettingsPresentation::new(&preferences, appearance.capabilities(), window, cx);
        let core = Application::with_settings(preferences);
        let intake = IntakeState::new(&lifecycle.wake, window, cx);
        let mut root = Self {
            core,
            settings_ui,
            appearance,
            settings_file,
            lifecycle,
            intake,
            shell_state: ShellState::default(),
            open_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            confirmation_modal: ConfirmationModal::new(cx),
            page_scroll: SmoothScroll::vertical(cx.entity_id()),
            mixer_controls: None,
            upscale_ui: UpscalePresentation::default(),
            frame_ui: FrameCapturePresentation::default(),
            operation_ui: OperationPresentation::new(cx),
            focus,
            whole_page_scroll: Rc::new(Cell::new(true)),
            dialog_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            retry_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            inspection_retry_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            previous_focus: None,
            queue_ui: QueuePresentation::new(cx),
        };
        // Root notifications follow foreground mutations and worker settlements.
        // Pump readiness here, never while constructing the render tree.
        cx.observe_self(|root, cx| {
            root.resume_finished_checks();
            let wake = root.lifecycle.wake.clone();
            if root
                .core
                .refresh_readiness(move || app_core::app::background::notify(&wake))
            {
                cx.notify();
            }
        })
        .detach();
        root.install_appearance_observers(window, cx);
        root.install_window_geometry_observer(window, cx);
        root.retry_discovery();
        Self::install_close_handler(window, cx);
        root
    }

    fn render_operation_button(
        &self,
        button: Button<'_>,
        operation: Operation,
        palette: Palette,
        window: &Window,
    ) -> gpui::Stateful<gpui::Div> {
        if self.core.settings().interface.show_operation_icons {
            button.render_leading_icon(
                super::operation_icons::operation_icon(operation),
                palette,
                window,
            )
        } else {
            button.render(palette, window)
        }
    }
}

impl Render for ApolloRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare_shell();
        self.release_window_backdrop_after_frame(window, cx);
        let (palette, opacity) = self.resolved_appearance(window);
        self.frame_ui.sync_preview(&self.core, window);
        self.retire_operation_controls();
        self.retire_mixer_controls();
        self.retire_upscale_controls();
        self.reset_drop_if_inactive(cx);
        self.reset_queue_drag(window, cx);
        let has_source = matches!(
            self.core.navigation(),
            NavigationState::SourceWorkspace { .. }
        );
        let queue_count = self.core.unfinished_work_count();
        let queue_label = super::queue_count_label(queue_count);
        let mut queue = Button::new("queue", &queue_label, Tone::Standard);
        queue.alternate_labels = &["Queue", "Queue (99)"];
        if self.can_navigate() {
            queue.state = ActionState::Enabled(self.shortcut_click(
                Command::OpenQueue,
                cx,
                |root, window, cx| root.navigate(Application::enter_queue, window, cx),
            ));
        }
        let mut back = Button::new("shell-back", "Back", Tone::Quiet);
        if self.can_navigate() {
            back.state = ActionState::Enabled(self.shortcut_click(
                Command::Back,
                cx,
                |root, window, cx| root.back(window, cx),
            ));
        }
        let route = self.core.navigation();
        self.close_inactive_settings_controls(route, cx);
        let landing = route == NavigationState::NoSource;
        let landing_error = landing
            && landing_content(self.core.discovery().state()) == LandingContent::Ready
            && self.core.source_error().is_some();
        let (header, surface, footer) = match route {
            NavigationState::NoSource => (
                div().flex().justify_center().child(file_intake::wordmark()),
                match landing_content(self.core.discovery().state()) {
                    LandingContent::ToolsUnavailable => {
                        self.tools_unavailable_landing(has_source, palette, window, cx)
                    }
                    LandingContent::Ready => match self.core.source_error() {
                        Some(error) => components::centered_state(
                            components::StateIcon::Error,
                            "Could not open files",
                            format!(
                                "{} {}",
                                error.message(),
                                error.guidance().unwrap_or_default()
                            ),
                            Some(self.render_open_button(has_source, palette, window, cx)),
                            palette,
                        ),
                        None => file_intake::landing(
                            self.render_open_button(has_source, palette, window, cx),
                            palette,
                            self.can_open_files().then(|| {
                                Box::new(cx.listener(|root, _, window, cx| {
                                    if root.core.navigation() == NavigationState::NoSource {
                                        root.open_source_files(window, cx);
                                    }
                                })) as components::Click
                            }),
                        ),
                    },
                },
                div()
                    .flex()
                    .justify_center()
                    .child(queue.render(palette, window)),
            ),
            NavigationState::SourceWorkspace { active_operation } => {
                let close_label =
                    if self.core.fix_origin() == Some(app_core::app::queue::FixOrigin::Source) {
                        "Back to previous file"
                    } else if self.core.source_workspace_return_to().is_some() {
                        "Back to queue"
                    } else {
                        "Back to file selection"
                    };
                let selector = components::selector(Operation::ALL.map(|operation| {
                    let mut button =
                        Button::new(operation.label(), operation.label(), Tone::Standard);
                    if self.core.source_workspace_can_select_operation() {
                        let select = self.shortcut_click(
                            Command::for_operation(operation),
                            cx,
                            move |root, _, cx| root.select_operation(operation, cx),
                        );
                        button.state = if operation == active_operation {
                            ActionState::Selected(select)
                        } else {
                            ActionState::Enabled(select)
                        };
                    }
                    self.render_operation_button(button, operation, palette, window)
                }));
                let identity = if let Some(media) = self.core.source_workspace_media() {
                    let presentation = super::workspace::WorkspacePresentation::with_metadata(
                        media,
                        self.core.settings().interface.show_source_metadata,
                    );
                    shell::header_row(
                        Some(self.render_close_source_button(close_label, palette, window, cx)),
                        presentation.file_name,
                        TextRole::SectionHeading,
                        presentation.metadata,
                        None,
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(ui_px(M.action_gap))
                            .child(self.render_open_button(has_source, palette, window, cx))
                            .child(queue.render(palette, window)),
                        palette,
                    )
                } else if let Some(path) = self.core.source_workspace_path() {
                    let title = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned();
                    shell::header_row(
                        Some(self.render_close_source_button(close_label, palette, window, cx)),
                        title,
                        TextRole::SectionHeading,
                        None,
                        None,
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(ui_px(M.action_gap))
                            .child(self.render_open_button(has_source, palette, window, cx))
                            .child(queue.render(palette, window)),
                        palette,
                    )
                } else {
                    shell::header_row(
                        Some(self.render_close_source_button(close_label, palette, window, cx)),
                        "Source",
                        TextRole::SectionHeading,
                        None,
                        None,
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(ui_px(M.action_gap))
                            .child(self.render_open_button(has_source, palette, window, cx))
                            .child(queue.render(palette, window)),
                        palette,
                    )
                };
                let header = shell::header(identity, Some(selector), palette);
                if self.core.source_workspace_can_select_operation() {
                    let (body, actions) =
                        self.operation_form(active_operation, palette, window, cx);
                    (header, body, actions)
                } else if self.core.source_workspace_is_inspecting() {
                    (
                        header,
                        if self.core.discovery().ready().is_none() {
                            self.discovery_view(palette, window, cx)
                        } else {
                            components::centered_spinner(
                                "source-inspection",
                                "Checking file",
                                palette,
                            )
                        },
                        div(),
                    )
                } else if let Some(error) = self.core.source_workspace_error() {
                    (
                        header,
                        components::centered_state(
                            components::StateIcon::Error,
                            "Could not inspect file",
                            error,
                            self.core
                                .source_workspace_can_retry_inspection()
                                .then(|| self.inspection_retry_button(window, cx, palette)),
                            palette,
                        ),
                        div(),
                    )
                } else if self.core.source_workspace_media().is_none() {
                    (
                        header,
                        components::centered_state(
                            components::StateIcon::Error,
                            "Source unavailable",
                            "Return to file selection or the queue and choose a source.",
                            None,
                            palette,
                        ),
                        div(),
                    )
                } else if self.core.discovery().ready().is_some() {
                    let (body, actions) =
                        self.operation_form(active_operation, palette, window, cx);
                    (header, body, actions)
                } else {
                    (header, self.discovery_view(palette, window, cx), div())
                }
            }
            NavigationState::Queue { .. } => self.render_queue(back, palette, window, cx),
            NavigationState::Settings { .. } => (
                self.settings_header(
                    back.render_icon(components::IconRole::Back, palette, window),
                    palette,
                ),
                self.render_settings_page(palette, window, cx),
                div(),
            ),
        };
        let scheduler = self.core.queue().scheduler();
        let progress = queue_progress_state(
            scheduler.run_state(),
            scheduler.is_running(),
            scheduler.cancellation_pending(),
            scheduler.is_finalizing(),
            scheduler
                .active_progress()
                .and_then(|progress| progress.fraction),
        );
        // Queue owns its actions and progress in the header and job sections.
        // Settings needs no footer when the queue is idle.
        let footer = if matches!(route, NavigationState::Queue { .. })
            || (matches!(route, NavigationState::Settings { .. })
                && progress == ProgressState::Idle)
        {
            None
        } else {
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(ui_px(M.tight))
                    .child(components::progress("queue-progress", progress, palette))
                    .child(footer),
            )
        };
        let body = if matches!(self.lifecycle.exit, ExitState::Open | ExitState::Confirming) {
            let surface = div()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .gap(ui_px(M.related))
                // Centered states grow to fill the body; ready forms and inline
                // feedback retain their intrinsic height in the scroll region.
                .child(surface)
                .children(
                    ((!landing_error && landing)
                        || has_source
                        || matches!(route, NavigationState::Queue { .. }))
                    .then_some(self.core.source_error())
                    .flatten()
                    .map(|error| {
                        let message = format!(
                            "{} {}",
                            error.message(),
                            error.guidance().unwrap_or_default()
                        );
                        components::inline_message(message, palette)
                    }),
                )
                .children(self.settings_feedback(palette, window, cx));
            let entrance = self.shell_state.entrance.sample(
                SurfaceKey::current(&self.core),
                Instant::now(),
                ::ui::design::effective_motion().surface_ms,
                landing.then_some(0.6),
            );
            if entrance.running {
                window.request_animation_frame();
            }
            let overlay = matches!(route, NavigationState::Settings { .. })
                .then(|| self.settings_tabs(palette, window, cx));
            shell::page(
                header,
                surface,
                footer,
                match route {
                    NavigationState::Settings { .. } => {
                        self.settings_ui.settings_whole_page_scroll.clone()
                    }
                    _ => self.whole_page_scroll.clone(),
                },
                match route {
                    NavigationState::Settings { .. } => &self.settings_ui.settings_scroll,
                    _ => &self.page_scroll,
                },
                entrance,
                overlay,
            )
        } else {
            self.shell_state.entrance.settle();
            div()
                .id("exit-page")
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .overflow_y_scroll()
                .child(
                    shell::content_column()
                        .min_h_full()
                        .flex_shrink_0()
                        .justify_center()
                        .child(self.exit_view(palette, window, cx)),
                )
        };

        // Settings can cover Queue and its retained shell; editors must still
        // be left through their own Back/Cancel action.
        let settings = if self.can_navigate()
            && matches!(
                route,
                NavigationState::NoSource
                    | NavigationState::SourceWorkspace { .. }
                    | NavigationState::Queue { .. }
            ) {
            ActionState::Enabled(
                self.shortcut_click(Command::Settings, cx, |root, window, cx| {
                    root.navigate(Application::enter_settings, window, cx)
                }),
            )
        } else {
            ActionState::Disabled
        };
        self.register_settings_back(route);
        let queue_drop_target = matches!(route, NavigationState::Queue { .. });
        let valid_drag = self.valid_drop();
        let root = TextRole::Body
            .apply(div())
            .id("apollo-root")
            .tab_group()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgba(palette.workspace_background(opacity)))
            .text_color(rgba(palette.foreground))
            .capture_key_down(cx.listener(|root, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && root.cancel_queue_drag(window, cx) {
                    cx.stop_propagation();
                    return;
                }
                root.capture_shell_key_down(event, window, cx);
            }))
            .capture_key_up(cx.listener(|root, event: &gpui::KeyUpEvent, _, cx| {
                root.capture_shell_key_up(event, cx);
            }))
            .on_key_down(cx.listener(|root, event: &gpui::KeyDownEvent, window, cx| {
                root.handle_shell_key_down(event, window, cx);
            }))
            .when(!window.is_fullscreen(), |root| {
                root.child(title_bar::render(palette, window, settings))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(body)
                    .when(queue_drop_target, |surface| {
                        surface
                            .on_drop(cx.listener(
                                |root, item: &crate::queue::QueueDragItem, window, cx| {
                                    root.finish_queue_drag(*item, window, cx);
                                },
                            ))
                            .on_drop(cx.listener(|root, paths: &ExternalPaths, window, cx| {
                                root.accept_drop(paths, window, cx);
                            }))
                            .when(valid_drag, |surface| {
                                // Absolute feedback does not change the viewport or row geometry.
                                surface.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                        .border(px(M.rule))
                                        .border_color(gpui::transparent_black())
                                        .drag_over::<ExternalPaths>(move |style, _, _, _| {
                                            style.border_color(rgba(palette.border()))
                                        }),
                                )
                            })
                    })
                    .children(if self.lifecycle.exit == ExitState::Confirming {
                        Some(self.exit_confirmation_view(palette, window, cx))
                    } else if self.queue_ui.has_removal() {
                        Some(self.queue_removal_view(palette, window, cx))
                    } else if self.queue_ui.has_confirmation() {
                        Some(self.queue_confirmation_view(palette, window, cx))
                    } else if let Some(id) = &self.settings_ui.theme_remove_id {
                        Some(self.theme_removal_view(id, palette, window, cx))
                    } else if self.settings_ui.shortcut_edit.is_some() {
                        self.shortcut_edit_view(palette, window, cx)
                    } else {
                        None
                    }),
            )
            .border(px(M.rule))
            .border_color(rgba(palette.chrome_fill()))
            .on_file_drop_exit(cx.listener(|root, _, _, cx| {
                root.drop_exit(cx);
            }))
            .on_drag_move::<crate::queue::QueueDragItem>(cx.listener(|root, _, window, cx| {
                root.observe_queue_drag(window, cx);
            }))
            .on_drag_move::<ExternalPaths>(cx.listener(
                |root, event: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                    root.observe_drop(event, cx);
                },
            ))
            // Exactly one drop listener per route. The queue surface, rather than
            // its individual rows, owns drops; other routes retain window intake.
            .when(!queue_drop_target, |root| {
                root.on_drop(cx.listener(|root, paths: &ExternalPaths, window, cx| {
                    root.accept_drop(paths, window, cx);
                }))
            });
        if !queue_drop_target && valid_drag {
            root.drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_color(rgba(palette.border()))
            })
        } else {
            root
        }
    }
}

pub async fn open_root(cx: &mut gpui::AsyncApp) -> Result<(), String> {
    // Start disk/parsing work independently of the required native font setup.
    let startup = cx.background_executor().spawn(async {
        let (settings_file, preferences) = SettingsFile::load(settings::settings_path());
        let themes = ResolvedThemes::load_selected(&preferences, settings_file.path());
        (settings_file, preferences, themes)
    });
    cx.update(|cx| ::ui::icons::register_fonts(cx.text_system()))?;
    let (settings_file, preferences, themes) = startup.await;
    let (opening, display_id, work, placement) = cx.update(|cx| {
        let window_preferences = preferences.interface.window;
        let remembered = preferences.remembered_window();
        let display = remembered
            .and_then(|saved| {
                cx.displays().into_iter().find(|display| {
                    display
                        .uuid()
                        .is_ok_and(|id| id.to_string() == saved.display)
                })
            })
            .or_else(|| cx.primary_display())
            .ok_or_else(|| "Could not locate a display for Apollo.".to_owned())?;
        let work = display.visible_bounds();
        let display_id = display.id();
        let placement = settings::window::placement(
            window_preferences,
            remembered,
            &display.uuid().map(|id| id.to_string()).unwrap_or_default(),
            work.size.width.as_f32(),
            work.size.height.as_f32(),
            title_bar::HEIGHT,
        );
        let bounds = Bounds {
            origin: gpui::point(
                work.origin.x + px(placement.x),
                work.origin.y + px(placement.y),
            ),
            size: size(px(placement.width), px(placement.height)),
        };
        let min_width = f32::from(settings::window::MIN_WIDTH);
        let min_height = f32::from(settings::window::MIN_HEIGHT);
        let opening = cx.open_window(
            WindowOptions {
                // Keep the native frame hidden while GPUI constructs and draws the root.
                show: false,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                display_id: Some(display_id),
                window_background: WindowBackgroundAppearance::Opaque,
                window_min_size: Some(size(
                    px(min_width.min(placement.width)),
                    px((min_height + title_bar::HEIGHT).min(placement.height)),
                )),
                titlebar: Some(TitlebarOptions {
                    title: Some("Apollo".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| ApolloRoot::new(window, cx, settings_file, preferences, themes))
            },
        );
        Ok::<_, String>((opening, display_id, work, placement))
    })?;
    let handle = opening
        .await
        .map_err(|error| format!("Could not open Apollo's window: {error:#}"))?;
    let (owner, always_on_top) = handle
        .update(cx, |root, window, _| {
            native::set_application_icon(window)?;
            let owner = WindowOwner::from_window(window)?;
            let always_on_top = root.core.settings().interface.window.always_on_top;
            // open_window has completed the initial root draw. GPUI activates
            // this window (not the app) to consume its pending native placement.
            window.activate_window();
            Ok::<_, String>((owner, always_on_top))
        })
        .map_err(|error| format!("Could not initialize Apollo's window: {error:#}"))??;
    // Windows GPUI queues activation on the foreground executor and applies
    // its saved initial placement there. Queue the native correction after
    // that task, outside the App borrow (WM_MOVE/WM_SIZE can re-enter GPUI).
    let (placement_error, topmost_error) = cx
        .foreground_executor()
        .spawn(async move {
            let placement_error = native::fit_startup_window(
                owner,
                u64::from(display_id),
                work.size.width.as_f32(),
                placement,
            )
            .err();
            let topmost_error = if always_on_top {
                native::set_always_on_top(owner, true).err()
            } else {
                None
            };
            (placement_error, topmost_error)
        })
        .await;
    let _ = handle.update(cx, |root, window, cx| {
        root.settle_startup_window_preferences(placement_error, topmost_error, window, cx);
    });
    Ok(())
}
